//! ES-DE browsing is absolute, unlike the flex layouts used for stock menus.
//! Only layout invalidation runs the bindings. The application retains the
//! resulting display list while idle, just as it does for the stock browser.
mod assets;
mod chrome;
mod data;
mod layers;
mod media;
mod motion;
mod primary;
mod scenes;
mod scroll;
mod sounds;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use retroflux_theme::{Element, Settings, Theme};
use retroflux_ui::{Canvas, Color, Frame, ListState, Navigation, Rect, Ui, Viewport};

use super::{Menu, Message, Movement, Overlay, appearance};
use assets::Assets;
use data::Page;
use scenes::Scenes;

pub(super) struct Runtime {
    pub options: appearance::Options,
    pub suspended: bool,
    scenes: Scenes,
    host: Host,
    worker_poll: WorkerPoll,
    assets: Assets,
    navigation: NavigationMode,
    navigation_list: Option<NavigationList>,
    motion: motion::Motion,
    presentation_origin: Option<Instant>,
    playback: media::Playback,
    sounds: sounds::Sounds,
    camera: motion::Camera,
    scroll: Option<scroll::Scroll>,
    pub deadline: Option<Instant>,
}

use retroflux_browser::TaskWake as Wake;

// Give quick reads a short first wake, then back off while a survey or
// decode is stalled. Playback, input and motion keep their own deadlines.
#[derive(Default)]
struct WorkerPoll(u8);

impl WorkerPoll {
    fn delay(&self) -> Duration {
        Duration::from_millis((5 << self.0).min(30))
    }

    fn observe(&mut self, waiting: bool, progress: bool) {
        self.0 = if waiting && !progress {
            (self.0 + 1).min(3)
        } else {
            0
        };
    }
}

#[derive(Default, Clone, Copy)]
enum NavigationMode {
    #[default]
    List,
    Carousel,
    Grid(usize),
}

enum NavigationList {
    Library(retroflux_browser::Location),
    Demo(Option<usize>),
}

impl NavigationList {
    fn matches(&self, page: &Page<'_>) -> bool {
        match (self, page) {
            (Self::Library(location), Page::Library(browser, _)) => location == browser.location(),
            (Self::Demo(system), Page::Demo(active, _)) => system == active,
            _ => false,
        }
    }
}

// A display list alone is not proof of demand. A stock placeholder can
// need a scene, and retained or borrowed pixels can need no work at all.
enum Demand {
    Hidden,
    SceneOnly,
    Visible,
}

struct Host {
    wake: Wake,
}

impl Drop for Host {
    fn drop(&mut self) {
        // Detached workers may outlive the window while a read finishes.
        self.wake.disconnect();
    }
}

impl Runtime {
    pub fn new(
        path: &Path,
        mut settings: Settings,
        storage: Option<&appearance::Storage>,
    ) -> crate::AppResult<Self> {
        let theme = Theme::open(path)?;
        let options = appearance::Options::new(path, theme.capabilities(), &mut settings, storage);
        let wake = Wake::default();
        Ok(Self {
            options,
            suspended: false,
            scenes: Scenes::new(theme, settings, wake.clone())?,
            assets: Assets::new(wake.clone()),
            worker_poll: WorkerPoll::default(),
            navigation: NavigationMode::List,
            navigation_list: None,
            motion: motion::Motion::default(),
            presentation_origin: None,
            playback: media::Playback::new(wake.clone()),
            host: Host { wake },
            sounds: Default::default(),
            camera: Default::default(),
            scroll: None,
            deadline: None,
        })
    }

    /// Post a nonblocking notification to the host, never run layout here.
    pub fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.host.wake.connect(wake);
    }

    pub fn choose(&mut self, option: usize, value: usize) -> crate::AppResult<()> {
        if self.options.toggle(option, value) {
            self.stop();
            return Ok(());
        }
        let Some(settings) = self.options.selection(option, value) else {
            return Ok(());
        };
        // Keep the current scenes and preferences if reopening the theme fails.
        self.scenes = Scenes::new(
            Theme::open(&self.options.path)?,
            settings.clone(),
            self.host.wake.clone(),
        )?;
        self.stop();
        self.scroll = None;
        self.navigation = NavigationMode::List;
        self.options.commit(option, value, settings);
        Ok(())
    }

    pub fn metadata_changed(&mut self, paths: &[std::path::PathBuf]) {
        self.assets.retry_media(paths);
        self.scenes.retry_media();
    }

    pub fn stop(&mut self) {
        self.hide();
        self.sounds.stop();
        self.motion = Default::default();
    }

    pub fn hide(&mut self) {
        self.commit(Demand::Hidden);
    }

    fn commit(&mut self, demand: Demand) {
        match demand {
            Demand::Visible => {
                self.assets.finish_frame();
                self.playback.finish();
                return;
            }
            // Keep the carousel position through compilation, not its timer.
            Demand::SceneOnly => {}
            Demand::Hidden => {
                self.scenes.clear_viewport();
                self.camera = Default::default();
            }
        }
        self.assets.withdraw();
        self.playback.stop();
        self.presentation_origin = None;
        self.deadline = None;
    }

    pub fn sound(&mut self, event: &str) {
        if !self.suspended && self.options.enabled("Navigation Sounds") {
            self.sounds.play(event);
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
            .into_iter()
            .chain(self.playback.deadline())
            .chain(
                (self.work_pending() && !self.host.wake.connected())
                    .then(|| Instant::now() + self.worker_poll.delay()),
            )
            .min()
    }

    fn work_pending(&self) -> bool {
        !self.suspended && (self.scenes.pending() || self.assets.pending())
    }

    pub fn pending(&self) -> bool {
        self.work_pending() || self.playback.pending()
    }

    pub fn update(&mut self) -> bool {
        // Rearm before draining: concurrent replies can schedule another turn.
        self.host.wake.rearm();
        let scenes = self.scenes.update();
        let assets = self.assets.update();
        self.worker_poll
            .observe(self.work_pending(), scenes || assets);
        let now = Instant::now();
        let media = self.playback.update(now);
        let tick = self.deadline.is_some_and(|at| now >= at);
        if tick {
            self.deadline = None;
        }
        !self.suspended && (scenes || assets || media || tick)
    }

    pub fn navigate(
        &mut self,
        cursor: &mut ListState,
        movement: Movement,
        repeat: bool,
    ) -> Option<bool> {
        use Movement::*;
        let direction = match (self.navigation, movement) {
            (NavigationMode::List, _) => return None,
            (_, Left) => Navigation::Up,
            (_, Right) => Navigation::Down,
            (NavigationMode::Carousel, List(nav @ (Navigation::Up | Navigation::Down))) => nav,
            (
                NavigationMode::Grid(columns),
                List(direction @ (Navigation::Up | Navigation::Down)),
            ) => {
                let index = cursor.selected()?;
                if direction == Navigation::Up {
                    if index >= columns {
                        cursor.select(index - columns);
                    }
                } else {
                    cursor.select(index + columns);
                }
                return Some(cursor.selected() != Some(index));
            }
            _ => return None,
        };
        let moved = List(direction).apply(cursor, repeat);
        if moved && matches!(self.navigation, NavigationMode::Carousel) {
            self.camera.step(direction == Navigation::Down);
        }
        Some(moved)
    }

    pub fn layout(
        &mut self,
        menu: &mut Menu,
        ui: &mut Ui,
        viewport: Viewport,
    ) -> Option<Frame<Message>> {
        self.paint(menu, ui, viewport, Instant::now())
    }

    fn paint(
        &mut self,
        menu: &mut Menu,
        ui: &mut Ui,
        viewport: Viewport,
        now: Instant,
    ) -> Option<Frame<Message>> {
        // Menu signals can withdraw the viewport without another layout.
        // Layout publishes once too, including every early return from draw.
        let mut demand = Demand::Hidden;
        let frame = self.draw(menu, ui, viewport, now, &mut demand);
        self.commit(demand);
        frame
    }

    fn draw(
        &mut self,
        menu: &mut Menu,
        ui: &mut Ui,
        viewport: Viewport,
        now: Instant,
        demand: &mut Demand,
    ) -> Option<Frame<Message>> {
        let cadence = menu.cadence;
        self.playback.begin(
            cadence,
            !self.suspended && self.options.enabled("Video Previews"),
            !self.suspended && self.options.enabled("Animations"),
        );
        let navigation = std::mem::take(&mut self.navigation);
        self.deadline = None;
        let previous = self.scroll.take();
        let overlay = match menu.overlay() {
            Overlay::None => false,
            Overlay::Sizes => true,
            _ => return None,
        };
        let can_back = menu.can_go_back();
        let play = menu.playable();
        let actions = menu.game_selected();
        let (page, cursor, index) = if let Some(browser) = &mut menu.browser {
            if !overlay
                && matches!(
                    browser.listing(),
                    retroflux_browser::Listing::Queued | retroflux_browser::Listing::Reading
                )
            {
                return self.motion.waiting(viewport);
            }
            let page = Page::library(browser)?;
            (page, menu.browser_view.cursor(browser), browser.index())
        } else {
            let cursor = if let Some(system) = menu.system {
                &mut menu.games[system]
            } else {
                &mut menu.systems
            };
            let index = cursor.selected().unwrap_or_default();
            (Page::Demo(menu.system, &menu.favorites), cursor, index)
        };
        let same_list = self
            .navigation_list
            .as_ref()
            .is_some_and(|list| list.matches(&page));
        // While the browser fills a missing system or its scene compiles,
        // keep the visible primary's navigation but never its old targets.
        let mut waiting = || {
            if overlay {
                return None;
            }
            let frame = self.motion.waiting(viewport)?;
            if same_list {
                self.navigation = navigation;
            }
            Some(frame)
        };
        let Some(key) = page.scene_key(index) else {
            return waiting();
        };
        let (width, height) = viewport.logical_size();
        // The size picker borrows chrome, and a launch transition can borrow
        // the entire frame. Neither can replace the live scene cache.
        let borrowed = self.suspended || overlay;
        if borrowed && !self.scenes.matches(width / height, page.revision()) {
            return waiting();
        }
        self.scenes.begin(width / height, page.revision());
        let scene = self.scenes.get(&key);
        let Some(scene) = scene else {
            if borrowed {
                return waiting();
            }
            self.scenes.submit(&page, &key, None);
            if self.scenes.pending() {
                *demand = Demand::SceneOnly;
                return waiting();
            }
            return None;
        };
        self.assets.begin_frame();
        let status = chrome::Status {
            menu: overlay,
            system: key.systems,
            battery: menu.power.battery,
            can_back,
            play,
            actions,
        };
        if let Some((path, _, _)) = page.source(index) {
            self.assets.focus(path);
        }
        let mut p = Painter {
            canvas: ui.canvas(viewport),
            visible_rows: &mut menu.visible_rows,
            assets: &mut self.assets,
            playback: &mut self.playback,
            now,
            width,
            height,
            scale: viewport.scale(),
        };
        // Progress belongs to each animation, but all visible layers share one
        // presentation grid. Offset start times must not interleave redraws.
        let origin = self.presentation_origin.unwrap_or(now);
        let next_frame = cadence.next(origin, now);
        let mut scroll =
            scroll::Scroll::begin(previous, &page, index, &key, viewport, now, next_frame);
        let primary = &scene.layers[scene.primary];
        let offset = if !overlay
            && primary.kind == "carousel"
            && p.playback.animated
            && primary.string("itemTransitions") != Some("instant")
        {
            self.camera
                .sample(key.systems, page.len(), index, now, next_frame)
        } else {
            self.camera = Default::default();
            0.
        };
        if !overlay {
            p.canvas.fill(p.screen(), Color::BLACK, 0.);
            for (i, e) in scene.layers.iter().enumerate() {
                if i == scene.primary {
                    self.navigation = p.primary(e, &page, index, cursor, &mut self.scenes, offset);
                } else {
                    p.layer(e, &page, index, &key, scene.counts, &mut scroll);
                }
            }
        }
        let content = p.canvas.finish();
        // An off-screen or empty primary must not strand the user.
        if !overlay && content.confirm().is_none() {
            self.navigation = NavigationMode::List;
            return None;
        }
        if !borrowed {
            self.scenes.submit(&page, &key, Some(&scene));
            self.sounds.bind(&scene.sounds);
            *demand = Demand::Visible;
        }
        let mut frame = if overlay {
            let help = scene
                .layers
                .iter()
                .any(|e| e.kind == "helpsystem" && e.string("scope") != Some("view"));
            menu.stock_layout(ui, viewport, !help, None)
        } else {
            if !same_list {
                self.navigation_list = Some(match &page {
                    Page::Library(browser, _) => {
                        NavigationList::Library(browser.location().clone())
                    }
                    Page::Demo(system, _) => NavigationList::Demo(*system),
                });
            }
            let (frame, tick) =
                self.motion
                    .compose(ui, key, &scene.transitions, content, now, next_frame);
            self.deadline = tick
                .into_iter()
                .chain(scroll.deadline)
                .chain(self.playback.fade_end.map(|end| end.min(next_frame)))
                .chain(self.camera.deadline)
                .min();
            self.playback.presented(next_frame);
            self.presentation_origin =
                (self.deadline.is_some() || self.playback.deadline().is_some()).then_some(origin);
            self.scroll = Some(scroll);
            frame
        };
        let mut p = Painter {
            canvas: ui.canvas(viewport),
            visible_rows: &mut menu.visible_rows,
            assets: &mut self.assets,
            playback: &mut self.playback,
            now,
            width,
            height,
            scale: viewport.scale(),
        };
        for e in &scene.layers {
            if matches!(e.kind.as_str(), "clock" | "helpsystem" | "systemstatus")
                && let Some(tick) = chrome::draw(&mut p, e, status)
            {
                self.deadline = Some(self.deadline.map_or(tick, |other| tick.min(other)));
            }
        }
        frame.overlay(p.canvas.finish());
        Some(frame)
    }
}

struct Painter<'a> {
    canvas: Canvas<'a, Message>,
    visible_rows: &'a mut Vec<usize>,
    assets: &'a mut Assets,
    playback: &'a mut media::Playback,
    now: Instant,
    width: f32,
    height: f32,
    scale: f32,
}

impl Painter<'_> {
    fn screen(&self) -> Rect {
        Rect {
            width: self.width,
            height: self.height,
            ..Rect::default()
        }
    }

    fn pixels(&self, [w, h]: [f32; 2]) -> [u32; 2] {
        [w, h].map(|x| (x * self.scale).round().clamp(0., 8192.) as u32)
    }

    fn dimensions(&self, [w, h]: [f32; 2]) -> [f32; 2] {
        [self.width * w.clamp(0., 4.), self.height * h.clamp(0., 4.)]
    }

    fn place(&self, e: &Element, [width, height]: [f32; 2], default: [f32; 2]) -> Rect {
        let [x, y] = e.pair("pos").unwrap_or(default);
        let [ox, oy] = e
            .pair("origin")
            .unwrap_or_default()
            .map(|n| n.clamp(0., 1.));
        Rect {
            x: x * self.width - width * ox,
            y: y * self.height - height * oy,
            width,
            height,
        }
    }
}

fn alpha(rgba: u32, opacity: f32) -> u32 {
    (rgba & !255) | ((rgba & 255) as f32 * opacity.clamp(0., 1.)).round() as u32
}

fn color(rgba: u32) -> Color {
    Color(rgba.to_be_bytes())
}

#[cfg(test)]
mod tests;

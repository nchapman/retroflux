//! Headless indexed navigation with real local box fronts, not demo tiles.
//! Stage the private media directory with tools/artwork_fixture.py first.
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use retroflux_frontend::AppResult;
use retroflux_frontend::environment::catalog::{Mode, Policy};
use retroflux_frontend::menu::{ARTWORK_BOUND, Menu, Message, Movement, ThemeSettings};
use retroflux_library::{Catalog, ListingOptions};
use retroflux_ui::{Navigation, SoftwareRenderer, Ui, Viewport};

const GAMES: usize = 2000;
const WIDTH: usize = 640;
const HEIGHT: usize = 480;
const GRID: &str = r#"<theme><view name="gamelist"><grid name="games">
  <pos>0 0</pos><size>1 0.75</size><itemSize>0.25 0.25</itemSize>
  <itemScale>1</itemScale><imageType>image</imageType>
</grid></view></theme>"#;

#[derive(Default)]
struct Loads {
    count: usize,
    paths: HashSet<PathBuf>,
}

// Count work on the real decode threads, including abandoned requests. No
// filenames leave the process. Only the drawing thread observes bindings.
static LOADS: LazyLock<Mutex<Loads>> = LazyLock::new(Mutex::default);
thread_local! { static BOUND: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }

#[derive(Default)]
struct Stats {
    first_art: Option<Duration>,
    redraw: Vec<Duration>,
    selected: Vec<Duration>,
    settled: Vec<Duration>,
}

fn distribution(mut samples: Vec<Duration>) -> String {
    if samples.is_empty() {
        return "none".into();
    }
    samples.sort_unstable();
    let at = |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1];
    format!("{:?}/{:?}", at(50), at(95))
}

impl Stats {
    fn report(self, name: &str, moves: usize) {
        let loads = std::mem::take(&mut *LOADS.lock().unwrap());
        let frames = self.redraw.len();
        if moves == 1 {
            println!("first visible artwork: {:?}", self.first_art.unwrap());
        }
        println!(
            "{name}: selected {}/{moves} {}, settled {}/{moves} {}, redraw {} ({frames} frames), decodes {} ({} repeat)",
            self.selected.len(),
            distribution(self.selected),
            self.settled.len(),
            distribution(self.settled),
            distribution(self.redraw),
            loads.count,
            loads.count - loads.paths.len()
        );
    }
}

struct Probe {
    menu: Menu,
    ui: Ui,
    viewport: Viewport,
    renderer: SoftwareRenderer,
    pixels: Vec<u16>,
    columns: usize,
    index: usize,
}

impl Probe {
    fn draw(&mut self) -> AppResult<Option<Message>> {
        BOUND.with_borrow_mut(Vec::clear);
        let frame = self.menu.layout(&mut self.ui, self.viewport);
        self.renderer
            .draw(&mut self.ui, &frame, &mut self.pixels, WIDTH)?;
        Ok(frame.confirm().copied())
    }

    fn enter(&mut self) -> AppResult<()> {
        self.draw()?;
        let start = Instant::now();
        while self.menu.loading() {
            if start.elapsed() > Duration::from_secs(15) {
                return Err("root did not settle".into());
            }
            if self.menu.update() {
                self.draw()?;
            }
            std::thread::yield_now();
        }
        let mut stats = Stats::default();
        self.step(None, None, &mut stats)?;
        stats.report("first open", 1);
        Ok(())
    }

    // None opens All Games. In a burst, keep moving at the requested cadence
    // without draining the workers between inputs; fully settle the last one.
    fn step(
        &mut self,
        direction: Option<Navigation>,
        budget: Option<Duration>,
        stats: &mut Stats,
    ) -> AppResult<()> {
        let start = Instant::now();
        if let Some(nav) = direction {
            if !self.menu.navigate(Movement::List(nav), false) {
                return Err("navigation stopped".into());
            }
            self.index = match nav {
                Navigation::First => 0,
                Navigation::Last => GAMES - 1,
                Navigation::Down => self.index + self.columns,
                Navigation::Up => self.index - self.columns,
                _ => unreachable!(),
            };
        } else {
            self.menu.apply(Message::Browse(1));
        }
        let mut dirty = true;
        let mut before = start;
        let mut shown = false;
        let mut focus = None;
        loop {
            if self.menu.update() || dirty {
                dirty = false;
                focus = self.draw()?;
                let now = Instant::now();
                stats.redraw.push(now - before);
                if stats.first_art.is_none() && BOUND.with_borrow(|rows| !rows.is_empty()) {
                    stats.first_art = Some(now - start);
                }
                if !shown
                    && focus == Some(Message::Browse(self.index))
                    && BOUND.with_borrow(|rows| rows.contains(&self.index))
                {
                    stats.selected.push(now - start);
                    shown = true;
                }
            }
            let elapsed = start.elapsed();
            if !self.menu.loading() {
                let expected = if self.columns == 1 { 1 } else { 12 };
                if !shown
                    || focus != Some(Message::Browse(self.index))
                    || !BOUND
                        .with_borrow(|rows| rows.len() == expected && rows.contains(&self.index))
                {
                    return Err(format!(
                        "row {} settled without all {expected} covers or correct focus",
                        self.index
                    )
                    .into());
                }
                stats.settled.push(elapsed);
                if let Some(limit) = budget {
                    std::thread::park_timeout(limit.saturating_sub(elapsed));
                }
                return Ok(());
            }
            if elapsed > Duration::from_secs(15) {
                return Err("artwork did not settle".into());
            }
            if budget.is_some_and(|limit| elapsed >= limit) {
                return Ok(());
            }
            let poll = Duration::from_millis(5);
            std::thread::park_timeout(budget.map_or(poll, |limit| poll.min(limit - elapsed)));
            before = Instant::now();
        }
    }

    fn run(&mut self) -> AppResult<()> {
        println!(
            "640x480 RGB565; median/p95, settled includes active writes but not the cursor timer"
        );
        self.enter()?;
        for (label, count) in [
            ("forward", 100),
            ("reverse", 16),
            ("ends", 20),
            ("burst", 60),
        ] {
            let mut stats = Stats::default();
            for i in 0..count {
                let direction = match label {
                    "reverse" => Navigation::Up,
                    "ends" if i % 2 == 0 => Navigation::Last,
                    "ends" => Navigation::First,
                    _ => Navigation::Down,
                };
                let budget =
                    (label == "burst" && i + 1 < count).then_some(Duration::from_millis(33));
                self.step(Some(direction), budget, &mut stats)?;
            }
            if label == "burst" {
                println!(
                    "last burst input to selected: {:?}, to settled: {:?}",
                    stats.selected.last().unwrap(),
                    stats.settled.last().unwrap()
                );
            }
            stats.report(label, count);
        }
        Ok(())
    }
}

fn main() -> AppResult<()> {
    let mut args = std::env::args_os().skip(1);
    let media = PathBuf::from(
        args.next()
            .ok_or("usage: artwork_bench FIXTURE clean|grid")?,
    );
    let grid = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("clean") => false,
        Some("grid") => true,
        _ => return Err("expected clean or grid".into()),
    };
    if args.next().is_some()
        || !media.join("downloaded_media/gb/miximages").is_dir()
        || media.join("gamelists").try_exists()?
    {
        return Err("expected a disposable artwork-only fixture".into());
    }
    observe();
    with_probe(media, grid, Probe::run)
}

fn observe() {
    retroflux_browser::ARTWORK_DECODED
        .set(|path: &Path| {
            let mut loads = LOADS.lock().unwrap();
            loads.count += 1;
            loads.paths.insert(path.to_owned());
        })
        .unwrap();
    ARTWORK_BOUND
        .set(|index| BOUND.with_borrow_mut(|rows| rows.push(index)))
        .unwrap();
}

fn with_probe(
    media: PathBuf,
    grid: bool,
    exercise: impl FnOnce(&mut Probe) -> AppResult<()>,
) -> AppResult<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().join("roms");
    let state = home.path().join("state");
    fs::create_dir(&state)?;
    fs::create_dir_all(root.join("gb"))?;
    for i in 0..GAMES {
        fs::write(root.join(format!("gb/Game {i:04}.gb")), [])?;
    }
    let catalog = Catalog::open_working(
        root,
        ListingOptions {
            data_dir: Some(media),
        },
        &state,
    )?;
    let policy = Policy::new(Mode::BrowseOnly, []);
    catalog.index_all_games(policy.extensions())?;
    let mut menu = Menu::indexed(catalog.clone(), home.path().into(), &policy)?;
    if grid {
        fs::write(home.path().join("capabilities.xml"), "<themeCapabilities/>")?;
        fs::write(home.path().join("theme.xml"), GRID)?;
        menu.set_theme(
            home.path(),
            ThemeSettings {
                transitions: "builtin-instant".into(),
                ..Default::default()
            },
        )?;
    }
    exercise(&mut Probe {
        menu,
        ui: retroflux_frontend::ui::new(),
        viewport: Viewport::new(WIDTH as u32, HEIGHT as u32, 480., 1.).unwrap(),
        renderer: SoftwareRenderer::default(),
        pixels: vec![0; WIDTH * HEIGHT],
        columns: if grid { 4 } else { 1 },
        index: 0,
    })?;
    catalog.flush_working()?;
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn real_decodes_are_required_for_both_layouts_and_placeholders_do_not_count() -> AppResult<()> {
    observe();
    let dir = tempfile::tempdir()?;
    let images = dir.path().join("downloaded_media/gb/miximages");
    fs::create_dir_all(&images)?;
    for i in (0..12).chain(GAMES - 12..GAMES) {
        let file = fs::File::create(images.join(format!("Game {i:04}.png")))?;
        let mut encoder = png::Encoder::new(file, 2, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder
            .write_header()?
            .write_image_data(&[i as u8, 0, 0, 255, 255, 255])?;
    }
    for grid in [false, true] {
        with_probe(dir.path().into(), grid, |probe| {
            probe.enter()?;
            let mut stats = Stats::default();
            probe.step(Some(Navigation::Last), None, &mut stats)?;
            assert_eq!(
                stats.first_art,
                stats.selected.first().copied(),
                "focused tile should appear first"
            );
            let loads = std::mem::take(&mut *LOADS.lock().unwrap());
            let expected = if grid { 12 } else { 2 };
            assert_eq!(loads.count, expected);
            for i in GAMES - expected..GAMES {
                assert!(
                    loads
                        .paths
                        .iter()
                        .any(|p| p.ends_with(format!("Game {i:04}.png")))
                );
            }
            assert!(BOUND.with_borrow(|rows| rows.contains(&(GAMES - 1))));
            // Past the last twelve files, a missing preview or even one
            // missing grid tile must not be mistaken for a completed load.
            let result =
                (0..12).try_for_each(|_| probe.step(Some(Navigation::Up), None, &mut stats));
            assert!(result.unwrap_err().to_string().contains("settled without"));
            Ok(())
        })?;
    }
    Ok(())
}

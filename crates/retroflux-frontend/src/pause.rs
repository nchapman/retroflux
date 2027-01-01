//! Controller-first pause screens. Each level keeps its own viewport and cursor.
mod pages;
#[cfg(test)]
mod tests;
mod view;

use crate::Presentation;
use crate::preview::{Preview, SLOT_COUNT, Slot};
use crate::settings::{DiscStatus, Edit, Field, Snapshot};
use crate::{AppResult, Command, Platform, Undo};
use pages::{Choice, Page, Row, TABS, Target};
use retroflux_input::PLAYERS;
use retroflux_ui::{Frame, ListState, Navigation, Press, Ui, Viewport};
use retroflux_video::FrameReceiver;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Toggle,
    Back,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    First,
    Last,
    Accept,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Row(usize),
    Step(usize, Key),
    Slot(u8),
    Tab(usize),
    Key(Key),
}

#[derive(Clone, PartialEq, Debug)]
enum Action {
    Resume,
    Save,
    Load,
    Undo,
    Reset,
    Quit,
    Edit(Edit),
    ChangeDisc(u32),
}

struct Panel {
    name: String,
    page: Page,
    rows: Vec<Row>,
    cursor: ListState,
}

impl Panel {
    fn new(
        name: String,
        page: Page,
        settings: Option<&Snapshot>,
        player: usize,
        capabilities: crate::Capabilities,
        undo: Option<Undo>,
    ) -> Self {
        Self {
            name: match page {
                Page::Pause | Page::Category(_) => name,
                _ => "Game settings".into(),
            },
            rows: pages::rows(&page, settings, player, capabilities, undo),
            page,
            cursor: ListState::default(),
        }
    }

    fn selected(&self) -> Option<&Row> {
        let index = self.cursor.selected().unwrap_or(0);
        self.rows.get(index)
    }

    fn rebuild(
        &mut self,
        settings: Option<&Snapshot>,
        player: usize,
        capabilities: crate::Capabilities,
        undo: Option<Undo>,
    ) -> bool {
        let rows = pages::rows(&self.page, settings, player, capabilities, undo);
        // Dependencies may insert or hide rows above the setting that changed.
        let index = self.selected().and_then(|selected| {
            rows.iter()
                .position(|r| match (&r.target, &selected.target) {
                    (Target::Choose(a), Target::Choose(b)) => a.field == b.field,
                    (Target::Open(a), Target::Open(b)) => a == b,
                    (Target::Run(a), Target::Run(b)) => a == b,
                    (Target::Discs(_), Target::Discs(_)) | (Target::Player, Target::Player) => true,
                    _ => false,
                })
        });
        self.cursor.fit(rows.len(), self.cursor.visible().len());
        if let Some(index) = index {
            self.cursor.select(index);
        }
        self.rows = rows;
        index.is_some()
    }
}

pub struct Menu {
    capabilities: crate::Capabilities,
    frame: Option<Frame<Hit>>,
    pressed: Option<(Press<Hit>, f32)>,
    ui: Ui,
    pub(crate) accent: retroflux_ui::Color,
    pub(crate) zoom: f32,
    pub(crate) system: Option<String>,
    pub(crate) battery: Option<crate::power::Battery>,
    pub(crate) warning: Option<String>,
    panel: Panel,
    parents: Vec<Panel>,
    settings: Option<Arc<Snapshot>>,
    player: usize,
    confirming: Option<Action>,
    pending_resume: Option<usize>,
    picker: Option<ListState>,
    pub slot: Slot,
    undo: Option<Undo>,
    // Only the worker knows which slots have saves. Remember observed previews
    // for this pause session, never infer a successful save from a command.
    saved: [bool; SLOT_COUNT as usize],
    requested_slot: Option<u8>,
}

// Keep the committed choice on the parent. Only the highlight moves until Apply.
#[derive(Clone, Copy)]
enum Picker<'a> {
    Values(&'a Choice),
    Discs(DiscStatus),
    Players(usize),
}

impl Picker<'_> {
    fn count(self) -> usize {
        match self {
            Self::Values(choice) => choice.values.len(),
            Self::Discs(status) => status.count as usize,
            Self::Players(_) => PLAYERS,
        }
    }

    fn current(self) -> Option<usize> {
        match self {
            Self::Values(choice) => Some(choice.current),
            Self::Discs(status) => status.current.map(|n| n as usize),
            Self::Players(player) => Some(player),
        }
    }
}

impl Row {
    fn picker(&self, player: usize) -> Option<Picker<'_>> {
        match &self.target {
            Target::Choose(choice) if choice.field != Field::Sound => Some(Picker::Values(choice)),
            Target::Discs(status) => Some(Picker::Discs(*status)),
            Target::Player => Some(Picker::Players(player)),
            _ => None,
        }
    }
}

impl Action {
    fn confirmation(&self) -> Option<&'static str> {
        match self {
            Self::Reset => Some("Reset?"),
            Self::Edit(Edit::Restore) => Some("Restore Defaults?"),
            _ => None,
        }
    }
}

fn step(index: usize, count: usize, forward: bool) -> usize {
    if forward {
        (index + 1) % count
    } else {
        index.checked_sub(1).unwrap_or(count - 1)
    }
}

impl Menu {
    pub fn new(game_title: &str, platform: Platform) -> Self {
        Self::with_ui(game_title, platform, crate::ui::new())
    }

    pub(crate) fn into_ui(self) -> Ui {
        self.ui
    }

    pub(crate) fn with_ui(game_title: &str, platform: Platform, ui: Ui) -> Self {
        Self {
            capabilities: platform.capabilities(),
            frame: None,
            pressed: None,
            ui,
            accent: retroflux_ui::clean::MINT,
            zoom: 1.,
            system: None,
            battery: None,
            warning: None,
            panel: Panel::new(
                game_title.into(),
                Page::Pause,
                None,
                0,
                platform.capabilities(),
                None,
            ),
            parents: Vec::new(),
            settings: None,
            player: 0,
            confirming: None,
            pending_resume: None,
            picker: None,
            slot: Slot::default(),
            undo: None,
            saved: [false; SLOT_COUNT as usize],
            requested_slot: None,
        }
    }

    pub fn update(&mut self, settings: Arc<Snapshot>) {
        if self
            .settings
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &settings))
        {
            return;
        }
        self.invalidate_frame();
        for panel in &mut self.parents {
            panel.rebuild(Some(&settings), self.player, self.capabilities, self.undo);
        }
        if !self
            .panel
            .rebuild(Some(&settings), self.player, self.capabilities, self.undo)
        {
            self.picker = None;
            self.confirming = None;
        } else if let Some(cursor) = &mut self.picker
            && cursor.selected().is_some()
        {
            // A refreshed option can lose values while its picker is open.
            let picker = self.panel.selected().unwrap().picker(self.player).unwrap();
            cursor.fit(picker.count(), cursor.visible().len());
        }
        self.settings = Some(settings);
        if self.panel.rows.is_empty() {
            self.back();
        }
    }

    /// Offer to restore an overwritten save on the first page only.
    pub(crate) fn set_undo(&mut self, undo: Option<Undo>) {
        if self.undo == undo {
            return;
        }
        self.undo = undo;
        self.invalidate_frame();
        let root = self.parents.first_mut().unwrap_or(&mut self.panel);
        root.rebuild(
            self.settings.as_deref(),
            self.player,
            self.capabilities,
            undo,
        );
    }

    fn active_picker(&self) -> Option<Picker<'_>> {
        self.picker.as_ref()?;
        self.panel.selected()?.picker(self.player)
    }

    fn tab(&self) -> Option<usize> {
        let root = self.parents.get(1).unwrap_or(&self.panel);
        TABS.iter().position(|(_, page)| *page == root.page)
    }

    fn switch_tab(&mut self, index: usize) {
        let page = TABS[index].1.clone();
        self.parents.truncate(1);
        self.panel = Panel::new(
            self.parents[0].selected().unwrap().label.clone(),
            page,
            self.settings.as_deref(),
            self.player,
            self.capabilities,
            self.undo,
        );
    }

    fn back(&mut self) -> Option<Action> {
        if let Some(parent) = self.parents.pop() {
            self.panel = parent;
            None
        } else {
            Some(Action::Resume)
        }
    }

    fn set_player(&mut self, player: usize) {
        self.player = player;
        self.panel.rebuild(
            self.settings.as_deref(),
            player,
            self.capabilities,
            self.undo,
        );
    }

    fn key(&mut self, code: Key, repeat: bool) -> Option<Action> {
        use Key::*;
        if code == Toggle {
            return Some(Action::Resume);
        }
        if self.confirming.is_some() {
            match code {
                Back => self.confirming = None,
                Accept if !repeat => return self.confirming.take(),
                _ => (),
            }
            return None;
        }
        if code == Back {
            if self.picker.take().is_some() {
                return None;
            }
            return self.back();
        }
        if self.picker.is_none()
            && matches!(code, PageUp | PageDown)
            && let Some(tab) = self.tab()
        {
            self.switch_tab(step(tab, TABS.len(), code == PageDown));
            return None;
        }
        let movement = match code {
            Up => Some(Navigation::Up),
            Down => Some(Navigation::Down),
            Left if self.picker.is_some() => Some(Navigation::Up),
            Right if self.picker.is_some() => Some(Navigation::Down),
            PageUp => Some(Navigation::PageUp),
            PageDown => Some(Navigation::PageDown),
            First => Some(Navigation::First),
            Last => Some(Navigation::Last),
            _ => None,
        };
        if let Some(movement) = movement {
            let cursor = self.picker.as_mut().unwrap_or(&mut self.panel.cursor);
            if repeat {
                cursor.navigate(movement);
            } else {
                cursor.navigate_wrapping(movement);
            }
            return None;
        }
        let accept = code == Accept && !repeat;
        let adjust = matches!(code, Left | Right);
        let forward = code != Left;
        let row = self.panel.selected()?;
        if let Some(cursor) = &self.picker {
            if !accept {
                return None;
            }
            // A queued second press cannot commit a picker before its first layout.
            let index = cursor.selected()?;
            self.picker = None;
            match row.picker(self.player)? {
                Picker::Discs(_) => return Some(Action::ChangeDisc(index as u32)),
                Picker::Values(c) => return Some(c.set(index)),
                Picker::Players(_) => self.set_player(index),
            }
            return None;
        }
        if let Some(picker) = row.picker(self.player)
            && (accept || (adjust && matches!(picker, Picker::Discs(_))))
        {
            let mut index = picker.current().unwrap_or(0);
            if adjust {
                index = step(index, picker.count(), forward);
            }
            self.picker = Some(ListState::new(index));
            return None;
        }
        match &row.target {
            Target::Open(page) if accept => {
                let next = Panel::new(
                    row.label.clone(),
                    page.clone(),
                    self.settings.as_deref(),
                    self.player,
                    self.capabilities,
                    self.undo,
                );
                self.parents.push(std::mem::replace(&mut self.panel, next));
            }
            Target::Choose(c) if code == Clear => {
                return Some(Action::Edit(Edit::Set(c.field.clone(), c.reset.clone())));
            }
            Target::Choose(c) if c.field == Field::Sound && (accept || adjust) => {
                if !repeat {
                    return Some(c.set(1 - c.current));
                }
            }
            Target::Choose(c) if adjust => {
                let next = step(c.current, c.values.len(), forward);
                if !repeat
                    || (if forward {
                        next > c.current
                    } else {
                        next < c.current
                    })
                {
                    return Some(c.set(next));
                }
            }
            Target::Player if code == Clear => self.set_player(0),
            Target::Player if adjust => self.set_player(step(self.player, PLAYERS, forward)),
            Target::Run(action) if accept => {
                if action.confirmation().is_some() {
                    self.confirming = Some(action.clone());
                } else {
                    return Some(action.clone());
                }
            }
            _ => (),
        }
        None
    }

    #[cfg(feature = "playback")]
    pub(crate) fn resume_pending(&self) -> bool {
        self.pending_resume.is_some()
    }

    /// A reply can arrive after a retry, another action or a new pause.
    pub(crate) fn finish_request(&mut self, request: usize, succeeded: bool) -> bool {
        if self.pending_resume != Some(request) {
            return false;
        }
        self.pending_resume = None;
        succeeded
    }

    /// Only Resume is immediate. Load and confirmed Reset await the worker.
    pub fn dispatch(&mut self, code: Key, repeat: bool, mut command: impl FnMut(Command)) -> bool {
        self.invalidate_frame();
        let selecting = self.selecting_slot();
        if selecting && matches!(code, Key::Left | Key::Right) {
            self.step_slot(code == Key::Right, &mut command);
            return false;
        }
        let action = self.key(code, repeat);
        if action.is_some() {
            self.pending_resume = None;
        }
        match action {
            Some(Action::Resume) => return true,
            Some(Action::Save) => command(Command::Save),
            Some(action @ (Action::Load | Action::Reset)) => {
                use std::sync::atomic::{AtomicUsize, Ordering};
                static NEXT_REQUEST: AtomicUsize = AtomicUsize::new(0);
                let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
                self.pending_resume = Some(request);
                command(if action == Action::Reset {
                    Command::ResetFromMenu(request)
                } else {
                    Command::LoadFromMenu(request)
                });
            }
            Some(Action::Undo) => command(Command::Undo),
            Some(Action::Quit) => command(Command::Quit),
            Some(Action::ChangeDisc(index)) => command(Command::ChangeDisc(index)),
            Some(Action::Edit(edit)) => command(Command::Edit(edit)),
            None if !selecting && self.selecting_slot() => {
                self.slot.preview = Preview::Pending;
                command(Command::Preview);
            }
            None => (),
        }
        false
    }

    // Command::Slot is relative. Base rapid taps on the FIFO destination,
    // not a possibly older thumbnail still being delivered by the worker.
    fn step_slot(&mut self, next: bool, command: &mut impl FnMut(Command)) {
        let from = self.requested_slot.unwrap_or(self.slot.number);
        self.requested_slot = Some(step(from.into(), SLOT_COUNT.into(), next) as u8);
        self.slot.preview = Preview::Pending;
        command(Command::Slot(next));
    }

    fn invalidate_frame(&mut self) {
        self.frame = None;
        self.cancel_pointer();
    }

    pub fn cancel_pointer(&mut self) {
        self.pressed = None;
    }

    /// Physical pixel coordinates. A vertical swipe pages a long settings list.
    /// Like `dispatch`, returns true only when gameplay should resume.
    pub fn pointer(
        &mut self,
        down: bool,
        x: f32,
        y: f32,
        mut command: impl FnMut(Command),
    ) -> bool {
        let Some(frame) = &self.frame else {
            return false;
        };
        if down {
            self.pressed = frame.press(x, y).map(|press| (press, y));
            return false;
        }
        let Some((press, start)) = self.pressed.take() else {
            return false;
        };
        let Some(hit) = press.release(frame, x, y) else {
            if self.confirming.is_some()
                || self.panel.page == Page::Pause
                || (start - y).abs() < 40.0
            {
                return false;
            }
            // Swipe from the visible edge, independently of shoulder tab navigation.
            let count = self
                .active_picker()
                .map_or(self.panel.rows.len(), Picker::count);
            let cursor = self.picker.as_mut().unwrap_or(&mut self.panel.cursor);
            let visible = cursor.visible();
            if visible.len() == count {
                return false;
            }
            if start > y {
                cursor.select(visible.end.saturating_sub(1));
                cursor.navigate(Navigation::PageDown);
            } else {
                cursor.select(visible.start);
                cursor.navigate(Navigation::PageUp);
            }
            self.invalidate_frame();
            return false;
        };
        let key = match hit {
            Hit::Key(key) => key,
            Hit::Slot(number) => {
                self.invalidate_frame();
                let from = self.requested_slot.unwrap_or(self.slot.number);
                let forward = (number + SLOT_COUNT - from) % SLOT_COUNT;
                let backward = SLOT_COUNT - forward;
                for _ in 0..forward.min(backward) {
                    self.step_slot(forward <= backward, &mut command);
                }
                return false;
            }
            Hit::Tab(index) => {
                self.invalidate_frame();
                self.switch_tab(index);
                return false;
            }
            Hit::Step(index, key) => {
                self.panel.cursor.select(index);
                key
            }
            Hit::Row(index) => {
                if let Some(cursor) = &mut self.picker {
                    cursor.select(index);
                } else if self.panel.cursor.selected() != Some(index) {
                    let selecting = self.selecting_slot();
                    self.panel.cursor.select(index);
                    // Show the slot before a tap can overwrite or load it.
                    if self.selecting_slot() {
                        self.invalidate_frame();
                        if !selecting {
                            self.slot.preview = Preview::Pending;
                            command(Command::Preview);
                        }
                        return false;
                    }
                }
                Key::Accept
            }
        };
        self.dispatch(key, false, command)
    }

    fn selecting_slot(&self) -> bool {
        matches!(
            self.panel.selected().map(|r| &r.target),
            Some(Target::Run(Action::Save | Action::Load))
        )
    }

    pub fn reset_graphics(&mut self) {
        self.invalidate_frame();
    }

    /// Returns true when the host should request a redraw for a stale surface.
    pub fn draw(
        &mut self,
        presenter: &mut impl Presentation,
        size: (u32, u32),
        status: Option<&str>,
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let Some(viewport) = Viewport::new(size.0, size.1, 480.0, self.zoom) else {
            self.invalidate_frame();
            return Ok(false);
        };
        self.layout(viewport, status);
        let background = if self.panel.page == Page::Pause {
            frames.latest()
        } else {
            None
        };
        presenter.draw_ui(
            size,
            &mut self.ui,
            self.frame.as_ref().unwrap(),
            background,
            before_present,
        )
    }
}

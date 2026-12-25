use std::ops::Range;
use std::time::{Duration, Instant};

use crate::{Element, element::Content};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

/// Keep one cursor per list, including while its screen is hidden. Layout
/// refreshes the item count and page size without resetting the selection.
#[derive(Default, Debug)]
pub struct ListState {
    count: usize,
    selected: usize,
    first: usize,
    page: usize,
    slide: Option<Slide>,
}

// Relative distances in rows, not absolute f32 indices into a large library.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slide {
    pub time: Instant,
    pub scroll: f32,
    pub highlight: f32,
}

impl Slide {
    pub const DURATION: Duration = Duration::from_millis(95);

    fn sample(self, now: Instant) -> Option<Self> {
        let elapsed = now.saturating_duration_since(self.time);
        if elapsed >= Self::DURATION {
            return None;
        }
        let remaining = (1. - elapsed.as_secs_f32() / Self::DURATION.as_secs_f32()).powi(3);
        Some(Self {
            scroll: self.scroll * remaining,
            highlight: self.highlight * remaining,
            ..self
        })
    }
}

impl ListState {
    /// Request an initial index. The first layout clamps it to the item count.
    pub fn new(index: usize) -> Self {
        Self {
            selected: index,
            ..Self::default()
        }
    }

    pub fn selected(&self) -> Option<usize> {
        (self.count != 0).then_some(self.selected)
    }

    pub fn visible(&self) -> Range<usize> {
        self.first..self.first.saturating_add(self.page).min(self.count)
    }

    /// Select an index in the last laid-out collection, keeping it in view.
    pub fn select(&mut self, index: usize) {
        self.slide = None;
        self.place(index);
    }

    fn place(&mut self, index: usize) {
        self.selected = index.min(self.count.saturating_sub(1));
        let earliest = self.selected.saturating_sub(self.page.saturating_sub(1));
        self.first = self
            .first
            .clamp(earliest, self.selected)
            .min(self.count.saturating_sub(self.page));
    }

    /// Wrap single-row moves at either end. Pages and jumps still clamp.
    pub fn navigate_wrapping(&mut self, movement: Navigation) -> bool {
        if self.count == 0 {
            return false;
        }
        self.navigate(match movement {
            Navigation::Up if self.selected == 0 => Navigation::Last,
            Navigation::Down if self.selected == self.count - 1 => Navigation::First,
            other => other,
        })
    }

    /// Returns whether the host needs to redraw.
    pub fn navigate(&mut self, movement: Navigation) -> bool {
        let before = self.selected;
        self.select(match movement {
            Navigation::Up => before.saturating_sub(1),
            Navigation::Down => before.saturating_add(1),
            Navigation::PageUp => before.saturating_sub(self.page),
            Navigation::PageDown => before.saturating_add(self.page),
            Navigation::First => 0,
            Navigation::Last => self.count.saturating_sub(1),
        });
        before != self.selected
    }

    /// Move focus immediately, letting Clean animate adjacent rows. Jumps and
    /// wrapping snap instead of running through unrelated items.
    pub fn navigate_animated(&mut self, movement: Navigation, wrap: bool, now: Instant) -> bool {
        let (index, first, slide) = (self.selected, self.first, self.slide);
        let moved = if wrap {
            self.navigate_wrapping(movement)
        } else {
            self.navigate(movement)
        };
        if !moved {
            self.slide = slide;
            return false;
        }
        let adjacent = match movement {
            Navigation::Up => self.selected < index,
            Navigation::Down => self.selected > index,
            _ => false,
        };
        if adjacent {
            let previous = slide.and_then(|s| s.sample(now));
            let delta = if index > self.selected { 1. } else { -1. };
            let scroll = if first == self.first { 0. } else { delta };
            // Retarget from the interpolated position, bounding lag under bursts.
            self.slide = Some(Slide {
                time: now,
                scroll: (previous.map_or(0., |s| s.scroll) + scroll).clamp(-1.5, 1.5),
                highlight: (previous.map_or(0., |s| s.highlight) + (delta - scroll))
                    .clamp(-1.5, 1.5),
            });
        }
        true
    }

    pub(crate) fn slide(&self, now: Instant) -> Option<Slide> {
        self.slide?.sample(now)
    }

    /// Refresh item count and page capacity for a custom, virtualized layout.
    pub fn fit(&mut self, count: usize, page: usize) {
        if self.count != count || self.page != page.max(1) {
            self.slide = None;
        }
        self.count = count;
        self.page = page.max(1);
        self.place(self.selected);
    }
}

pub(crate) struct Indicators<'a, M> {
    pub height: f32,
    pub above: Element<'a, M>,
    pub below: Element<'a, M>,
}

impl<'a, M> Element<'a, M> {
    /// Reserve equal bands only when this list overflows. Each band is
    /// painted only if more rows exist in that direction after layout.
    #[track_caller]
    pub fn scroll_indicators(mut self, height: f32, above: Self, below: Self) -> Self {
        assert!(
            height.is_finite() && height > 0.0,
            "expected a positive indicator height"
        );
        if let Content::List(list) = &mut self.content {
            list.indicators = Some(Box::new(Indicators {
                height,
                above,
                below,
            }));
        }
        self
    }
}

pub(crate) struct List<'a, M> {
    pub state: &'a mut ListState,
    pub count: usize,
    pub indicators: Option<Box<Indicators<'a, M>>>,
    pub height: f32,
    pub build: Box<dyn FnMut(usize, bool) -> Element<'a, M> + 'a>,
}

/// A fixed-height vertical list that grows into remaining space. The builder
/// receives `(index, selected)` for visible rows only. Use `.on_click(message)`
/// on the row root to bind both pointer activation and controller confirm.
pub fn list<'a, M>(
    state: &'a mut ListState,
    count: usize,
    row_height: f32,
    build: impl FnMut(usize, bool) -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    assert!(
        row_height.is_finite() && row_height > 0.0,
        "expected a positive row height"
    );
    let mut element = Element::new(Content::List(List {
        state,
        count,
        height: row_height,
        indicators: None,
        build: Box::new(build),
    }))
    .grow()
    .focused(true);
    element.style.align_self = Some(taffy::AlignSelf::STRETCH);
    element
}

#[test]
fn wrapping_is_opt_in_and_only_for_row_moves() {
    let mut cursor = ListState::default();
    for count in [0, 1] {
        cursor.fit(count, 3);
        assert!(!cursor.navigate_wrapping(Navigation::Up));
        assert!(!cursor.navigate_wrapping(Navigation::Down));
    }
    cursor.fit(10, 3);
    assert!(!cursor.navigate(Navigation::Up));
    assert!(cursor.navigate_wrapping(Navigation::Up));
    assert_eq!(cursor.visible(), 7..10);
    assert!(!cursor.navigate(Navigation::Down));
    assert!(!cursor.navigate_wrapping(Navigation::PageDown));
    assert!(cursor.navigate_wrapping(Navigation::Down));
    assert_eq!(cursor.visible(), 0..3);
    assert!(!cursor.navigate_wrapping(Navigation::PageUp));
}

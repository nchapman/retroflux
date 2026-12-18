use std::ops::Range;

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
        self.selected = index.min(self.count.saturating_sub(1));
        let earliest = self.selected.saturating_sub(self.page.saturating_sub(1));
        self.first = self
            .first
            .clamp(earliest, self.selected)
            .min(self.count.saturating_sub(self.page));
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

    pub(crate) fn fit(&mut self, count: usize, page: usize) {
        self.count = count;
        self.page = page.max(1);
        self.select(self.selected);
    }
}

pub(crate) struct List<'a, M> {
    pub state: &'a mut ListState,
    pub count: usize,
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
        build: Box::new(build),
    }))
    .grow()
    .focused(true);
    element.style.align_self = Some(taffy::AlignSelf::STRETCH);
    element
}

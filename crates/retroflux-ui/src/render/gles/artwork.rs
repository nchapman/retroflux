//! Keep the glyph strip at the top of page zero. Pack artwork from the
//! bottom so changing text doesn't move images or invalidate their uploads.
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Weak};

use super::super::{Image, ImageKey, Prepared, SIDE, image_key};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq)]
struct Slot {
    page: usize,
    x: u32,
    y: u32,
}

// Weak keeps allocation identities distinct without preventing Arc::make_mut
// from dissociating a producer before it rewrites pixels.
#[derive(Default)]
pub(super) struct Resident(HashMap<ImageKey, (Slot, Weak<[u8]>)>);

pub(super) struct Upload<'a> {
    pub page: usize,
    pub x: u32,
    pub y: u32,
    pub image: &'a Image,
}

#[derive(Default)]
pub(super) struct Plan<'a> {
    pub resident: Resident,
    pub uploads: Vec<Upload<'a>>,
    pub runs: Vec<(usize, Range<usize>)>,
    pub second: bool,
}

impl<'a> Plan<'a> {
    fn run(&mut self, page: usize, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        if let Some((last, prior)) = self.runs.last_mut()
            && *last == page
        {
            prior.end = range.end;
        } else {
            self.runs.push((page, range));
        }
    }

    // A second texture costs 4 MiB. Larger views use the original bounded
    // streaming path rather than retaining more GPU memory.
    pub fn build(frame: &mut Prepared<'a>, previous: &Resident) -> Option<Self> {
        let [(glyphs, range)] = frame.batches.as_slice() else {
            return None;
        };
        let mut plan = Self::default();
        let (mut page, mut x, mut bottom, mut top) = (0, 0, SIDE, SIDE);
        let mut start = 0;
        for &(index, image) in &frame.images {
            // Glyphs and rectangles between images always use page zero.
            plan.run(0, start..index);
            let key = image_key(image);
            let slot = if let Some(&(slot, _)) = plan.resident.0.get(&key) {
                slot
            } else {
                // Image::new already enforces 1024; keep the packing bound
                // local in case either the canvas or page limit changes.
                if image.width > SIDE || image.height > SIDE {
                    return None;
                }
                if x + image.width > SIDE {
                    x = 0;
                    bottom = top;
                }
                let floor = if page == 0 { glyphs.height } else { 0 };
                if bottom < floor + image.height {
                    if page == 1 {
                        return None;
                    }
                    page = 1;
                    plan.second = true;
                    (x, bottom, top) = (0, SIDE, SIDE);
                }
                let slot = Slot {
                    page,
                    x,
                    y: bottom - image.height,
                };
                x += image.width;
                top = top.min(slot.y);
                let pixels = Arc::downgrade(&image.pixels);
                if !previous
                    .0
                    .get(&key)
                    .is_some_and(|(old, source)| *old == slot && source.ptr_eq(&pixels))
                {
                    plan.uploads.push(Upload {
                        page,
                        x: slot.x,
                        y: slot.y,
                        image,
                    });
                }
                plan.resident.0.insert(key, (slot, pixels));
                slot
            };
            frame.quads[index].atlas[..2].copy_from_slice(&[slot.x as f32, slot.y as f32]);
            plan.run(slot.page, index..index + 1);
            start = index + 1;
        }
        plan.run(0, start..range.end);
        Some(plan)
    }
}

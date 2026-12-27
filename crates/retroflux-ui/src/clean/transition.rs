//! Elapsed-time masks for an immutable library over live game video.
use std::time::Duration;

use super::rect;
use crate::{Color, Frame, Primitive, Rect};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    #[default]
    Reveal,
    Iris,
    Shutter,
    Fade,
    Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Launch,
    Quit,
}

impl Transition {
    pub const ALL: [Self; 5] = [
        Self::Reveal,
        Self::Iris,
        Self::Shutter,
        Self::Fade,
        Self::Instant,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Reveal => "Reveal",
            Self::Iris => "Iris",
            Self::Shutter => "Shutter",
            Self::Fade => "Fade",
            Self::Instant => "Instant",
        }
    }

    pub fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Reveal => 480,
            Self::Instant => 0,
            _ => 625,
        })
    }

    /// Draw over the current game frame. The supplied snapshot is the source
    /// for launch and the destination for quit. Never forward its old targets.
    /// None means the owner can discard the snapshot and present normally.
    pub fn overlay<M>(
        self,
        direction: Direction,
        elapsed: Duration,
        library: &Frame<M>,
    ) -> Option<Frame<M>> {
        if elapsed >= self.duration() {
            return None;
        }
        let viewport = library.viewport;
        let w = viewport.width as f32;
        let h = viewport.height as f32;
        let radius = w.hypot(h) * 0.5;
        let ms = elapsed.as_secs_f32() * 1000.;
        let launch = direction == Direction::Launch;
        let opening = ms >= 245.;
        let library_visible = self == Self::Reveal || launch != opening;
        let mut frame = Frame {
            viewport,
            paint: if library_visible {
                library.paint.clone()
            } else {
                vec![]
            },
            targets: vec![],
            focus: None,
            aperture: 0.,
        };
        if self == Self::Reveal {
            let t = ease(ms / 480.);
            frame.aperture = radius * if launch { t } else { 1. - t };
            return Some(frame);
        }
        let coverage = if opening {
            1. - ease((ms - 290.) / 335.)
        } else {
            ease(ms / 245.)
        };
        let mut black = |bounds: Rect, alpha: u8| {
            if bounds.width > 0. && bounds.height > 0. && alpha > 0 {
                frame.paint.push(Primitive::Rect {
                    bounds,
                    clip: bounds,
                    color: Color([0, 0, 0, alpha]),
                    radius: 0.,
                });
            }
        };
        match self {
            Self::Fade => black(rect(0., 0., w, h), (255. * coverage).round() as u8),
            Self::Shutter => {
                let height = (h * coverage * 0.5).ceil();
                black(rect(0., 0., w, height), 255);
                black(rect(0., h - height, w, height), 255);
            }
            Self::Iris => {
                let r = radius * (1. - coverage);
                // The matte is above the menu, not a hole through it. Cap
                // band count even on oversized surfaces.
                let step = (h / 2048.).ceil();
                let mut y = 0.;
                while y < h {
                    let dy = y + step * 0.5 - h * 0.5;
                    let half = (r * r - dy * dy).max(0.).sqrt();
                    let span = (w * 0.5 - half).round();
                    if half == 0. {
                        black(rect(0., y, w, step), 255);
                    } else if span > 0. {
                        black(rect(0., y, span, step), 255);
                        black(rect(w - span, y, span, step), 255);
                    }
                    y += step;
                }
            }
            Self::Instant | Self::Reveal => unreachable!(),
        }
        Some(frame)
    }
}

// Invert the time coordinate of Studio's cubic-bezier(.42,0,.58,1).
fn ease(time: f32) -> f32 {
    if time <= 0. || time >= 1. {
        return time.clamp(0., 1.);
    }
    let (mut low, mut high) = (0., 1.);
    for _ in 0..16 {
        let t = (low + high) * 0.5;
        let x = t * (1.26 + t * (-0.78 + 0.52 * t));
        if x < time { low = t } else { high = t }
    }
    let t = (low + high) * 0.5;
    t * t * (3. - 2. * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ui, Viewport};

    #[cfg(feature = "software")]
    #[test]
    fn masks_switch_between_library_and_game_only_under_black() {
        use crate::SoftwareRenderer;
        let mut ui = Ui::default();
        let mut canvas = ui.canvas(Viewport::new(64, 48, 48., 1.).unwrap());
        let full = rect(0., 0., 64., 48.);
        canvas.fill(full, Color::rgb(255, 0, 0), 0.);
        canvas.target(full, 42, true);
        let library = canvas.finish();
        let mut renderer = SoftwareRenderer::default();
        let (menu, game) = (0xf800, 0x07e0);
        for (direction, source, destination) in [
            (Direction::Launch, menu, game),
            (Direction::Quit, game, menu),
        ] {
            for effect in [Transition::Fade, Transition::Shutter, Transition::Iris] {
                let mut sample = |ms| {
                    let overlay = effect
                        .overlay(direction, Duration::from_millis(ms), &library)
                        .unwrap();
                    assert_eq!(overlay.confirm(), None);
                    assert_eq!(overlay.hit_test(32., 24.), None);
                    let mut pixels = [game; 64 * 48];
                    renderer.draw(&mut ui, &overlay, &mut pixels, 64).unwrap();
                    pixels
                };
                assert_eq!(sample(0), [source; 64 * 48]);
                assert_eq!(sample(265), [0; 64 * 48]);
                for (ms, visible) in [(120, source), (460, destination)] {
                    let pixels = sample(ms);
                    let center = pixels[24 * 64 + 32];
                    let edge = pixels[24 * 64];
                    if effect == Transition::Fade {
                        assert!(center > 0 && center < visible);
                        assert_eq!(pixels, [center; 64 * 48]);
                    } else {
                        assert_eq!(pixels[0], 0);
                        assert_eq!(center, visible);
                        assert_eq!(
                            edge,
                            if effect == Transition::Iris {
                                0
                            } else {
                                visible
                            }
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn reveal_reverses_over_the_same_noninteractive_snapshot() {
        let mut ui = Ui::default();
        let mut canvas = ui.canvas(Viewport::new(640, 480, 480., 1.).unwrap());
        canvas.target(rect(0., 0., 200., 50.), 42, true);
        let library = canvas.finish();
        for ms in [0, 100, 240, 400] {
            let aperture = |d| {
                Transition::Reveal
                    .overlay(d, Duration::from_millis(ms), &library)
                    .unwrap()
            };
            let opening = aperture(Direction::Launch);
            let closing = aperture(Direction::Quit);
            assert!((opening.aperture + closing.aperture - 400.).abs() < 0.01);
            if ms == 240 {
                assert!((opening.aperture - 200.).abs() < 0.01)
            }
            assert_eq!(opening.confirm(), None);
            assert_eq!(closing.hit_test(1., 1.), None);
        }
        assert_eq!(library.confirm(), Some(&42));
        for effect in Transition::ALL {
            assert!(
                effect
                    .overlay(Direction::Launch, effect.duration(), &library)
                    .is_none()
            );
        }
    }
}

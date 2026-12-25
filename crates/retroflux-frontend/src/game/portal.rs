//! A library handoff does not own the worker or start another clock in it.
use super::{Command, Control, Duration, Instant};
use retroflux_ui::clean::{Direction, Transition};

impl<C: Control> super::GameScreen<C> {
    /// The application retains one stationary library display list while we
    /// select a fresh video publication on every draw. No extra game step.
    pub(crate) fn draw_with_library<'a, M: 'a>(
        &mut self,
        presenter: &mut impl super::Presentation,
        size: (u32, u32),
        before_present: impl FnOnce(),
        now: Instant,
        library: impl FnOnce() -> (&'a mut retroflux_ui::Ui, &'a retroflux_ui::Frame<M>),
    ) -> super::AppResult<super::Draw> {
        if size.0 == 0 || size.1 == 0 || (self.portal.waiting() && self.menu_open()) {
            self.portal.interrupt(&mut self.control);
        }
        if self.portal.waiting() && !presenter.direct_frame() && self.frames.latest().is_none() {
            return self.present(presenter, size, before_present, now);
        }
        let Some((effect, direction, elapsed)) =
            self.portal.tick(&mut self.control, now, self.cadence)
        else {
            if matches!(self.portal, Portal::Stopping) {
                // Do not resurrect Pause while the host joins the worker.
                return Ok(super::Draw::default());
            }
            return self.present(presenter, size, before_present, now);
        };
        let (ui, library) = library();
        let overlay = effect
            .overlay(direction, elapsed, library)
            .expect("active handoff");
        if direction == Direction::Launch {
            presenter.draw_overlay(size, ui, &overlay, &mut self.frames, before_present)
        } else {
            let retry =
                presenter.draw_ui(size, ui, &overlay, self.frames.latest(), before_present)?;
            Ok(super::Draw {
                retry,
                presented: None,
            })
        }
    }
}

#[derive(Default)]
pub(crate) enum Portal {
    #[default]
    Direct,
    Waiting(Transition),
    Moving {
        effect: Transition,
        direction: Direction,
        start: Instant,
        next: Instant,
    },
    Playing(Transition),
    Stopping,
}

impl Portal {
    pub fn configure(&mut self, effect: Transition) {
        if matches!(self, Self::Direct) && effect != Transition::Instant {
            *self = Self::Waiting(effect);
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Moving { next, .. } => Some(*next),
            _ => None,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Moving { .. } | Self::Stopping)
    }

    pub fn command(&mut self, control: &mut impl Control, command: Command) {
        if command == Command::Quit
            && let Self::Playing(effect) = *self
        {
            let now = Instant::now();
            // Never resume a paused core just to animate an exit. Changing
            // battery RAM after confirming quit would change what is saved.
            *self = Self::Moving {
                effect,
                direction: Direction::Quit,
                start: now,
                next: now,
            };
        } else {
            control.command(command)
        }
    }

    pub fn interrupt(&mut self, control: &mut impl Control) {
        match *self {
            Self::Moving {
                direction: Direction::Quit,
                ..
            } => {
                *self = Self::Stopping;
                control.command(Command::Quit);
            }
            Self::Moving { effect, .. } | Self::Waiting(effect) => *self = Self::Playing(effect),
            _ => (),
        }
    }

    #[cfg(test)]
    pub fn fast_forward(&mut self) {
        let Self::Moving { start, effect, .. } = self else {
            panic!("expected an active handoff")
        };
        *start -= effect.duration();
    }

    pub fn waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }

    /// The opening clock starts with the first available image, not the
    /// launch request. Publications can drive draws faster than this timer.
    pub fn tick(
        &mut self,
        control: &mut impl Control,
        now: Instant,
        cadence: crate::cadence::Cadence,
    ) -> Option<(Transition, Direction, Duration)> {
        if let Self::Waiting(effect) = *self {
            *self = Self::Moving {
                effect,
                direction: Direction::Launch,
                start: now,
                next: now,
            };
        }
        let Self::Moving {
            effect,
            direction,
            start,
            next,
        } = self
        else {
            return None;
        };
        let elapsed = now.saturating_duration_since(*start);
        if elapsed >= effect.duration() {
            self.interrupt(control);
            return None;
        }
        *next = cadence.next(*start, now).min(*start + effect.duration());
        Some((*effect, *direction, elapsed))
    }
}

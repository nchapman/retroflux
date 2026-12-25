//! Presentation recovery shared by window and fixed-panel providers.

/// One self-scheduled wake per run of misses. A successful swap rearms the
/// budget but cannot consume a wake the host has not yet polled.
#[derive(Default)]
pub struct Redraw {
    pending: bool,
    requested: bool,
}

impl Redraw {
    pub fn missed(&mut self) {
        self.pending |= !self.requested;
        self.requested = true;
    }

    pub fn presented(&mut self) {
        self.requested = false;
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn take(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

/// Only these WSI failures permit continued use of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Busy,
    Outdated,
    Lost,
    Fatal,
}

#[cfg(feature = "vulkan")]
pub fn vulkan(error: &ash::vk::Result) -> Failure {
    use ash::vk::Result as Vk;
    match *error {
        Vk::TIMEOUT | Vk::NOT_READY => Failure::Busy,
        Vk::ERROR_OUT_OF_DATE_KHR => Failure::Outdated,
        Vk::ERROR_SURFACE_LOST_KHR => Failure::Lost,
        _ => Failure::Fatal,
    }
}

#[cfg(feature = "vulkan")]
pub fn vulkan_error(error: &(dyn std::error::Error + 'static)) -> Failure {
    error
        .downcast_ref::<ash::vk::Result>()
        .map_or(Failure::Fatal, vulkan)
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rebuild {
    #[default]
    None,
    Chain,
    Surface,
}

#[derive(Default)]
pub struct Recovery {
    next: Rebuild,
    replaced: bool,
    suboptimal: bool,
}

impl Recovery {
    /// The provider retires old images and performs any requested rebuild
    /// before acquiring. Never loop on a busy or continuously resizing window.
    pub fn acquire<T, E>(
        &mut self,
        mut attempt: impl FnMut(Rebuild) -> Result<T, E>,
        classify: impl Fn(&E) -> Failure,
    ) -> Result<Option<T>, E> {
        for _ in 0..2 {
            match attempt(self.next) {
                Ok(image) => {
                    self.next = Rebuild::None;
                    return Ok(Some(image));
                }
                Err(error) => match classify(&error) {
                    Failure::Busy => {
                        self.next = Rebuild::None;
                        return Ok(None);
                    }
                    failure => self.invalidate(failure).map_err(|()| error)?,
                },
            }
        }
        Ok(None)
    }

    fn invalidate(&mut self, failure: Failure) -> Result<(), ()> {
        self.next = match failure {
            Failure::Outdated => Rebuild::Chain,
            Failure::Lost if !self.replaced => {
                self.replaced = true;
                Rebuild::Surface
            }
            _ => return Err(()),
        };
        Ok(())
    }

    /// Never reuse an acquired but unpresented image. A successful present
    /// supersedes this request.
    pub fn abandon(&mut self) {
        if self.next == Rebuild::None {
            self.next = Rebuild::Chain;
        }
    }

    pub(crate) fn success(&mut self, suboptimal: bool) {
        self.next = if suboptimal && !self.suboptimal {
            Rebuild::Chain
        } else {
            Rebuild::None
        };
        self.suboptimal = suboptimal;
        self.replaced = false;
    }

    /// A successful acquire alone does not rearm surface replacement.
    /// Persistent SUBOPTIMAL should cost only one rebuild until optimal again.
    pub fn presented<E>(
        &mut self,
        result: Result<bool, E>,
        classify: impl FnOnce(&E) -> Failure,
    ) -> Result<bool, E> {
        match result {
            Ok(suboptimal) => {
                self.success(suboptimal);
                Ok(true)
            }
            Err(error) => {
                self.invalidate(classify(&error)).map_err(|()| error)?;
                Ok(false)
            }
        }
    }
}

#[test]
fn only_one_self_scheduled_redraw_until_success() {
    let mut redraw = Redraw::default();
    for expected in [true, false, false] {
        redraw.missed();
        assert_eq!(redraw.take(), expected);
    }
    redraw.presented();
    redraw.missed();
    assert!(redraw.take());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "vulkan")]
    use ash::vk::Result as Vk;

    #[test]
    fn success_rearms_redraw_without_erasing_an_unpolled_request() {
        let mut redraw = Redraw::default();
        redraw.missed();
        redraw.presented();
        assert!(redraw.pending());
        assert!(redraw.take());
        assert!(!redraw.pending());
        redraw.missed();
        assert!(redraw.take());
    }

    #[test]
    fn abandoned_images_force_rebuild_without_downgrading_surface_loss() {
        let mut recovery = Recovery::default();
        recovery.abandon();
        let acquire = |state: &mut Recovery| state.acquire(Ok::<_, Failure>, |failure| *failure);
        assert_eq!(acquire(&mut recovery), Ok(Some(Rebuild::Chain)));

        assert_eq!(
            recovery.presented(Err(Failure::Lost), |failure| *failure),
            Ok(false)
        );
        recovery.abandon();
        assert_eq!(acquire(&mut recovery), Ok(Some(Rebuild::Surface)));
    }

    #[test]
    fn fatal_failure_during_replacement_is_not_a_transient_miss() {
        let mut recovery = Recovery::default();
        let result = recovery.acquire::<(), _>(
            |work| match work {
                Rebuild::None => Err(Failure::Lost),
                Rebuild::Surface => Err(Failure::Fatal),
                Rebuild::Chain => panic!("lost surface needs replacement"),
            },
            |failure| *failure,
        );
        assert_eq!(result, Err(Failure::Fatal));
    }

    #[cfg(feature = "vulkan")]
    #[test]
    fn raw_and_wrapped_vulkan_providers_report_the_same_failures() {
        for (code, expected) in [
            (Vk::TIMEOUT, Failure::Busy),
            (Vk::NOT_READY, Failure::Busy),
            (Vk::ERROR_OUT_OF_DATE_KHR, Failure::Outdated),
            (Vk::ERROR_SURFACE_LOST_KHR, Failure::Lost),
            (Vk::ERROR_DEVICE_LOST, Failure::Fatal),
            (Vk::ERROR_OUT_OF_HOST_MEMORY, Failure::Fatal),
        ] {
            let wrapped: Box<dyn std::error::Error> = code.into();
            assert_eq!(vulkan(&code), expected);
            assert_eq!(vulkan_error(wrapped.as_ref()), expected);
        }
        let validation: Box<dyn std::error::Error> = "invalid replacement surface".into();
        assert_eq!(vulkan_error(validation.as_ref()), Failure::Fatal);
    }

    #[test]
    fn scripted_providers_share_rebuild_order_and_bound_stale_acquires() {
        use Rebuild::*;
        let stale = Failure::Outdated;
        let lost = Failure::Lost;
        let mut recovery = Recovery::default();
        let mut calls = Vec::new();
        for (results, expected) in [
            (vec![Err(stale), Err(stale)], vec![None, Chain]),
            (vec![Err(Failure::Busy)], vec![Chain]),
            (vec![Err(Failure::Busy)], vec![None]),
            (vec![Err(lost), Err(stale)], vec![None, Surface]),
            (vec![Ok(7)], vec![Chain]),
        ] {
            let mut script = results.into_iter();
            let image = recovery
                .acquire(
                    |work| {
                        calls.push(work);
                        script.next().unwrap()
                    },
                    |failure| *failure,
                )
                .unwrap();
            assert_eq!(calls, expected);
            calls.clear();
            assert!(script.next().is_none());
            if image.is_some() {
                assert_eq!(image, Some(7));
                // No successful presentation on the replacement yet.
                assert_eq!(recovery.presented(Err(lost), |failure| *failure), Err(lost));
            }
        }
    }

    #[test]
    fn presentation_rearms_replacement_and_coalesces_suboptimal_runs() {
        let mut recovery = Recovery::default();
        for _ in 0..2 {
            assert!(
                !recovery
                    .presented(Err(Failure::Lost), |failure| *failure)
                    .unwrap()
            );
            for (expected, suboptimal) in [
                (Rebuild::Surface, true),
                (Rebuild::Chain, true),
                (Rebuild::None, false),
            ] {
                recovery
                    .acquire(
                        |work| {
                            assert_eq!(work, expected);
                            Ok::<_, Failure>(())
                        },
                        |failure| *failure,
                    )
                    .unwrap();
                recovery.abandon();
                assert!(
                    recovery
                        .presented(Ok::<_, Failure>(suboptimal), |failure| *failure)
                        .unwrap()
                );
            }
        }
    }

    #[cfg(feature = "vulkan")]
    #[test]
    fn fatal_device_and_allocation_errors_never_retry() {
        for error in [
            Vk::ERROR_DEVICE_LOST,
            Vk::ERROR_OUT_OF_DEVICE_MEMORY,
            Vk::ERROR_UNKNOWN,
        ] {
            let mut recovery = Recovery::default();
            let mut calls = 0;
            assert_eq!(
                recovery.acquire::<(), _>(
                    |_| {
                        calls += 1;
                        Err(error)
                    },
                    vulkan
                ),
                Err(error)
            );
            assert_eq!(calls, 1);
            assert_eq!(recovery.presented(Err(error), vulkan), Err(error));
        }
    }
}

use super::*;

#[derive(Default)]
pub(super) struct Overlay {
    indicator: Option<&'static str>,
    notice: Option<(Instant, String)>,
    pub(super) device: Option<String>,
    pub(super) reset: Option<Instant>,
}

impl Overlay {
    pub(super) fn press_reset(&mut self, now: Instant) -> bool {
        if self.reset.take().is_some_and(|end| now < end) {
            return true;
        }
        self.reset = Some(now + Duration::from_secs(3));
        false
    }

    pub(super) fn apply_status(&mut self, status: Status, now: Instant) {
        self.indicator = status.indicator;
        self.notice =
            (!status.message.is_empty()).then(|| (now + Duration::from_secs(2), status.message));
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        match (self.reset, self.notice.as_ref().map(|(end, _)| *end)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn label(&mut self, now: Instant) -> Option<&str> {
        if self.reset.is_some_and(|end| end <= now) {
            self.reset = None;
        }
        if self.notice.as_ref().is_some_and(|(end, _)| *end <= now) {
            self.notice = None;
        }
        if self.reset.is_some() {
            Some("Press H again to reset")
        } else if self.device.is_some() {
            self.device.as_deref()
        } else {
            self.notice
                .as_ref()
                .map(|(_, text)| text.as_str())
                .or(self.indicator)
        }
    }
}

#[test]
fn reset_confirmation_prompt_survives_worker_notices_until_expiry() {
    let start = std::time::Instant::now();
    let mut overlay = Overlay::default();
    assert!(!overlay.press_reset(start));
    assert_eq!(overlay.label(start), Some("Press H again to reset"));
    overlay.apply_status(
        Status {
            indicator: Some("Muted"),
            message: "Autosaved".into(),
            ..Status::default()
        },
        start + Duration::from_secs(1),
    );
    assert_eq!(
        overlay.label(start + Duration::from_secs(1)),
        Some("Press H again to reset")
    );
    assert_eq!(overlay.deadline(), Some(start + Duration::from_secs(3)));
    // Once the 3s reset window expires, the underlying indicator returns.
    assert_eq!(overlay.label(start + Duration::from_secs(3)), Some("Muted"));
}

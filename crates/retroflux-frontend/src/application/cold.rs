//! A boot hint is an equality check, never a path or a request to search the card.
use super::{AppResult, Application, Launch};
use crate::playback::{Game, LaunchPlan};
use std::task::Poll;

fn marker(game: &retroflux_library::Game) -> String {
    let id = blake3::hash(game.path.as_os_str().as_encoded_bytes());
    format!("pause-v1:{id}\n")
}

impl Application<Game> {
    pub(super) fn sleep_selection(&self) -> Option<String> {
        if self.playing() {
            return Some(marker(self.launched.as_ref()?).trim_end().to_owned());
        }
        Some("library".into())
    }

    /// Poll alongside `update` during startup only. Consume the hint on either
    /// Ready result. The normal resolver still chooses the core and save layout.
    pub fn cold_resume(&mut self, hint: &[u8]) -> Poll<Option<LaunchPlan>> {
        if self.playing() || self.setup_visible() {
            return Poll::Ready(None);
        }
        let game = match self
            .menu
            .resume_selection(|game| marker(game).as_bytes() == hint)
        {
            Poll::Pending => {
                self.menu.transition_view(super::ViewAction::Input);
                return Poll::Pending;
            }
            Poll::Ready(Some(game)) => game,
            _ => return Poll::Ready(None),
        };
        let launch = Launch {
            game: game.clone(),
            fresh: false,
            adopt: false,
            platform: self.platform,
        };
        let Some(plan) = self.resolver().and_then(|r| r.plan(launch).ok()) else {
            return Poll::Ready(None);
        };
        self.begin_launch(&game, true);
        self.menu.transition_view(super::ViewAction::Input);
        Poll::Ready(Some(plan.resume_paused()))
    }

    /// Join before checking the worker's save receipt. Neither a library exit
    /// nor a successful join without an automatic state authorizes a relaunch.
    pub fn shutdown_with_resume(&mut self, result: AppResult<()>) -> AppResult<Option<String>> {
        let receipt = self.game.as_ref().map(Game::resume_receipt);
        self.shutdown(result)?;
        if receipt.is_some_and(|saved| saved()) {
            return Ok(self.launched.as_ref().map(marker));
        }
        Ok(None)
    }
}

//! A bounded NES controller experiment. Rebuild the surviving prefix from
//! power-on on undo; no save-state assumptions or discarded inputs in the recording.
use clap::ArgMatches;
use retroflux_core::{Button, InputSource};
use serde_json::{Value, json};

use super::journal::Journal;
use super::player::{ask, key};
use super::{AppResult, Frame, Peer, Player, Route, Screen, action};

const DIRECTIONS: [&str; 9] = [
    "neutral",
    "up",
    "down",
    "left",
    "right",
    "up+left",
    "up+right",
    "down+left",
    "down+right",
];
const BUTTONS: [&str; 4] = ["a", "b", "start", "select"];
const HISTORY: usize = 4;

struct Move {
    label: String,
    frames: Vec<Frame>,
}

impl Move {
    fn new(direction: usize, buttons: [usize; 4], previous: Frame, hold: usize) -> AppResult<Self> {
        let mut base = Frame::default();
        let mut terms = Vec::new();
        if direction != 0 {
            base = action::parse(DIRECTIONS[direction])?;
            terms.push(DIRECTIONS[direction].to_owned());
        }
        let mut frames = vec![base; hold];
        for (button, mode) in BUTTONS.into_iter().zip(buttons) {
            if mode == 0 {
                continue;
            }
            let mask = action::parse(button)?;
            let range = if mode == 1 {
                // Make a fresh edge even if the last move held this button.
                let was_down = previous.0[..2].iter().zip(&mask.0).any(|(a, b)| a & b != 0);
                let start = usize::from(was_down);
                terms.push(format!("tap {button}"));
                start..(start + 4).min(hold - 1)
            } else {
                terms.push(format!("hold {button}"));
                0..hold
            };
            for frame in &mut frames[range] {
                frame.0[0] |= mask.0[0];
                frame.0[1] |= mask.0[1];
            }
        }
        let label = if terms.is_empty() {
            "idle".into()
        } else {
            terms.join(" + ")
        };
        Ok(Self { label, frames })
    }
}

struct Turn {
    frame: usize,
    before: Screen,
    action: String,
}

struct Attempt {
    from: usize,
    moves: String,
    outcome: Screen,
}

#[derive(Default)]
struct Timeline {
    turns: Vec<Turn>,
    attempt: Option<Attempt>,
}

fn question(id: &str, instructions: &str, descriptions: &[&str]) -> Value {
    let options = descriptions
        .iter()
        .enumerate()
        .map(|(i, description)| json!({"key":key(i), "description":description}))
        .collect::<Vec<_>>();
    json!({"id":id, "type":"choice", "instructions":instructions, "options":options})
}

impl Timeline {
    fn request(
        &self,
        current: &Screen,
        previous: Frame,
        goal: &str,
        hold: usize,
        allow_undo: bool,
    ) -> Value {
        let mut images = Vec::new();
        let mut label = |screen: &Screen| {
            let Some(pic) = screen else {
                return "no image".to_owned();
            };
            let index = images
                .iter()
                .position(|url| url == &pic.url)
                .unwrap_or_else(|| {
                    images.push(pic.url.clone());
                    images.len() - 1
                });
            format!("image {}", index + 1)
        };
        let mut state = format!(
            "NES. Goal: {goal}\nEach move lasts {hold} frames. All controls act simultaneously. Tap presses briefly then releases; hold keeps down.\n"
        );
        let mut undo = Vec::new();
        for turn in &self.turns {
            let before = label(&turn.before);
            state.push_str(&format!(
                "Frame {} ({before}) --{}--> ",
                turn.frame, turn.action
            ));
            undo.push(format!("Undo to frame {} ({before})", turn.frame));
        }
        let pad = previous.joypad(0);
        let held: Vec<_> = Button::ALL
            .into_iter()
            .filter(|&b| pad.pressed(b))
            .collect();
        state.push_str(&format!("Now: {}. P1 held: {held:?}.", label(current)));
        if let Some(attempt) = &self.attempt {
            state.push_str(&format!(
                "\nDiscarded attempt from frame {}: {} led to {}. Try a different approach.",
                attempt.from,
                attempt.moves,
                label(&attempt.outcome)
            ));
        }
        let mut decisions = vec![question(
            "direction",
            "Choose the D-pad direction now.",
            &DIRECTIONS,
        )];
        for button in BUTTONS {
            decisions.push(question(
                button,
                &format!("Choose the NES {} button state now.", button.to_uppercase()),
                &["Released", "Tap", "Hold"],
            ));
        }
        if allow_undo && !undo.is_empty() {
            let mut options = vec!["Continue playing from now"];
            options.extend(undo.iter().rev().map(String::as_str));
            decisions.push(question("timeline", "Continue unless you made a mistake. Undo only to retry a mistake; it discards later inputs and costs this turn.", &options));
        }
        json!({"state":state, "images":images, "decisions":decisions, "order_passes":2})
    }

    fn push(&mut self, turn: Turn) {
        if self.turns.len() == HISTORY {
            self.turns.remove(0);
        }
        self.turns.push(turn);
        if self
            .attempt
            .as_ref()
            .is_some_and(|a| a.from < self.turns[0].frame)
        {
            self.attempt = None;
        }
    }

    fn undo(&mut self, count: usize, remember: bool, outcome: Screen) -> usize {
        let discarded = self.turns.split_off(self.turns.len() - count);
        let from = discarded[0].frame;
        self.attempt = remember.then(|| Attempt {
            from,
            moves: discarded
                .iter()
                .map(|t| t.action.as_str())
                .collect::<Vec<_>>()
                .join(", then "),
            outcome,
        });
        from
    }
}

// Match by ID, not response order. Validate even the controls ignored on undo.
fn selections(request: &Value, answer: &Value) -> AppResult<[usize; 6]> {
    let questions = request["decisions"].as_array().unwrap();
    let replies = answer["decisions"]
        .as_array()
        .filter(|a| a.len() == questions.len())
        .ok_or("expected one answer per controller decision")?;
    let mut result = [0; 6];
    for (slot, q) in result.iter_mut().zip(questions) {
        let reply = replies
            .iter()
            .find(|r| r["id"] == q["id"] && r["type"] == "choice")
            .ok_or("missing or invalid controller decision")?;
        *slot = q["options"]
            .as_array()
            .unwrap()
            .iter()
            .position(|o| o["key"] == reply["choice"])
            .ok_or("invalid controller choice")?;
    }
    Ok(result)
}

pub(super) fn play(
    args: &ArgMatches,
    mode: &str,
    player: &Player,
    route: &mut Route,
    mut live: Peer,
    capture: &mut Option<Journal>,
) -> AppResult<()> {
    let Player::Model { endpoint, goal, .. } = player else {
        unreachable!()
    };
    let decisions = *args.get_one::<u32>("decisions").unwrap();
    let hold = *args.get_one::<u32>("hold").unwrap() as usize;
    let mut timeline = Timeline::default();
    for i in 1..=decisions {
        let current = player.screen(&mut live)?;
        let previous = route.steps.last().map(|s| s.0).unwrap_or_default();
        let request = timeline.request(
            &current,
            previous,
            goal,
            hold,
            mode != "direct" && i < decisions,
        );
        if let Some(log) = capture {
            log.event(
                "decision",
                json!({"frame":route.steps.len(),"current":log.view(&current)?}),
            )?;
        }
        let answer = ask(capture, "direct", endpoint, &request, route.deadline)?;
        let [direction, a, b, start, select, undo] = selections(&request, &answer)?;
        if let Some(log) = capture {
            log.event(
                "selected",
                json!({"indices": [direction, a, b, start, select, undo]}),
            )?;
        }
        if undo != 0 {
            let frame = timeline.undo(undo, mode == "memory", current);
            live.close()?;
            route.steps.truncate(frame);
            live = route.replay(args, None)?;
            if let Some(log) = capture {
                log.rewind(frame)?;
            }
            eprintln!("Decision {i}: undo {undo} → frame {frame}");
            continue;
        }
        let next = Move::new(direction, [a, b, start, select], previous, hold)?;
        let frame = route.steps.len();
        for input in next.frames {
            let step = route.advance(&mut live, route.steps.len() + 1, input)?;
            let shutdown = step.shutdown;
            route.steps.push((input, step));
            if shutdown {
                break;
            }
        }
        if let Some(log) = capture {
            log.played(route, frame, &next.label, &player.screen(&mut live)?)?;
            if route.steps.last().unwrap().1.shutdown {
                log.stop = "shutdown";
            }
        }
        eprintln!("Decision {i}: {} → frame {}", next.label, route.steps.len());
        if route.steps.last().unwrap().1.shutdown {
            break;
        }
        timeline.push(Turn {
            frame,
            before: current,
            action: next.label,
        });
    }
    live.close()
}

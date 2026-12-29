//! Private append-only evidence, independent of recordings and checkpoint state.
//! Only the coordinator writes. A process exit can leave an unreferenced image
//! or temporary file, but never half a published event.
use std::fs::DirBuilder;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;

use base64::prelude::{BASE64_STANDARD, Engine};
use serde_json::{Value, json};

use super::super::suite::digest;
use super::player::{self, FollowUp};
use super::{AppResult, ArgMatches, Decision, Frame, Gesture, Path, PathBuf, Route, Screen};

pub(super) struct Journal {
    dir: PathBuf,
    next: u64,
    decision: Option<u64>,
    // End frame and event id for each committed move on the current branch.
    path: Vec<(usize, u64)>,
    pub stop: &'static str,
}

impl Journal {
    pub fn create(dir: &Path, args: &ArgMatches) -> AppResult<Self> {
        if dir.extension().is_none_or(|ext| ext != "rfdecisions") {
            return Err("--capture-decisions requires a new .rfdecisions directory".into());
        }
        DirBuilder::new().mode(0o700).create(dir)?;
        let mut journal = Self {
            dir: dir.to_owned(),
            next: 1,
            decision: None,
            path: Vec::new(),
            stop: "decision_budget",
        };
        journal.event("session", json!({
            "schema": 1, "status": "incomplete", "lab": env!("CARGO_PKG_VERSION"),
            "prompt_version": 1, "player": args.get_one::<String>("player"),
            "goal": args.get_one::<String>("goal"), "tip": args.get_one::<String>("player-tip"),
            "experiment": args.get_one::<String>("experiment"), "live": args.get_flag("live"),
            "hold": args.get_one::<u32>("hold"), "decisions": args.get_one::<u32>("decisions"),
            "until_goal": args.contains_id("until-goal"), "preview": args.get_one::<String>("preview"),
            "grid": args.get_flag("preview-grid"), "prefer_new": args.get_flag("prefer-new-views"),
            "planner_every": args.get_one::<u32>("planner-every"),
            "rewind": args.get_flag("planner-rewind"), "recovery": args.get_flag("planner-recovery"),
        }))?;
        Ok(journal)
    }

    pub fn opening(
        &mut self,
        args: &ArgMatches,
        route: &Route,
        prefix: u64,
        player: &super::Player,
    ) -> AppResult<()> {
        // Only record control names after validation. Option overrides can
        // contain paths or secrets; never serialize the argument map.
        let controls = |name| {
            args.get_many::<String>(name)
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        };
        let model = match player {
            super::Player::Model { endpoint, .. } => {
                super::endpoint::upstream(endpoint).map(|(_, id)| id)
            }
            _ => None,
        };
        self.event("machine", json!({
            "core_blake3": digest(args.get_one::<PathBuf>("core").unwrap())?,
            "content_id": blake3::Hash::from(route.start.content.unwrap()).to_string(),
            "prefix_frames": prefix, "model": model,
            "prefix_blake3": args.get_one::<PathBuf>("prefix-input").map(|p| digest(p)).transpose()?,
            "single_pad": route.single_pad, "reference": route.layout.reference, "candidate": route.layout.candidate,
            "rumble": args.get_flag("rumble"), "choices": controls("choice"),
            "probe": controls("probe-control"), "after": args.get_one::<String>("preview-after"),
        }))?;
        Ok(())
    }

    fn publish(&self, name: &str, bytes: &[u8]) -> AppResult<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(bytes)?;
        file.persist_noclobber(self.dir.join(name))?;
        Ok(())
    }

    pub fn event(&mut self, kind: &str, mut data: Value) -> AppResult<u64> {
        let id = self.next;
        data["id"] = json!(id);
        data["kind"] = json!(kind);
        data["parent"] = json!(self.path.last().map(|p| p.1));
        if let Some(decision) = self.decision {
            data["decision"] = json!(decision);
        }
        self.publish(&format!("{id:012}.json"), &serde_json::to_vec(&data)?)?;
        match kind {
            "decision" => self.decision = Some(id),
            "played" | "rewind" => self.decision = None,
            _ => {}
        }
        self.next += 1;
        Ok(id)
    }

    fn png(&self, bytes: &[u8]) -> AppResult<String> {
        let name = format!("{}.png", blake3::hash(bytes));
        if !self.dir.join(&name).try_exists()? {
            self.publish(&name, bytes)?;
        }
        Ok(name)
    }

    pub fn view(&self, screen: &Screen) -> AppResult<Value> {
        let Some(picture) = screen else {
            return Ok(Value::Null);
        };
        Ok(json!(self.png(
            picture.original.as_deref().ok_or("missing original view")?
        )?))
    }

    pub fn decision(
        &mut self,
        turn: &Decision,
        actions: &[(&str, Gesture)],
        previous: Frame,
        frame: usize,
        advice: Option<&str>,
        counts: &[usize],
    ) -> AppResult<()> {
        let mut past = Vec::new();
        for (screen, buttons, steps) in &turn.filmstrip.past {
            past.push(json!({"view":self.view(screen)?, "action":buttons, "frames":steps}));
        }
        let mut options = Vec::new();
        for (i, (choice, (name, gesture))) in turn.choices.iter().zip(actions).enumerate() {
            let after = match &choice.after {
                Some(FollowUp::Preview(action, screen)) => {
                    json!({"action":action,"view":self.view(screen)?})
                }
                Some(FollowUp::Shutdown(action)) => json!({"action":action,"shutdown":true}),
                None => Value::Null,
            };
            let inputs = gesture
                .frames(previous, turn.hold)
                .map(|f| BASE64_STANDARD.encode(f.0))
                .collect::<Vec<_>>();
            options.push(json!({"key":player::key(i),"action":name,"inputs":inputs,
                "view":self.view(&choice.screen)?,"after":after,"responsive":choice.responsive,
                "shutdown":choice.shutdown,"preview_frames":choice.steps.len(),
                "new_images":choice.new_images,"changes":choice.changes,"uses":counts[i]}));
        }
        self.event(
            "decision",
            json!({"frame":frame,"past":past,"current":self.view(&turn.filmstrip.current)?,
            "held":turn.held,"advice":advice,"options":options}),
        )?;
        Ok(())
    }

    pub fn played(
        &mut self,
        route: &Route,
        start: usize,
        action: &str,
        view: &Screen,
    ) -> AppResult<()> {
        let frame = route.steps.len();
        let inputs = route.steps[start..]
            .iter()
            .map(|(f, _)| BASE64_STANDARD.encode(f.0))
            .collect::<Vec<_>>();
        let id = self.event(
            "played",
            json!({"frame":frame,"action":action,"inputs":inputs,"view":self.view(view)?}),
        )?;
        self.path.push((frame, id));
        Ok(())
    }

    // Resolve labels against the *current* branch, never global frame numbers.
    pub fn boundary(&self, frame: usize) -> Option<u64> {
        self.path
            .binary_search_by_key(&frame, |p| p.0)
            .ok()
            .map(|i| self.path[i].1)
    }

    pub fn rewind(&mut self, frame: usize) -> AppResult<()> {
        let keep = self.path.partition_point(|(end, _)| *end <= frame);
        let discarded = self.path[keep..].iter().map(|p| p.1).collect::<Vec<_>>();
        self.event(
            "rewind",
            json!({"frame": frame, "destination": self.boundary(frame), "discarded": discarded}),
        )?;
        self.path.truncate(keep);
        Ok(())
    }

    pub fn finish(&mut self, result: &AppResult<()>, path: &Path) -> AppResult<()> {
        let (status, stop, recording) = match result {
            Ok(()) => ("complete", self.stop, Some(digest(path)?)),
            Err(error) if error.to_string() == super::TIME_BUDGET => {
                ("failed", "time_budget", None)
            }
            Err(_) => ("failed", "error", None),
        };
        self.event(
            "end",
            json!({"status":status,"stop":stop,
            "route":self.path.iter().map(|p|p.1).collect::<Vec<_>>(),"recording_blake3":recording}),
        )?;
        Ok(())
    }

    // Replace only generated image fields. Text (even text resembling a data
    // URL) and every image/option position remain exactly as transmitted.
    pub fn request(&mut self, role: &str, request: &Value) -> AppResult<u64> {
        let mut body = request.clone();
        let replace = |url: &mut Value| -> AppResult<()> {
            let data = url
                .as_str()
                .and_then(|s| s.strip_prefix("data:image/png;base64,"))
                .ok_or("expected a PNG request image")?;
            *url = json!({"png":self.png(&BASE64_STANDARD.decode(data)?)?});
            Ok(())
        };
        if let Some(images) = body.get_mut("images").and_then(Value::as_array_mut) {
            for image in images {
                replace(image)?;
            }
        }
        if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
            for message in messages {
                if let Some(parts) = message["content"].as_array_mut() {
                    for part in parts.iter_mut().filter(|p| p["type"] == "image_url") {
                        replace(&mut part["image_url"]["url"])?;
                    }
                }
            }
        }
        self.event("request", json!({"role":role,"body":body}))
    }
}

// Never persist the transport envelope, errors, arbitrary provider metadata,
// headers or environment. Keep candidate answers even when validation fails.
pub(super) fn response(role: &str, reply: &Value) -> Value {
    let mut data = json!({});
    for key in ["model", "model_version", "system_fingerprint"] {
        if let Some(name) = reply[key]
            .as_str()
            .filter(|s| super::endpoint::valid_model_id(s))
        {
            data[key] = json!(name);
        }
    }
    for key in [
        "prompt_tokens",
        "completion_tokens",
        "input_tokens",
        "output_tokens",
        "total_tokens",
        "cost",
        "cost_usd",
    ] {
        if reply["usage"][key].is_number() {
            data["usage"][key] = reply["usage"][key].clone();
        }
    }
    for key in ["cost", "cost_usd", "latency_ms"] {
        if reply[key].is_number() {
            data[key] = reply[key].clone();
        }
    }
    if matches!(role, "player" | "direct") {
        if let Some(answers) = reply["decisions"].as_array() {
            data["decisions"] = answers.iter().map(decision_answer).collect();
        }
    } else if let Some(choices) = reply["choices"].as_array() {
        data["choices"] = choices
            .iter()
            .map(|choice| {
                json!({
                    "finish_reason": token(&choice["finish_reason"]),
                    "content": choice["message"]["content"].as_str(),
                })
            })
            .collect();
    }
    data
}

// These fields are short protocol tokens, not free-form model text.
fn token(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    })
}

fn decision_answer(answer: &Value) -> Value {
    let mut data = json!({
        "id": token(&answer["id"]), "type": token(&answer["type"]),
        "choice": token(&answer["choice"]),
    });
    if let Some(probs) = answer["probabilities"].as_object() {
        for (key, value) in probs {
            if key.len() == 1 && value.is_number() {
                data["probabilities"][key] = value.clone();
            }
        }
    }
    data
}

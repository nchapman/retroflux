//! Rank simulated outcomes, never generate inputs. Only the explicit model
//! player receives images; verification always uses the full diff observations.
use std::cmp::Reverse;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use base64::prelude::{BASE64_STANDARD, Engine};
use clap::ArgMatches;
use serde_json::{Value, json};

use super::{AppResult, Peer, Summary};

pub(super) type Screen = Option<String>;

pub(super) enum Player<'a> {
    First,
    Novelty,
    Model { endpoint: &'a str, goal: &'a str },
}

impl<'a> Player<'a> {
    pub fn new(args: &'a ArgMatches) -> AppResult<Self> {
        let name = args.get_one::<String>("player").unwrap().as_str();
        if name != "model" && (args.contains_id("goal") || args.contains_id("endpoint")) {
            return Err("--endpoint and --goal require --player model".into());
        }
        match name {
            "first" => Ok(Self::First),
            "novelty" => Ok(Self::Novelty),
            "model" => {
                let endpoint = args.get_one::<String>("endpoint").unwrap();
                let goal = args.get_one::<String>("goal").unwrap().trim();
                if !endpoint.starts_with("http://") || goal.is_empty() {
                    return Err("expected a trusted http:// endpoint and nonempty goal".into());
                }
                Ok(Self::Model { endpoint, goal })
            }
            _ => unreachable!("validated by clap"),
        }
    }

    pub fn screen(&self, core: &mut Peer) -> AppResult<Screen> {
        if !matches!(self, Self::Model { .. }) {
            return Ok(None);
        }
        let video = core.screen()?;
        if video.is_empty() {
            return Ok(None);
        }
        Ok(Some(image_url(&video)?))
    }

    pub fn choose(&self, turn: &Decision, counts: &[usize], deadline: Instant) -> AppResult<usize> {
        match self {
            Self::First => Ok(0),
            Self::Novelty => Ok((0..turn.choices.len())
                .max_by_key(|&i| {
                    let c = &turn.choices[i];
                    (
                        !c.shutdown,
                        c.new_images,
                        c.changes,
                        Reverse(counts[i]),
                        Reverse(i),
                    )
                })
                .unwrap()),
            Self::Model { endpoint, goal } => {
                let body = serde_json::to_vec(&turn.request(goal))?;
                let timeout = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(60));
                if timeout.is_zero() {
                    return Err("playtest exceeded ten minutes".into());
                }
                // Images belong only at the selected endpoint. Never follow a
                // redirect or route them through a proxy from the environment.
                let config = ureq::Agent::config_builder()
                    .proxy(None)
                    .max_redirects(0)
                    .timeout_global(Some(timeout))
                    .build();
                let started = Instant::now();
                let mut response = ureq::Agent::new_with_config(config)
                    .post(*endpoint)
                    .header("Content-Type", "application/json")
                    .send(body.as_slice())?;
                if response.status() != 200 {
                    return Err(format!("decision endpoint returned {}", response.status()).into());
                }
                let data = response
                    .body_mut()
                    .with_config()
                    .limit(65536)
                    .read_to_vec()?;
                let answer: Value = serde_json::from_slice(&data)?;
                let selected = selection(&answer, turn.choices.len())?;
                eprintln!(
                    "Model: {} ({:.2}s)",
                    key(selected),
                    started.elapsed().as_secs_f64()
                );
                Ok(selected)
            }
        }
    }
}

// The diff image has a little-endian width, height and presentation count,
// followed by tightly packed RGBA8. Bound image size and enlarge tiny probes.
fn image_url(video: &[u8]) -> AppResult<String> {
    let (header, pixels) = video.split_at_checked(12).ok_or("short video header")?;
    let width = u32::from_le_bytes(header[..4].try_into()?) as usize;
    let height = u32::from_le_bytes(header[4..8].try_into()?) as usize;
    if width == 0
        || height == 0
        || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(pixels.len())
    {
        return Err("invalid video observation".into());
    }
    let longest = width.max(height);
    let scale =
        |n: usize| ((n as u64 * longest.clamp(256, 384) as u64 / longest as u64) as usize).max(1);
    let (w, h) = (scale(width), scale(height));
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * height / h) * width + x * width / w) * 4;
            rgb.extend_from_slice(&pixels[i..i + 3]);
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header()?.write_image_data(&rgb)?;
    Ok(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(png)
    ))
}

pub(super) struct Choice<'a> {
    buttons: &'a str,
    pub steps: Vec<Summary>,
    new_images: usize,
    changes: usize,
    pub shutdown: bool,
    pub screen: Screen,
}

impl<'a> Choice<'a> {
    pub fn observe(
        buttons: &'a str,
        steps: Vec<Summary>,
        seen: &HashSet<[u8; 32]>,
        screen: Screen,
    ) -> Self {
        let empty = *blake3::hash(&[]).as_bytes();
        let mut distinct = HashSet::new();
        let mut changes = 0;
        let mut previous = None;
        for step in &steps {
            let image = step.hashes[0];
            if image != empty {
                if !seen.contains(&image) {
                    distinct.insert(image);
                }
                if previous.is_some_and(|last| last != image) {
                    changes += 1;
                }
                previous = Some(image);
            }
        }
        Self {
            buttons,
            new_images: distinct.len(),
            changes,
            shutdown: steps.last().unwrap().shutdown,
            steps,
            screen,
        }
    }
}

pub(super) struct Decision<'a> {
    pub decision: u32,
    pub frame: usize,
    pub hold: u32,
    pub previous: Option<&'a str>,
    pub screen: Screen,
    pub choices: Vec<Choice<'a>>,
}

fn key(index: usize) -> String {
    char::from(b'A' + index as u8).to_string()
}

impl Decision<'_> {
    fn request(&self, goal: &str) -> Value {
        let mut images = Vec::new();
        let mut label = |screen: &Screen| match screen {
            Some(url) => {
                images.push(url.clone());
                format!("image {}", images.len())
            }
            None => "no image".to_owned(),
        };
        let mut state = format!(
            "Game turn {} at frame {}. Last input: {}. Current screen: {}. Simulated outcomes after holding each input for up to {} steps:",
            self.decision,
            self.frame,
            self.previous.unwrap_or("none"),
            label(&self.screen),
            self.hold
        );
        let options = self
            .choices
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let image = label(&c.screen);
                state.push_str(&format!(
                    "\n{} = {image} ({} for {} steps; {} unseen pictures, {} changes{})",
                    key(i),
                    c.buttons,
                    c.steps.len(),
                    c.new_images,
                    c.changes,
                    if c.shutdown { "; ends play" } else { "" }
                ));
                json!({"key": key(i), "description": format!("{image} ({})", c.buttons)})
            })
            .collect::<Vec<_>>();
        json!({
            "state": state,
            "images": images,
            "order_passes": 2,
            "decisions": [{
                "id": "move", "type": "choice",
                "instructions": format!("{goal} Which simulated outcome best achieves this?"),
                "options": options
            }]
        })
    }
}

fn selection(response: &Value, count: usize) -> AppResult<usize> {
    if let Some([answer]) = response["decisions"].as_array().map(Vec::as_slice)
        && answer["id"] == "move"
        && answer["type"] == "choice"
        && let Some(index) = (0..count).find(|&i| answer["choice"] == key(i))
    {
        return Ok(index);
    }
    Err("decision model did not select a valid move".into())
}

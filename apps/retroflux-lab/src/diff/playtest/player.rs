//! Rank simulated outcomes and handle model transport. Only the explicit model
//! player sends images; verification always uses the full diff observations.
use std::cmp::Reverse;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use base64::prelude::{BASE64_STANDARD, Engine};
use clap::ArgMatches;
use serde_json::{Value, json};

use super::{AppResult, Peer, Summary, journal};

pub(super) type Screen = Option<Picture>;

pub(super) struct Picture {
    pub(super) original: Option<Vec<u8>>,
    pub(super) url: String,
    width: usize,
    rgb: Vec<u8>,
}

impl Picture {
    // Sample the same scaled RGB picture the planner sees. A small patch
    // distinguishes a solid field from an icon even if their centers match.
    pub(super) fn sample(&self, x: u8, y: u8) -> String {
        let bounds = |percent: u8, size: usize| {
            let center = (usize::from(percent) * size / 100).min(size - 1);
            let radius = size / 40;
            center.saturating_sub(radius)..(center + radius + 1).min(size)
        };
        let mut sum = [0usize; 3];
        let mut count = 0;
        let mut low = u8::MAX;
        let mut high = 0;
        let height = self.rgb.len() / (3 * self.width);
        for row in bounds(y, height) {
            for col in bounds(x, self.width) {
                let i = (row * self.width + col) * 3;
                let rgb = &self.rgb[i..i + 3];
                for (total, &value) in sum.iter_mut().zip(rgb) {
                    *total += usize::from(value);
                }
                let brightness = *rgb.iter().max().unwrap();
                low = low.min(brightness);
                high = high.max(brightness);
                count += 1;
            }
        }
        let mean = sum.map(|v| v / count);
        format!("({x}%,{y}%) mean RGB {mean:?}, brightest channel range {low}..{high}")
    }

    // Pixels unique to one outcome can locate a small moving object even on
    // a busy background. Ignore broad changes (camera moves, menus, etc.).
    fn focus(&self, views: &[&Picture]) -> Option<(usize, usize)> {
        if views.len() < 3
            || views
                .iter()
                .any(|p| p.width != self.width || p.rgb.len() != self.rgb.len())
        {
            return None;
        }
        let height = self.rgb.len() / (3 * self.width);
        let mut left = self.width;
        let mut top = height;
        let (mut right, mut bottom, mut count) = (0, 0, 0);
        for (i, pixel) in self.rgb.as_chunks::<3>().0.iter().enumerate() {
            if views
                .iter()
                .any(|other| !std::ptr::eq(*other, self) && &other.rgb[i * 3..i * 3 + 3] == pixel)
            {
                continue;
            }
            let (x, y) = (i % self.width, i / self.width);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            if right - left >= self.width / 4 || bottom - top >= height / 4 {
                return None;
            }
            count += 1;
        }
        (count >= 8).then(|| {
            (
                (left + right + 1) * 50 / self.width,
                (top + bottom + 1) * 50 / height,
            )
        })
    }

    // A blinking sprite or ticking clock needn't count as a new scene.
    // This heuristic is for prompting only, never replay or PNG deduplication.
    fn resembles(&self, other: &Self) -> bool {
        if self.width != other.width || self.rgb.len() != other.rgb.len() {
            return false;
        }
        let pixels = self.rgb.as_chunks::<3>().0;
        let mut changed = 0;
        for (a, b) in pixels.iter().zip(other.rgb.as_chunks::<3>().0) {
            if a != b {
                changed += 1;
                if changed * 100 >= pixels.len() {
                    return false;
                }
            }
        }
        true
    }
}

pub(super) enum Player<'a> {
    First {
        capture: bool,
    },
    Novelty {
        capture: bool,
    },
    Model {
        capture: bool,
        endpoint: String,
        goal: &'a str,
        player_tip: Option<&'a str>,
        prefer_new_views: bool,
        preview_grid: bool,
    },
}

impl<'a> Player<'a> {
    pub fn new(args: &'a ArgMatches) -> AppResult<Self> {
        let name = args.get_one::<String>("player").unwrap().as_str();
        let endpoint = super::decision_url(args)?;
        let prefer_new_views = args.get_flag("prefer-new-views");
        let preview_grid = args.get_flag("preview-grid");
        if preview_grid && name != "model" {
            return Err("--preview-grid requires --player model".into());
        }
        if name != "model" && (args.contains_id("goal") || prefer_new_views) {
            return Err("--goal and --prefer-new-views require --player model".into());
        }
        let capture = args.contains_id("capture-decisions");
        match name {
            "first" => Ok(Self::First { capture }),
            "novelty" => Ok(Self::Novelty { capture }),
            "model" => {
                let goal = args.get_one::<String>("goal").unwrap().trim();
                if goal.is_empty() {
                    return Err("expected a nonempty goal".into());
                }
                let player_tip = args.get_one::<String>("player-tip").map(|tip| tip.trim());
                if player_tip == Some("") {
                    return Err("expected a nonempty --player-tip".into());
                }
                Ok(Self::Model {
                    capture,
                    endpoint: endpoint.expect("model endpoint validated"),
                    goal,
                    player_tip,
                    prefer_new_views,
                    preview_grid,
                })
            }
            _ => unreachable!("validated by clap"),
        }
    }

    pub fn screen(&self, core: &mut Peer) -> AppResult<Screen> {
        let capture = match self {
            Self::First { capture: false } | Self::Novelty { capture: false } => return Ok(None),
            Self::Model { capture, .. } => *capture,
            _ => true,
        };
        let video = core.screen()?;
        if video.is_empty() {
            return Ok(None);
        }
        Ok(Some(picture(&video, capture)?))
    }

    pub fn choose(
        &self,
        turn: &Decision,
        counts: &[usize],
        advice: Option<&str>,
        deadline: Instant,
        capture: &mut Option<journal::Journal>,
    ) -> AppResult<usize> {
        match self {
            Self::First { .. } => Ok(0),
            Self::Novelty { .. } => Ok((0..turn.choices.len())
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
            Self::Model {
                endpoint,
                goal,
                player_tip,
                prefer_new_views,
                preview_grid,
                ..
            } => {
                let started = Instant::now();
                let combined = player_tip
                    .zip(advice)
                    .map(|(tip, plan)| format!("{tip}\n{plan}"));
                let instructions = combined.as_deref().or(advice).unwrap_or(goal);
                let answer = ask(
                    capture,
                    "player",
                    endpoint,
                    &turn.request(instructions, *prefer_new_views, *preview_grid)?,
                    deadline,
                )?;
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

pub(super) fn ask(
    capture: &mut Option<journal::Journal>,
    role: &str,
    endpoint: &str,
    request: &Value,
    deadline: Instant,
) -> AppResult<Value> {
    let Some(log) = capture else {
        return send(endpoint, request, deadline);
    };
    let id = log.request(role, request)?;
    let start = Instant::now();
    let reply = send(endpoint, request, deadline);
    log.event(
        "response",
        json!({
            "request": id, "elapsed_ms": start.elapsed().as_millis(),
            "transport_ok": reply.is_ok(),
            "body": reply.as_ref().ok().map(|body| journal::response(role, body)),
        }),
    )?;
    reply
}

fn send(endpoint: &str, request: &Value, deadline: Instant) -> AppResult<Value> {
    let body = serde_json::to_vec(request)?;
    let timeout = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_secs(60));
    if timeout.is_zero() {
        return Err(super::TIME_BUDGET.into());
    }
    // Images belong only at the selected endpoint. Never follow a
    // redirect or route them through a proxy from the environment.
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .post(endpoint)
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

    Ok(answer)
}

// The diff image has a little-endian width, height and presentation count,
// followed by tightly packed RGBA8. Bound image size and enlarge tiny probes.
fn picture(video: &[u8], capture: bool) -> AppResult<Picture> {
    let (header, pixels) = video.split_at_checked(12).ok_or("short video header")?;
    let width = u32::from_le_bytes(header[..4].try_into()?) as usize;
    let height = u32::from_le_bytes(header[4..8].try_into()?) as usize;
    if width == 0
        || height == 0
        || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(pixels.len())
    {
        return Err("invalid video observation".into());
    }
    let original = if capture {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header()?.write_image_data(pixels)?;
        Some(bytes)
    } else {
        None
    };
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
    Ok(Picture {
        original,
        url: png_url(w, h, &rgb)?,
        width: w,
        rgb,
    })
}

fn png_url(w: usize, h: usize, rgb: &[u8]) -> AppResult<String> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header()?.write_image_data(rgb)?;
    Ok(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(png)
    ))
}

const CELL: usize = 256;
const POSITIONS: [&str; 4] = ["top left", "top right", "bottom left", "bottom right"];

fn grid_url(views: &[&Picture]) -> AppResult<String> {
    let side = 2 * CELL;
    let mut pixels = vec![0; side * side * 3];
    for (i, view) in views.iter().enumerate() {
        let height = view.rgb.len() / (3 * view.width);
        let x = i % 2 * CELL + (CELL - view.width) / 2;
        let y = i / 2 * CELL + (CELL - height) / 2;
        for (row, rgb) in view.rgb.chunks_exact(3 * view.width).enumerate() {
            let start = ((y + row) * side + x) * 3;
            pixels[start..start + rgb.len()].copy_from_slice(rgb);
        }
    }
    png_url(side, side, &pixels)
}

pub(super) enum FollowUp<'a> {
    Preview(&'a str, Screen),
    Shutdown(&'a str),
}

pub(super) struct Choice<'a> {
    buttons: &'a str,
    pub steps: Vec<Summary>,
    pub(super) new_images: usize,
    pub(super) changes: usize,
    pub shutdown: bool,
    pub screen: Screen,
    pub responsive: Option<bool>,
    pub after: Option<FollowUp<'a>>,
}

impl<'a> Choice<'a> {
    pub fn unplayed(buttons: &'a str) -> Self {
        Self {
            buttons,
            steps: Vec::new(),
            new_images: 0,
            changes: 0,
            shutdown: false,
            screen: None,
            responsive: None,
            after: None,
        }
    }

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
            responsive: None,
            after: None,
            steps,
            screen,
        }
    }
}

// Keep decision boundaries, not a sample of wall-clock time. Model latency
// and the number of speculative branches must not change the history.
pub(super) struct Filmstrip<'a> {
    pub(super) past: Vec<(Screen, &'a str, usize)>,
    pub(super) current: Screen,
}

impl<'a> Filmstrip<'a> {
    pub fn new(current: Screen) -> Self {
        Self {
            past: Vec::new(),
            current,
        }
    }

    pub fn advance(&mut self, buttons: &'a str, steps: usize, next: Screen) {
        if self.past.len() == 3 {
            self.past.remove(0);
        }
        let before = std::mem::replace(&mut self.current, next);
        self.past.push((before, buttons, steps));
    }
}

pub(super) struct Decision<'a> {
    pub live: bool,
    pub held: Option<usize>,
    pub hold: u32,
    pub filmstrip: &'a Filmstrip<'a>,
    pub choices: Vec<Choice<'a>>,
}

pub(super) fn key(index: usize) -> String {
    char::from(b'A' + index as u8).to_string()
}

impl Decision<'_> {
    pub(super) fn responsive_choices(&self) -> impl Iterator<Item = &str> {
        self.choices
            .iter()
            .filter(|c| c.responsive == Some(true))
            .map(|c| c.buttons)
    }

    pub(super) fn control_effect(&self, selected: usize) -> (usize, Option<(usize, usize)>) {
        let selected = self.choices[selected].screen.as_ref();
        let mut seen = HashSet::new();
        // Include the selected picture first so duplicate controls don't
        // count as independent perspectives on its location.
        let views: Vec<_> = std::iter::once(selected)
            .chain(self.choices.iter().map(|choice| choice.screen.as_ref()))
            .filter(|picture| seen.insert(picture.map(|p| p.url.as_str())))
            .flatten()
            .collect();
        (seen.len(), selected.and_then(|p| p.focus(&views)))
    }

    fn view_hints(&self) -> Option<Vec<&'static str>> {
        let current = self.filmstrip.current.as_ref()?;
        let mut hints = Vec::new();
        for choice in &self.choices {
            if choice.shutdown {
                return None;
            }
            let preview = choice.screen.as_ref()?;
            hints.push(if preview.resembles(current) {
                "same view"
            } else if self
                .filmstrip
                .past
                .iter()
                .any(|(screen, _, _)| screen.as_ref().is_some_and(|past| preview.resembles(past)))
            {
                "recent view"
            } else {
                "new view"
            });
        }
        // Spend tokens only when the comparison can distinguish alternatives.
        (hints.contains(&"new view") && hints.iter().any(|&h| h != "new view")).then_some(hints)
    }

    fn request(&self, goal: &str, prefer_new_views: bool, preview_grid: bool) -> AppResult<Value> {
        // Number identical PNGs once, but keep every move. Use one layout
        // throughout the request, even if the core changes resolution.
        let past = &self.filmstrip.past;
        let mut seen = HashSet::new();
        let views: Vec<_> = past
            .iter()
            .map(|(s, _, _)| s)
            .chain([&self.filmstrip.current])
            .chain(self.choices.iter().map(|c| &c.screen))
            .chain(self.choices.iter().filter_map(|c| match &c.after {
                Some(FollowUp::Preview(_, screen)) => Some(screen),
                _ => None,
            }))
            .flatten()
            .filter(|v| seen.insert(&v.url))
            .collect();
        let grid = preview_grid
            && views.len() > 1
            && views
                .iter()
                .all(|v| v.width <= CELL && v.rgb.len() <= CELL * v.width * 3);
        let images = if grid {
            views
                .chunks(4)
                .map(grid_url)
                .collect::<AppResult<Vec<_>>>()?
        } else {
            views.iter().map(|v| v.url.clone()).collect()
        };
        let label = |screen: &Screen| {
            let Some(view) = screen else {
                return "no image".to_owned();
            };
            let i = views.iter().position(|v| v.url == view.url).unwrap();
            if grid {
                format!("image {} {}", i / 4 + 1, POSITIONS[i % 4])
            } else {
                format!("image {}", i + 1)
            }
        };
        let mut state = String::new();
        if !past.is_empty() {
            state.push_str("Played: ");
            for (before, buttons, steps) in past {
                state.push_str(&format!("{} --{buttons} ({steps})--> ", label(before)));
            }
        }
        let current = label(&self.filmstrip.current);
        if !past.is_empty() {
            state.push_str(&current);
            state.push('\n');
        }
        if self.live {
            state.push_str(&format!(
                "Now: {current}. Choose the next {} frames based on played screens only.",
                self.hold
            ));
        } else {
            state.push_str(&format!(
                "Now: {current}. Choices preview {} frames.",
                self.hold
            ));
        }

        if self.choices.iter().any(|c| c.buttons.contains([':', '='])) {
            state.push_str(" + combines simultaneous inputs. Each term targets P1 unless prefixed (e.g. p2:b targets P2). Unlisted controls are neutral.");
        }
        if self.choices.iter().any(|c| c.buttons.contains('>')) {
            state.push_str(" button*N>chord taps the button N times, then plays the chord for the rest of the turn.");
        }
        if self.choices.iter().any(|c| c.buttons.contains('~')) {
            state.push_str(
                " ~ means tap for one frame only (second frame of the turn), then release.",
            );
        }
        if self.choices.iter().any(|c| c.buttons.contains('!')) {
            state.push_str(" ! means a fresh press: release first if held, press, then release on the last frame. Plain buttons stay down.");
        }
        if self.choices.iter().any(|c| c.buttons.contains('=')) {
            state.push_str(" lx/ly and rx/ry are left and right stick axes (-32768 to 32767; negative is left/up).");
        }

        if self.choices.iter().any(|c| c.after.is_some()) {
            state.push_str(" 'then' shows one additional hypothetical turn. Compare delayed outcomes, but only the first action is played. Choose again next turn.");
        }
        let hints = if prefer_new_views {
            self.view_hints()
        } else {
            None
        };
        if hints.is_some() {
            state.push_str(" Prefer new views.");
        }
        let mixed = self.choices.iter().any(|c| c.responsive == Some(true))
            && self.choices.iter().any(|c| c.responsive == Some(false));
        let instructions = if mixed {
            let list = self.responsive_choices().collect::<Vec<_>>().join(", ");
            format!(
                "{goal}\nThese moves retained a visible response: {list}. Prefer them for safety, but follow the plan through an intended transition even if it temporarily stops responding. Avoid waiting indefinitely."
            )
        } else {
            goal.to_owned()
        };
        let options = self
            .choices
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let held = c.buttons != "idle" && self.held == Some(i);
                let prefix = if held { "hold " } else { "" };
                let mut description = format!("{prefix}{}", c.buttons);
                if !self.live {
                    description.push_str(&format!(" → {}", label(&c.screen)));
                }
                match &c.after {
                    Some(FollowUp::Preview(follow, screen)) => {
                        description.push_str(&format!(" then {follow} → {}", label(screen)))
                    }
                    Some(FollowUp::Shutdown(follow)) => {
                        description.push_str(&format!(" (then {follow} ends play)"))
                    }
                    None => {}
                }
                if let Some(hints) = &hints {
                    description.push_str(&format!(" ({})", hints[i]));
                }
                if let Some(response) = c.responsive {
                    description.push_str(if response {
                        " (retains control)"
                    } else {
                        " (no control response)"
                    });
                }
                if c.shutdown {
                    description.push_str(&format!(" (ends play after {} steps)", c.steps.len()));
                }
                json!({ "key": key(i), "description": description })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "state": state,
            "images": images,
            "order_passes": 2,
            "decisions": [{
                "id": "move", "type": "choice",
                "instructions": instructions,
                "options": options
            }]
        }))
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

#[cfg(test)]
mod tests {
    use super::{Choice, Decision, Filmstrip, Picture};

    #[test]
    fn mixed_actions_reach_model_options_and_history_verbatim() {
        let label = "p1:lx=-123+p1:a+p2:ry=400+p2:b";
        let mut filmstrip = Filmstrip::new(None);
        filmstrip.advance(label, 3, None);
        let choice = |buttons| Choice {
            buttons,
            steps: Vec::new(),
            new_images: 0,
            changes: 0,
            shutdown: false,
            responsive: None,
            after: None,
            screen: None,
        };
        let turn = Decision {
            live: false,
            held: Some(1),
            hold: 3,
            filmstrip: &filmstrip,
            choices: vec![choice("idle"), choice(label)],
        };
        let request = turn.request("goal", false, false).unwrap();
        let state = request["state"].as_str().unwrap();
        assert!(state.contains(label));
        assert!(state.contains("P1"));
        assert!(state.contains("rx/ry"));
        assert_eq!(
            request["decisions"][0]["options"][1]["description"],
            format!("hold {label} → no image")
        );
    }

    #[test]
    fn mixed_control_hints_name_the_escape_without_forcing_a_choice() {
        let choice = |buttons, response| Choice {
            buttons,
            steps: Vec::new(),
            new_images: 0,
            changes: 0,
            shutdown: false,
            screen: None,
            responsive: Some(response),
            after: None,
        };
        let turn = Decision {
            live: false,
            held: None,
            hold: 3,
            filmstrip: &Filmstrip::new(None),
            choices: vec![choice("right", false), choice("left", true)],
        };
        let request = turn.request("Find the exit", false, false).unwrap();
        let decision = &request["decisions"][0];
        let instructions = decision["instructions"].as_str().unwrap();
        assert!(instructions.contains("response: left."));
        assert!(instructions.contains("Find the exit"));
        assert_eq!(decision["options"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn grid_uses_partial_sheets_and_falls_back_for_large_views() {
        let mut turn = Decision {
            live: false,
            held: None,
            hold: 3,
            filmstrip: &Filmstrip::new(None),
            choices: ["idle", "a", "b", "left", "right", "up"]
                .into_iter()
                .zip([1, 2, 3, 4, 5, 1])
                .map(|(buttons, color)| Choice {
                    buttons,
                    steps: Vec::new(),
                    new_images: 0,
                    changes: 0,
                    shutdown: false,
                    responsive: None,
                    after: None,
                    screen: Some(Picture {
                        original: None,
                        url: format!("picture {color}"),
                        width: 1,
                        rgb: vec![color; 3],
                    }),
                })
                .collect(),
        };
        let grid = turn.request("goal", false, true).unwrap();
        assert_eq!(grid["images"].as_array().unwrap().len(), 2);
        let options = &grid["decisions"][0]["options"];
        assert_eq!(options[4]["description"], "right → image 2 top left");
        assert_eq!(options[5]["description"], "up → image 1 top left");
        for (width, height) in [(257, 1), (1, 257)] {
            let last = turn.choices[4].screen.as_mut().unwrap();
            last.width = width;
            last.rgb = vec![5; width * height * 3];
            assert_eq!(
                turn.request("goal", false, true).unwrap(),
                turn.request("goal", false, false).unwrap()
            );
        }
    }

    #[test]
    fn sample_clips_at_edges_and_distinguishes_pattern_from_solid() {
        let mut picture = Picture {
            original: None,
            url: String::new(),
            width: 40,
            rgb: vec![100; 40 * 40 * 3],
        };
        picture.rgb[..3].fill(0);
        assert!(
            picture
                .sample(0, 0)
                .contains("[75, 75, 75], brightest channel range 0..100")
        );
        assert!(
            picture
                .sample(100, 100)
                .contains("[100, 100, 100], brightest channel range 100..100")
        );
    }

    #[test]
    fn focus_locates_local_control_effects_but_not_whole_scene_changes() {
        let sprite = |x: usize| {
            let mut rgb = vec![0; 100 * 100 * 3];
            for y in 70..80 {
                let start = (y * 100 + x) * 3;
                rgb[start..start + 30].fill(200);
            }
            Picture {
                original: None,
                url: String::new(),
                width: 100,
                rgb,
            }
        };
        let (left, middle, right) = (sprite(20), sprite(45), sprite(70));
        assert_eq!(middle.focus(&[&left, &middle, &right]), Some((50, 75)));
        assert_eq!(middle.focus(&[&left, &middle]), None);
        let mut flash = sprite(20);
        flash.rgb.fill(255);
        assert_eq!(flash.focus(&[&left, &flash, &right]), None);
    }

    #[test]
    fn view_similarity_ignores_less_than_one_percent_of_pixels() {
        let blank = || Picture {
            original: None,
            url: String::new(),
            width: 20,
            rgb: vec![0; 20 * 10 * 3],
        };
        let mut preview = blank();
        preview.rgb[..3].fill(255);
        assert!(preview.resembles(&blank()));
        preview.rgb[3] = 1;
        assert!(!preview.resembles(&blank()));
        preview.rgb.fill(0);
        preview.width = 10;
        assert!(!preview.resembles(&blank()));
    }
}

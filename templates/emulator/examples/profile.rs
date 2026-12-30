//! One native pass over the fixed synthetic fixture. Lab joins and checks the passes.
use native_{{crate}}::Core;
use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::profile as worker;
use retroflux_test_host::{CountingHost, TestHost, bench, conformance::Frame};
use serde_json::{Value, json};
use std::io;

const FRAMES: usize = 120;

// Only this stack, not power-on, pre-roll or verification, counts as a sample.
#[inline(never)]
fn profile_window(player: &mut CountingHost<Core>, frames: &[Frame]) -> Result<(), CoreError> {
    std::hint::black_box(worker::advance(player, frames))
}

fn main() -> Result<(), CoreError> {
    let mut flags = std::collections::BTreeMap::new();
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        if flags
            .insert(flag, args.next().ok_or("missing value")?)
            .is_some()
        {
            return Err("duplicate flag".into());
        }
    }
    let mode = flags.remove("--mode").ok_or("missing mode")?;
    let first: usize = flags.remove("--first").ok_or("missing first")?.parse()?;
    let count = flags.remove("--frames").map(|n| n.parse()).transpose()?;
    let window = worker::window(first, count, FRAMES)?;
    let repeat = flags
        .remove("--repeat")
        .map(|n| n.parse::<usize>())
        .transpose()?
        .unwrap_or(1);
    let repeat = worker::repeats(repeat)?;
    if !flags.is_empty() || (mode != "sample" && repeat != 1) {
        return Err("invalid profile arguments".into());
    }
    let mut input = io::stdin().lock();
    let line = worker::workload_line(&mut input, 4095)?;
    // Lab overlays this harness on the base, not the worktree's profile.json.
    let identity = "0".repeat(64);
    let fixture = json!({
        "project": "{{name}}",
        "cases": [{
            "suite": "synthetic", "id": "bar", "frames": FRAMES,
            "content_id": identity, "recording_checksum": identity
        }]
    });
    if serde_json::from_slice::<Value>(&line)? != fixture {
        return Err("expected the synthetic fixture".into());
    }
    let script = [Frame::default(); FRAMES];
    let prefix = &script[..window.start];
    let frames = &script[window.clone()];
    if mode == "sample" && !cfg!(feature = "profile") {
        return worker::sample(input, io::stdout().lock(), repeat, window.end, |_| {
            let mut host = TestHost::<Core>::load_counting(Content::None)?;
            worker::advance(&mut host, prefix)?;
            profile_window(&mut host, frames)
        });
    }
    if !matches!(
        (mode.as_str(), cfg!(feature = "profile")),
        ("time", false) | ("summary" | "instrument", true)
    ) {
        return Err("wrong build for profile mode".into());
    }
    let mut row = measure(prefix, frames)?;
    // Identify the whole fixture on a fresh machine, not just the window.
    row["digest"] = bench::replay_digest::<Core>("bar", Content::None, &script)?.into();
    row["first"] = json!(first);
    row["name"] = json!("synthetic/bar");
    for key in ["content_id", "recording_checksum"] {
        row[key] = fixture["cases"][0][key].clone();
    }
    println!("{row}");
    Ok(())
}

fn measure(prefix: &[Frame], frames: &[Frame]) -> Result<Value, CoreError> {
    let mut player = TestHost::<Core>::load_counting(Content::None)?;
    worker::advance(&mut player, prefix)?;
    #[cfg(not(feature = "profile"))]
    return Ok(json!({"ns": worker::timings(&mut player, frames)?}));
    #[cfg(feature = "profile")]
    {
        use native_{{crate}}::profile;
        profile::take(); // Discard pre-roll.
        let series = worker::counters(&mut player, frames, worker::MAX_CELLS, |session, host| {
            Ok((session.step(host)?, profile::take()))
        })?;
        Ok(json!({"counters": series}))
    }
}

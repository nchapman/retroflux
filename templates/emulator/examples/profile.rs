//! One native pass over the fixed synthetic fixture. Lab joins and checks the passes.
use native_{{crate}}::Core;
use retroflux_sdk::{Content, CoreError, Step};
use retroflux_test_host::{AudioCount, LatestAv, TestHost, VideoCount, bench};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

type Player = TestHost<Core, VideoCount, AudioCount, LatestAv>;
const FRAMES: usize = 120;

fn advance(host: &mut Player, count: usize) -> Result<(), CoreError> {
    if count > 0 && host.run_frames(count)? != Step::Continue {
        return Err("unexpected synthetic shutdown".into());
    }
    Ok(())
}

// Only this stack, not power-on, pre-roll or verification, counts as a sample.
#[inline(never)]
fn profile_window(host: &mut Player, count: usize) -> Result<(), CoreError> {
    for _ in 0..count {
        advance(host, 1)?;
    }
    Ok(())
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
    if !(1..=FRAMES).contains(&first) {
        return Err("first outside fixture".into());
    }
    let left = FRAMES - first + 1;
    let count = flags
        .remove("--frames")
        .map(|n| n.parse())
        .transpose()?
        .unwrap_or(left);
    let repeat = flags
        .remove("--repeat")
        .map(|n| n.parse::<usize>())
        .transpose()?
        .unwrap_or(1);
    if !flags.is_empty() || !(1..=left).contains(&count) || !(1..=1000).contains(&repeat) {
        return Err("invalid profile arguments".into());
    }
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    input.by_ref().take(4096).read_until(b'\n', &mut line)?;
    // Lab overlays this harness on the base, not the worktree's profile.json.
    let identity = "0".repeat(64);
    let fixture = json!({
        "project": "{{name}}",
        "cases": [{
            "suite": "synthetic", "id": "bar", "frames": FRAMES,
            "content_id": identity, "recording_checksum": identity
        }]
    });
    if line.last() != Some(&b'\n') || serde_json::from_slice::<Value>(&line)? != fixture {
        return Err("expected the synthetic fixture".into());
    }
    if mode == "sample" && !cfg!(feature = "profile") {
        println!("READY");
        io::stdout().flush()?;
        if input.fill_buf()?.first() != Some(&b'\n') {
            return Err("missing sampler acknowledgement".into());
        }
        for _ in 0..repeat {
            let mut host = TestHost::<Core>::load_counting(Content::None)?;
            advance(&mut host, first - 1)?;
            profile_window(&mut host, count)?;
        }
        println!("DONE");
        return Ok(());
    }
    if !matches!(
        (mode.as_str(), cfg!(feature = "profile")),
        ("time", false) | ("summary" | "instrument", true)
    ) {
        return Err("wrong build for profile mode".into());
    }
    let mut host = TestHost::<Core>::load_counting(Content::None)?;
    advance(&mut host, first - 1)?;
    let mut row = measure(host, count)?;
    // Discard aggregate timing. Only the independent full replay digest is needed.
    let result = bench::run::<Core>(
        "bar",
        Content::None,
        bench::Inputs::Synthetic {
            warmup: 0,
            frames: FRAMES,
        },
    )?;
    row["digest"] = json!(result.digest);
    row["first"] = json!(first);
    row["name"] = json!("synthetic/bar");
    for key in ["content_id", "recording_checksum"] {
        row[key] = fixture["cases"][0][key].clone();
    }
    println!("{row}");
    Ok(())
}

#[cfg(not(feature = "profile"))]
fn measure(mut host: Player, count: usize) -> Result<Value, CoreError> {
    let mut times = Vec::with_capacity(count);
    for _ in 0..count {
        let start = std::time::Instant::now();
        advance(&mut host, 1)?;
        times.push(start.elapsed().as_nanos().max(1));
    }
    Ok(json!({"ns": times}))
}

#[cfg(feature = "profile")]
fn measure(mut host: Player, count: usize) -> Result<Value, CoreError> {
    use native_{{crate}}::profile;
    let mut counters = std::collections::BTreeMap::<_, Vec<_>>::new();
    profile::take(); // Discard pre-roll.
    for _ in 0..count {
        advance(&mut host, 1)?;
        for (name, value) in profile::take() {
            counters.entry(name).or_default().push(value);
        }
    }
    Ok(json!({"counters": counters}))
}

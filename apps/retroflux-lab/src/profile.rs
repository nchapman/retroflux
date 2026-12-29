//! Only the explicit capture command executes native code.
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command, value_parser};
use tempfile::NamedTempFile;

use crate::AppResult;

const MAX_BYTES: u64 = retroflux_profile::MAX_BYTES as u64;

const PROFILE_HELP: &str = r#"Start with capture.json from a port's profiling task, not the generated report.json.
Analysis is offline. Only profile capture (Unix) runs trusted native code.

  retroflux-lab profile report --input capture.json --output report.json --html index.html

Read report.md for leads, then open index.html locally. Zoom and pin a selection
to compare work. Zooming doesn't narrow stack samples; capture that interval again.

Choose the question:
  Different scenes, same build?    profile report --help (see --control)
  Same workload, different builds? profile compare --help (paired captures)
  Shared hotspots across routes?   profile opportunities --input capture.json

Report and compare write new files. Analysis queries print JSON to stdout.
ROM-free walkthrough and capture format: docs/profiling.md"#;

const REPORT_HELP: &str = r#"Examples (use fresh output paths each time):
  retroflux-lab profile report --input capture.json --output report.json --html index.html

  retroflux-lab profile report --input slow.json --control fast.json \
    --output windows.json --html windows.html

  retroflux-lab profile report --input slow.json --control fast.json \
    --repeat-target slow2.json --repeat-control fast2.json \
    --counter ppu.indexed_pixels --lead 2 --output runs.json --html runs.html

Use --input repeatedly for distinct routes, not repeated measurements.
With --control, use one unpaired route per file, disjoint intervals of the same
recording and build, and at least 100 stack samples per file. The target comes
first. This explains a scene difference, not a speedup.

Inspect the numbered leads before choosing a counter. Only select a leaf that
performs the counted work. Estimated ns/event needs positive work and at least
10 leaf hits per side. Omit --counter and --lead to inspect ranks alone.

For repeatability, supply fresh captures of both original intervals in matching
order. Digests and frame counters must match each side. Up to 8 pairs, 32 MiB
combined. The timeline shows the original target; repeats track leads by symbol."#;

pub fn command() -> Command {
    let file = |name| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(PathBuf))
            .required(true)
    };
    let captures = || {
        file("input")
            .action(clap::ArgAction::Append)
            .help("Capture JSON; repeat for distinct unpaired routes from one build")
    };
    let report = |name| {
        Command::new(name)
            .arg(if name == "report" {
                captures()
            } else {
                file("input").help("Candidate capture JSON")
            })
            .arg(file("output").help("New analysis JSON file"))
            .arg(file("html").help("New self-contained interactive report"))
            .arg(
                file("markdown")
                    .required(false)
                    .help("New Markdown brief (default: --output with .md extension)"),
            )
    };
    Command::new("profile")
        .about("Inspect native frame timings, work counters and sampled stacks")
        .after_help(PROFILE_HELP)
        .subcommand_required(true)
        .subcommand(report("report").about("Explore routes, contrast sampled windows or check repeatability")
            .after_help(REPORT_HELP)
            .arg(Arg::new("counter").long("counter")
                .help("Choose validation routes for this counter; with --control, compare volume"))
            .arg(Arg::new("lead").long("lead").value_parser(value_parser!(usize))
                .help("Estimate ns/event for a 1-based lead in run 1 (requires --control and --counter)"))
            .arg(file("repeat-target").required(false).action(clap::ArgAction::Append)
                .help("Independent capture of the same target interval; pair in order with --repeat-control"))
            .arg(file("repeat-control").required(false).action(clap::ArgAction::Append)
                .help("Independent control capture for each --repeat-target (up to seven repeats)"))
            .arg(file("control").required(false)
                .help("Contrast one sampled input with a disjoint window of the same route and build")))
        .subcommand(Command::new("opportunities")
            .about("Print shared work patterns, coverage and sampled hotspots as JSON")
            .after_help("Example:\n  retroflux-lab profile opportunities --input capture.json\n\nInspect workload coverage and shared hotspots before picking a counter.\nUse report for the interactive view; use breakdown for one counter.")
            .arg(captures()))
        .subcommand(Command::new("contrast")
            .about("Find similar work at different frame times across routes or fixed windows")
            .after_help(r#"Example:
  retroflux-lab profile contrast --input map.json --counter ppu.rows \
    --counter cpu.dispatch --frames 240 --tolerance-pct 5

Print the widest timing gap as JSON. Each counter must match within the
tolerance relative to the larger mean. A null pair means no qualifying gap.
Check pair.drilldowns for port recipes and pair.distributions for related
work in each window, when declared. Use pair.faster and pair.slower with
explain; confirm on fresh captures."#)
            .arg(captures())
            .arg(Arg::new("counter").long("counter").required(true).action(clap::ArgAction::Append)
                .help("Match mean events per frame for this counter; repeat to require all"))
            .arg(Arg::new("frames").long("frames").value_parser(value_parser!(usize))
                .help("Compare complete nonoverlapping windows of this size instead of whole routes"))
            .arg(Arg::new("tolerance-pct").long("tolerance-pct").default_value("10")
                .value_parser(value_parser!(u32).range(0..=100))
                .help("Maximum percent difference in each matched counter (0 for exact)")))
        .subcommand(Command::new("breakdown")
            .about("Rank routes by events per frame and show bucket shares, peaks and missing coverage")
            .after_help("Example:\n  retroflux-lab profile breakdown --input capture.json --counter dma.bytes\n\nPrint JSON. Missing counters are not zero; work volume is not elapsed time.")
            .arg(captures())
            .arg(Arg::new("counter").long("counter").required(true).help("Exact counter name")))
        .subcommand(Command::new("explain")
            .about("Contrast slow and typical frames with contextual work and sampling evidence as JSON")
            .after_help(r#"Example:
  retroflux-lab profile explain --input map.json --case ntsc/demo \
    --first 101 --frames 60 --counter dma.bytes

Use the exact case name and absolute frame numbers from the report.
A narrower interval excludes whole-capture stacks. Recapture it to sample it."#)
            .arg(file("input").help("Capture JSON (not report JSON)"))
            .arg(Arg::new("case").long("case").help("Exact route name, required for a suite"))
            .arg(Arg::new("first").long("first").value_parser(value_parser!(u64).range(1..)).help("Absolute one-based start frame (default: capture start)"))
            .arg(Arg::new("frames").long("frames").value_parser(value_parser!(u64).range(1..)).help("Frame count (default: through capture end)"))
            .arg(Arg::new("counter").long("counter").help("Include a specific counter even if constant or outside the top associations")))
        .subcommand(
            report("compare")
                .about("Compare two builds on identical workloads from one paired run")
                .after_help(r#"Example:
  retroflux-lab profile compare --base base.json --input candidate.json \
    --output pair.json --html pair.html

Use matching ab-ba captures (same pair_id, toolchain, ordered cases, intervals
and digests). Independent runs or different scenes are not paired measurements.
Negative change is faster. A verdict needs at least six trial pairs and a 95%
median interval entirely beyond ±2%. Read pair.md and inspect individual routes.
Matching digests check repeatability, not hardware correctness."#)
                .arg(file("base").help("Base capture from the same paired run")),
        )
}

fn read(path: &Path) -> AppResult<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err("expected a regular capture file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("profile capture exceeds 32 MiB".into());
    }
    Ok(bytes)
}

fn directory(path: &Path) -> AppResult<PathBuf> {
    let parent = path.parent().ok_or("expected a report file name")?;
    Ok(Path::new(".").join(parent).canonicalize()?)
}

fn pending(path: &Path, data: &str) -> AppResult<NamedTempFile> {
    // Even a dangling link occupies the name for persist_noclobber.
    match path.symlink_metadata() {
        Ok(_) => return Err("profile destination exists; choose new paths".into()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let mut file = NamedTempFile::new_in(directory(path)?)?;
    file.write_all(data.as_bytes())?;
    Ok(file)
}

fn investigation(
    args: &ArgMatches,
    captures: &[&[u8]],
    mut remaining: u64,
    name: &str,
) -> AppResult<retroflux_profile::ReportFiles> {
    let counter = args.get_one::<String>("counter").map(String::as_str);
    let lead = args.get_one::<usize>("lead").copied();
    let paths = |key| {
        args.get_many::<PathBuf>(key)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
    };
    let targets = paths("repeat-target");
    let controls = paths("repeat-control");
    if targets.len() != controls.len() || targets.len() > 7 {
        return Err("provide 1–7 matching --repeat-target and --repeat-control pairs".into());
    }
    let Some(control) = args.get_one::<PathBuf>("control") else {
        if !targets.is_empty() {
            return Err("repeats require --control".into());
        }
        return Ok(retroflux_profile::render_investigation_with_lead(
            captures, None, counter, lead, name,
        )?);
    };
    let [target] = captures else {
        return Err("--control needs exactly one --input".into());
    };
    let mut read_more = |path: &PathBuf| -> AppResult<Vec<u8>> {
        let input = read(path)?;
        remaining = remaining
            .checked_sub(input.len() as u64)
            .ok_or("combined captures exceed 32 MiB")?;
        Ok(input)
    };
    let control = read_more(control)?;
    let mut repeats = Vec::new();
    for (t, c) in targets.into_iter().zip(controls) {
        repeats.push((read_more(t)?, read_more(c)?));
    }
    let mut pairs = vec![(*target, control.as_slice())];
    pairs.extend(repeats.iter().map(|(t, c)| (t.as_slice(), c.as_slice())));
    Ok(retroflux_profile::render_repeats(
        &pairs, counter, lead, name,
    )?)
}

pub fn run(args: &ArgMatches) -> AppResult<()> {
    let (mode, args) = args.subcommand().unwrap();
    #[cfg(unix)]
    if mode == "capture" {
        return crate::native::run(args, crate::native::Driver::Capture);
    }
    let path = |name: &str| args.get_one::<PathBuf>(name).unwrap().as_path();
    let mut inputs = Vec::new();
    let mut remaining = MAX_BYTES;
    for file in args.get_many::<PathBuf>("input").unwrap() {
        let input = read(file)?;
        remaining = remaining
            .checked_sub(input.len() as u64)
            .ok_or("combined captures exceed 32 MiB")?;
        inputs.push(input);
    }
    let captures: Vec<_> = inputs.iter().map(Vec::as_slice).collect();
    if matches!(mode, "explain" | "opportunities" | "breakdown" | "contrast") {
        let result = if mode == "explain" {
            retroflux_profile::explain(
                captures[0],
                args.get_one::<String>("case").map(String::as_str),
                args.get_one::<u64>("first").copied(),
                args.get_one::<u64>("frames").copied(),
                args.get_one::<String>("counter").map(String::as_str),
            )?
        } else if mode == "contrast" {
            let counters: Vec<_> = args
                .get_many::<String>("counter")
                .unwrap()
                .map(String::as_str)
                .collect();
            retroflux_profile::contrast(
                &captures,
                &counters,
                args.get_one::<usize>("frames").copied(),
                *args.get_one::<u32>("tolerance-pct").unwrap(),
            )?
        } else if mode == "breakdown" {
            retroflux_profile::breakdown(&captures, args.get_one::<String>("counter").unwrap())?
        } else {
            retroflux_profile::opportunities(&captures)?
        };
        writeln!(std::io::stdout().lock(), "{result}")?;
        return Ok(());
    }
    let base = (mode == "compare")
        .then(|| read(path("base")))
        .transpose()?;
    let output = path("output");
    let name = output
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let files = if mode == "report" {
        investigation(args, &captures, remaining, name)?
    } else {
        retroflux_profile::render_bundle(&captures, base.as_deref(), name)?
    };
    let default_brief = output.with_extension("md");
    let brief = args
        .get_one::<PathBuf>("markdown")
        .unwrap_or(&default_brief);
    let mut pending_files = Vec::new();
    let mut destinations = std::collections::BTreeSet::new();
    for (path, data) in [
        (output, files.json),
        (path("html"), files.html),
        (brief.as_path(), files.markdown),
    ] {
        let name = path.file_name().ok_or("expected a report file name")?;
        if !destinations.insert(directory(path)?.join(name)) {
            return Err("use separate JSON, HTML and Markdown destinations".into());
        }
        pending_files.push((path, pending(path, &data)?));
    }
    publish(pending_files)
}

fn publish(files: Vec<(&Path, NamedTempFile)>) -> AppResult<()> {
    // Separate paths cannot be committed atomically. Never unlink by path
    // on a late failure: a concurrent writer could have replaced an output.
    for (published, (path, file)) in files.into_iter().enumerate() {
        file.persist_noclobber(path).map_err(|err| {
            format!("profile publication failed after {published} outputs (JSON, HTML, Markdown order): {}", err.error)
        })?;
    }
    Ok(())
}

#[test]
fn late_conflict_preserves_the_competing_file_and_reports_partial_publication() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("report.json");
    let second = dir.path().join("index.html");
    let files = vec![
        (first.as_path(), pending(&first, "json").unwrap()),
        (second.as_path(), pending(&second, "html").unwrap()),
    ];
    std::fs::write(&second, "concurrent").unwrap();
    let error = publish(files).unwrap_err();
    assert!(error.to_string().contains("after 1 output"));
    assert_eq!(std::fs::read_to_string(first).unwrap(), "json");
    assert_eq!(std::fs::read_to_string(second).unwrap(), "concurrent");
}

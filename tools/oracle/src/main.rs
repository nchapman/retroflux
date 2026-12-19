//! Opt-in capture. All paths are relative to the workspace, never a user installation.
use std::fs::{self, File};
use std::io::{self, Error};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use retroflux_oracle::{Frontend, SCENARIOS, Scenario};

mod playback;

const ROOT: &str = "target/oracle";
const APP: &str = "RetroArch.app";
const EXE: &str = "RetroArch.app/Contents/MacOS/RetroArch";
const REFERENCE: &str = "ed90b54434a2899de0ddbfed59f335255fb462c8691bd970a1a761ebb5656d65";
const VERSION: &str = "Version: 1.22.2 (Git 69a4f0ea) Nov 20 2025";
const DIAGNOSTIC: &str = "libretroflux_test_core.dylib";
const PULSE: &str = "libretroflux_pulse_libretro.dylib";
const CONFIG: &str = include_str!("../../../tests/compatibility/retroarch.cfg");
const FRAMES: &str = "3";
const TIMEOUT: Duration = Duration::from_secs(20);

fn sha256(file: &Path) -> io::Result<String> {
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(File::open(file)?)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let hash = text.split_whitespace().next().unwrap_or_default();
    if !output.status.success() || hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::other(format!("cannot hash {}", file.display())));
    }
    Ok(hash.to_owned())
}

fn isolated(exe: &Path, home: &Path) -> io::Result<Command> {
    for name in ["tmp", "config", "system", "save", "states"] {
        fs::create_dir_all(home.join(name))?;
    }
    let mut command = Command::new(exe);
    command
        .current_dir(home)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("CFFIXED_USER_HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("TMPDIR", home.join("tmp/"))
        .stdin(Stdio::null())
        .stdout(File::create(home.join("stdout"))?)
        .stderr(File::create(home.join("stderr"))?);
    Ok(command)
}

// --max-frames cannot stop a hang during setup or teardown. Avoid pipe
// backpressure by redirecting both streams to the run directory above.
fn execute(command: &mut Command, timeout: Duration) -> io::Result<i32> {
    let mut child = command.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return status
                .code()
                .ok_or_else(|| Error::other(format!("frontend terminated: {status}")));
        }
        if start.elapsed() >= timeout {
            child.kill()?;
            child.wait()?;
            return Err(Error::new(
                io::ErrorKind::TimedOut,
                "frontend exceeded time budget",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn config(home: &Path, scenario: Scenario) -> io::Result<String> {
    retroarch_config(home, scenario == Scenario::Memory)
}

fn retroarch_config(home: &Path, save: bool) -> io::Result<String> {
    let path = home
        .to_str()
        .filter(|s| !s.contains(['"', '\n', '\r', '\\']))
        .ok_or_else(|| {
            Error::other("workspace path cannot be represented in a RetroArch config")
        })?;
    Ok(CONFIG
        .replace("@SAVE@", if save { "true" } else { "false" })
        .replace("@HOME@", path))
}

fn run(root: &Path, capture: &Path, scenario: Scenario, frontend: Frontend) -> io::Result<()> {
    let home = capture.join(scenario.name()).join(frontend.name());
    let core = capture.join(if scenario.pulse() { PULSE } else { DIAGNOSTIC });
    let mut command = match frontend {
        Frontend::RetroArch => {
            let mut cmd = isolated(&root.join(EXE), &home)?;
            let settings = home.join("retroarch.cfg");
            fs::write(&settings, config(&home, scenario)?)?;
            cmd.arg("--config")
                .arg(settings)
                .arg("-L")
                .arg(core)
                .args(["--max-frames", FRAMES]);
            cmd
        }
        Frontend::Retroflux => {
            let mut cmd = isolated(&capture.join("retroflux"), &home)?;
            cmd.args(["run", "--core"]).arg(core).args([
                "--headless",
                "--frames",
                FRAMES,
                "--system-dir",
                "system",
                "--save-dir",
                "save",
            ]);
            cmd
        }
    };
    let trace = home.join("events");
    command
        .env("RETROFLUX_SCENARIO", scenario.name())
        .env("RETROFLUX_TRACE", &trace);
    if let Some((name, bytes)) = scenario.content() {
        let path = home.join(name);
        fs::write(&path, bytes)?;
        command.arg(path);
    }
    let status = execute(&mut command, TIMEOUT)?;
    fs::write(home.join("exit"), status.to_string())?;
    if status != frontend.exit_code(scenario) || !trace.is_file() {
        return Err(Error::other(format!(
            "unexpected exit {status} or missing trace; see {}",
            home.display()
        )));
    }
    Ok(())
}

fn builds(dir: &Path) -> io::Result<String> {
    let mut records = String::new();
    for name in ["retroflux", DIAGNOSTIC, PULSE] {
        records.push_str(&format!("{name} {}\n", sha256(&dir.join(name))?));
    }
    Ok(records)
}

fn manifest(dir: &Path) -> io::Result<String> {
    let mut records =
        format!("v1 macos-arm64 frames={FRAMES} input=neutral\n{VERSION}\nRetroArch {REFERENCE}\n");
    records.push_str(&fs::read_to_string(dir.join("platform"))?);
    records.push_str(&fs::read_to_string(dir.join("retroflux-version/stdout"))?);
    records.push_str(&builds(dir)?);
    for scenario in SCENARIOS {
        for frontend in [Frontend::Retroflux, Frontend::RetroArch] {
            let home = dir.join(scenario.name()).join(frontend.name());
            if frontend == Frontend::RetroArch
                && fs::read_to_string(home.join("retroarch.cfg"))? != config(&home, scenario)?
            {
                return Err(Error::other("configuration differs from scenario"));
            }
            let content = if let Some((name, bytes)) = scenario.content() {
                if fs::read(home.join(name))? != bytes {
                    return Err(Error::other("content differs from scenario"));
                }
                sha256(&home.join(name))?
            } else {
                "none".into()
            };
            let status = fs::read_to_string(home.join("exit"))?;
            if status != frontend.exit_code(scenario).to_string() {
                return Err(Error::other("unexpected exit status"));
            }
            records.push_str(&format!(
                "{} {} exit={status} content={content} events={}\n",
                scenario.name(),
                frontend.name(),
                sha256(&home.join("events"))?
            ));
        }
    }
    Ok(records)
}

fn start_capture(root: &Path) -> io::Result<(String, PathBuf)> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err(Error::other("capture requires macOS ARM64"));
    }
    if sha256(&root.join(EXE))? != REFERENCE
        || !Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "--deep"])
            .arg(root.join(APP))
            .status()?
            .success()
    {
        return Err(Error::other("RetroArch pin or signature mismatch"));
    }
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(Error::other)?
        .as_nanos()
        .to_string();
    let dir = root.join(&id);
    fs::create_dir(&dir)?;
    println!("Capture: {}", dir.display());
    let version = dir.join("version");
    if execute(
        isolated(&root.join(EXE), &version)?.arg("--version"),
        TIMEOUT,
    )? != 0
        || !fs::read_to_string(version.join("stdout"))?
            .lines()
            .any(|line| line == VERSION)
    {
        return Err(Error::other("unexpected RetroArch version"));
    }
    Ok((id, dir))
}

fn capture(root: &Path) -> io::Result<()> {
    let (id, dir) = start_capture(root)?;
    for name in ["retroflux", DIAGNOSTIC, PULSE] {
        fs::copy(root.join("build/debug").join(name), dir.join(name))?;
    }
    let platform = Command::new("/usr/bin/sw_vers").output()?;
    if !platform.status.success()
        || execute(
            isolated(&dir.join("retroflux"), &dir.join("retroflux-version"))?.arg("--version"),
            TIMEOUT,
        )? != 0
    {
        return Err(Error::other("cannot record host and Retroflux versions"));
    }
    fs::write(dir.join("platform"), platform.stdout)?;
    let original = builds(&dir)?;
    for scenario in SCENARIOS {
        for frontend in [Frontend::Retroflux, Frontend::RetroArch] {
            println!("  {} / {}", scenario.name(), frontend.name());
            run(root, &dir, scenario, frontend)?;
        }
    }
    if original != builds(&dir)? || sha256(&root.join(EXE))? != REFERENCE {
        return Err(Error::other("binaries changed during capture"));
    }
    fs::write(dir.join("manifest"), manifest(&dir)?)?;
    fs::write(dir.join("id"), id)?;
    fs::rename(dir.join("id"), root.join("latest"))
}

fn latest(root: &Path) -> io::Result<PathBuf> {
    let id = fs::read_to_string(root.join("latest"))
        .map_err(|e| Error::other(format!("run mise run oracle:capture first ({e})")))?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::other("invalid capture ID"));
    }
    let dir = root.join(id);
    if fs::read_to_string(dir.join("manifest"))? != manifest(&dir)? {
        return Err(Error::other(
            "capture changed; rerun mise run oracle:capture",
        ));
    }
    Ok(dir)
}

fn compare(dir: &Path) -> io::Result<()> {
    println!("Capture: {}", dir.display());
    println!("Counts: Retroflux / RetroArch (informational)");
    let mut failed = false;
    for scenario in SCENARIOS {
        let check = |frontend: Frontend| {
            let path = dir
                .join(scenario.name())
                .join(frontend.name())
                .join("events");
            retroflux_oracle::check(
                scenario,
                frontend,
                &fs::read_to_string(path).map_err(|e| e.to_string())?,
            )
        };
        match (check(Frontend::Retroflux), check(Frontend::RetroArch)) {
            (Ok(a), Ok(b)) => println!(
                "PASS {:<14} metadata {}/{}  registrations {}/{}  probes {}/{}  saves {}/{}  exit {}/{}",
                scenario.name(),
                a.metadata,
                b.metadata,
                a.registrations,
                b.registrations,
                a.probes,
                b.probes,
                u8::from(a.serialized),
                u8::from(b.serialized),
                Frontend::Retroflux.exit_code(scenario),
                Frontend::RetroArch.exit_code(scenario)
            ),
            (a, b) => {
                failed = true;
                for error in [a.err(), b.err()].into_iter().flatten() {
                    eprintln!("FAIL {error}");
                }
            }
        }
    }
    if failed {
        Err(Error::other("scenario assertions failed"))
    } else {
        Ok(())
    }
}

fn cli() -> io::Result<()> {
    let root = Path::new(ROOT)
        .canonicalize()
        .map_err(|e| Error::other(format!("run mise run oracle:capture first ({e})")))?;
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [cmd] if cmd == "capture" => capture(&root),
        [cmd] if cmd == "compare" => compare(&latest(&root)?),
        [cmd, core, content] if cmd == "playback" => {
            playback::run(&root, Path::new(core), Path::new(content))
        }
        _ => Err(Error::other(
            "usage: retroflux-oracle capture|compare|playback CORE FIXTURE",
        )),
    }
}

fn main() -> ExitCode {
    match cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("oracle: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_memory_probe_requests_an_auto_save() {
        let home = Path::new("/local test/fixture");
        for scenario in SCENARIOS {
            let text = config(home, scenario).unwrap();
            assert!(text.contains("system_directory = \"/local test/fixture/system\""));
            assert!(!text.contains('@'));
            assert_eq!(
                text.contains("savestate_auto_save = \"true\""),
                scenario == Scenario::Memory
            );
        }
        assert!(config(Path::new("/bad\npath"), Scenario::Path).is_err());
    }

    #[test]
    fn latest_requires_a_numeric_capture_id_before_reading_any_manifest() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            latest(root.path())
                .unwrap_err()
                .to_string()
                .contains("oracle:capture")
        );
        for id in ["", "../123", "123/456", "42\n", "-1"] {
            fs::write(root.path().join("latest"), id).unwrap();
            assert_eq!(
                latest(root.path()).unwrap_err().to_string(),
                "invalid capture ID"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn isolated_child_uses_private_directories_and_records_both_streams() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("test home");
        let mut child = isolated(Path::new("/bin/sh"), &home).unwrap();
        child.args([
            "-c",
            r#"
            test . -ef "$HOME" && test "$HOME" = "$CFFIXED_USER_HOME" &&
            test config -ef "$XDG_CONFIG_HOME" && test tmp -ef "$TMPDIR" &&
            test -d save && test -d states && test -d system || exit 1
            printf output; printf diagnostic >&2; exit 7
        "#,
        ]);
        assert_eq!(execute(&mut child, TIMEOUT).unwrap(), 7);
        assert_eq!(fs::read(home.join("stdout")).unwrap(), b"output");
        assert_eq!(fs::read(home.join("stderr")).unwrap(), b"diagnostic");
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_reaps_a_blocked_frontend() {
        // Keep the input pipe open but send nothing. No app installation needed.
        let mut child = Command::new("/bin/sh");
        child.args(["-c", "read unused"]).stdin(Stdio::piped());
        let error = execute(&mut child, Duration::from_millis(25)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}

#[cfg(all(test, unix))]
#[path = "tests/offline.rs"]
mod offline_tests;

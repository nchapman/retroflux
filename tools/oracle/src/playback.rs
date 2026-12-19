//! Opt-in desktop smoke test, separate from the three-frame v1 trace contract.
use super::{EXE, REFERENCE, TIMEOUT, execute, isolated, retroarch_config, sha256, start_capture};
use retroflux_oracle::Frontend;
use std::fs;
use std::io::{self, Error};
use std::path::Path;

const STEPS: &str = "120";

// Null video can stall the macOS draw loop. Use a real window and muted device
// instead. Disable focus pauses and keep the oracle's neutral input settings.
fn settings(home: &Path, load: bool) -> io::Result<String> {
    let mut text = retroarch_config(home, !load)?
        .replace("video_driver = \"null\"", "video_driver = \"metal\"")
        .replace("audio_driver = \"null\"", "audio_driver = \"coreaudio\"")
        .replace("audio_enable = \"false\"", "audio_enable = \"true\"")
        .replace("menu_driver = \"null\"", "menu_driver = \"ozone\"");
    if load {
        text = text.replace(
            "savestate_auto_load = \"false\"",
            "savestate_auto_load = \"true\"",
        );
    }
    text.push_str("\naudio_mute_enable = \"true\"\npause_nonactive = \"false\"\nmenu_pause_libretro = \"false\"\n");
    Ok(text)
}

fn check_log(host: Frontend, load: bool, log: &str) -> io::Result<()> {
    let valid = match host {
        Frontend::Retroflux => {
            let marker = if load {
                "Loaded state 0:"
            } else {
                "Saved state 0:"
            };
            log.lines().any(|l| l.starts_with(marker))
                && log.lines().any(|l| l == format!("Frames: {STEPS}"))
                && log.contains("Audio queue:")
        }
        Frontend::RetroArch => {
            let marker = if load {
                "[State] Auto-loading save state from"
            } else {
                "[State] Auto save state to"
            };
            // The pinned frontend can exit 0 after early shutdown, or queue an
            // auto-load before state I/O completes. Inspect the whole log.
            !log.contains("[Environ] SHUTDOWN")
                && !log.contains("[ERROR]")
                && !log
                    .lines()
                    .any(|l| l.contains("[State]") && l.contains("failed"))
                && log
                    .lines()
                    .any(|l| l.contains(marker) && l.ends_with("succeeded."))
                && (!load || log.contains("[State] Loading state"))
                && log.contains("[Audio] Started synchronous audio driver.")
                && log.contains("[Display] Found display driver: \"metal\"")
                && log.lines().any(|l| {
                    l.contains("[Runtime] Content ran for")
                        && !l.contains("00 hours, 00 minutes, 00 seconds")
                })
        }
    };
    valid
        .then_some(())
        .ok_or_else(|| Error::other("unexpected playback or state log"))
}

struct Pair<'a> {
    root: &'a Path,
    dir: &'a Path,
    core: &'a Path,
    content: &'a Path,
}

impl Pair<'_> {
    fn play(&self, host: Frontend, load: bool) -> io::Result<()> {
        let home = self.dir.join("playback").join(host.name());
        let phase = if load { "load" } else { "save" };
        let mut cmd = match host {
            Frontend::Retroflux => {
                let mut cmd = isolated(&self.dir.join("retroflux"), &home)?;
                cmd.args(["run", "--core"]).arg(self.core).args([
                    "--frames",
                    STEPS,
                    "--system-dir",
                    "system",
                    "--save-dir",
                    "save",
                    "--volume",
                    "0",
                    "--no-gamepads",
                    "--compatibility-report",
                    if load { "--load-state" } else { "--save-state" },
                    "0",
                ]);
                cmd
            }
            Frontend::RetroArch => {
                let mut cmd = isolated(&self.root.join(EXE), &home)?;
                let cfg = home.join(format!("{phase}.cfg"));
                fs::write(&cfg, settings(&home, load)?)?;
                cmd.args(["--verbose", "--config"])
                    .arg(cfg)
                    .arg("-L")
                    .arg(self.core)
                    .args(["--max-frames", STEPS]);
                cmd
            }
        };
        let status = execute(cmd.arg(self.content), TIMEOUT);
        for stream in ["stdout", "stderr"] {
            fs::rename(home.join(stream), home.join(format!("{phase}.{stream}")))?;
        }
        if status? != 0 {
            return Err(Error::other("nonzero frontend exit"));
        }
        let mut log = fs::read_to_string(home.join(format!("{phase}.stderr")))?;
        log.push_str(&fs::read_to_string(home.join(format!("{phase}.stdout")))?);
        check_log(host, load, &log)?;
        if host == Frontend::RetroArch
            && !fs::read_dir(home.join("states"))?.any(|entry| {
                entry.is_ok_and(|e| {
                    e.path().extension().is_some_and(|x| x == "auto")
                        && e.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
                })
            })
        {
            return Err(Error::other("missing RetroArch auto state"));
        }
        Ok(())
    }
}

pub(super) fn run(root: &Path, core: &Path, content: &Path) -> io::Result<()> {
    let core = core.canonicalize()?;
    let content = content.canonicalize()?;
    if !core.is_file() || !content.is_file() {
        return Err(Error::other(
            "expected a trusted core and an original test cartridge",
        ));
    }
    let (_, dir) = start_capture(root)?;
    // Keep adjacent patches, playlists and saves out of both runs.
    let extension = content
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| Error::other("expected a cartridge file extension"))?;
    let fixture = dir.join(format!("fixture.{extension}"));
    fs::copy(&content, &fixture)?;
    let rf = dir.join("retroflux");
    fs::copy(root.join("build/release/retroflux"), &rf)?;
    let hashes = || -> io::Result<String> {
        Ok(format!(
            "core {}\nfixture {}\nretroflux {}\nretroarch {}\n",
            sha256(&core)?,
            sha256(&fixture)?,
            sha256(&rf)?,
            REFERENCE
        ))
    };
    let before = hashes()?;
    fs::write(dir.join("hashes"), &before)?;
    let pair = Pair {
        root,
        dir: &dir,
        core: &core,
        content: &fixture,
    };
    let mut failed = false;
    for host in [Frontend::Retroflux, Frontend::RetroArch] {
        for load in [false, true] {
            let phase = if load { "load" } else { "save" };
            match pair.play(host, load) {
                Ok(()) => println!("PASS {} {phase}", host.name()),
                Err(e) => {
                    eprintln!("FAIL {} {phase}: {e}", host.name());
                    failed = true;
                    break;
                }
            }
        }
    }
    if hashes()? != before || sha256(&root.join(EXE))? != REFERENCE {
        return Err(Error::other("inputs changed during playback"));
    }
    if failed {
        return Err(Error::other(
            "inspect both hosts' logs before attributing the failure",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

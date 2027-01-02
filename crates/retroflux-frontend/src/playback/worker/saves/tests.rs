use super::*;
use crate::playback::worker::{Discard, LiveInput, Player};
use retroflux_core::{Session, Step};
use std::fs;
use std::path::Path;

struct Battery {
    ram: Result<u8, &'static str>,
    rtc: u8,
    reads: [u32; 2],
}

impl Session for Battery {
    type Error = &'static str;
    fn step(&mut self, _: &mut Host<'_>) -> Result<Step, Self::Error> {
        unreachable!()
    }
}

impl SaveRam for Battery {
    fn save_ram_size(&mut self, _: &mut Host<'_>) -> Result<usize, Self::Error> {
        Ok(1)
    }
    fn read_save_ram(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.reads[0] += 1;
        bytes[0] = self.ram?;
        Ok(())
    }
    fn restore_save_ram(&mut self, _: &mut Host<'_>, _: &[u8]) -> Result<(), Self::Error> {
        unreachable!()
    }
}

impl Rtc for Battery {
    fn rtc_size(&mut self, _: &mut Host<'_>) -> Result<usize, Self::Error> {
        Ok(1)
    }
    fn read_rtc(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.reads[1] += 1;
        bytes[0] = self.rtc;
        Ok(())
    }
    fn restore_rtc(&mut self, _: &mut Host<'_>, _: &[u8]) -> Result<(), Self::Error> {
        unreachable!()
    }
}

const TIMEOUT: Duration = Duration::from_secs(5);

fn poll_completion(
    saves: &mut Saves,
    now: Instant,
    core: &mut Battery,
    host: &mut Host<'_>,
) -> bool {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let announce = saves.after_step(|| now, core, host).unwrap();
        if saves.battery.is_some() {
            return announce;
        }
        assert!(Instant::now() < deadline, "writer did not complete");
        thread::yield_now();
    }
}

fn files(root: &Path) -> GameFiles {
    retroflux_runtime::SaveFolders::within(root)
        .game(Some("gb"), Path::new("Game"), "core")
        .unwrap()
}

fn with_battery(test: impl FnOnce(Saves, &mut Battery, &mut Host<'_>, &Path, &Path)) {
    let dir = tempfile::tempdir().unwrap();
    let files = files(dir.path());
    let (ram, rtc) = (files.ram(1).unwrap(), files.rtc(1).unwrap());
    let paths = (ram.path().to_owned(), rtc.path().to_owned());
    let saves = Saves {
        battery: Some(BatteryFiles {
            ram: Some(ram.into()),
            rtc: Some(rtc),
        }),
        writer: None,
        warning: String::new(),
        next_checkpoint: None,
        reported: String::new(),
        resume: None,
    };
    let mut core = Battery {
        ram: Ok(1),
        rtc: 2,
        reads: [0; 2],
    };
    let (mut player, _) = Player::new(Instant::now());
    let mut input = LiveInput::<()>::new(Default::default());
    test(
        saves,
        &mut core,
        &mut player.host(&mut Discard, &mut input),
        &paths.0,
        &paths.1,
    );
}

#[test]
fn uninterrupted_play_preserves_changed_regions_without_exit_or_catch_up() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        saves.schedule(start);
        assert!(!saves.after_step(|| at(9), core, host).unwrap());
        assert_eq!(core.reads, [0, 0]);
        assert!(!saves.after_step(|| at(10), core, host).unwrap());
        assert!(!poll_completion(&mut saves, at(10), core, host));
        assert_eq!(fs::read(ram).unwrap(), [1]);
        assert_eq!(fs::read(rtc).unwrap(), [2]);

        core.rtc = 3;
        assert!(!saves.after_step(|| at(65), core, host).unwrap());
        assert!(!poll_completion(&mut saves, at(65), core, host));
        for second in [65, 74] {
            assert!(!saves.after_step(|| at(second), core, host).unwrap());
        }
        assert_eq!(core.reads, [2, 2]);
        assert!(!ram.with_extension("srm.prev").exists());
        assert_eq!(fs::read(rtc.with_extension("rtc.prev")).unwrap()[0], 2);
        core.ram = Ok(4);
        saves.after_step(|| at(75), core, host).unwrap();
        core.ram = Ok(5);
        drop(saves); // Interruption: no pause, final capture or clean shutdown.
        assert_eq!(fs::read(ram).unwrap(), [4]);
        assert_eq!(fs::read(rtc).unwrap(), [3]);
        assert_eq!(fs::read(ram.with_extension("srm.prev")).unwrap()[0], 1);
    });
}

#[test]
fn conflict_does_not_block_clock_pause_retries_and_resume_rearms() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let now = Instant::now();
        saves.schedule(now);
        fs::write(ram, [99]).unwrap();
        let due = now + CHECKPOINT_INTERVAL;
        assert!(!saves.after_step(|| due, core, host).unwrap());
        assert!(poll_completion(&mut saves, due, core, host));
        assert!(std::mem::take(&mut saves.warning).contains("RAM save failed"));
        assert_eq!(fs::read(ram).unwrap(), [99]);
        assert_eq!(fs::read(rtc).unwrap(), [2]);
        fs::remove_file(ram).unwrap();
        core.ram = Ok(7);
        saves.checkpoint(core, host).unwrap();
        assert_eq!(fs::read(ram).unwrap(), [7]);
        let resume = now + CHECKPOINT_INTERVAL * 5;
        saves.schedule(resume);
        saves.after_step(|| resume, core, host).unwrap();
        assert_eq!(core.reads, [2, 2]);
        core.ram = Err("size changed");
        let error = saves
            .after_step(|| resume + CHECKPOINT_INTERVAL, core, host)
            .unwrap_err();
        assert!(error.contains("size changed"));
        assert_eq!(core.reads, [3, 2]);
        assert_eq!(fs::read(ram).unwrap(), [7]);
    });
}

#[test]
fn a_lasting_failure_is_announced_once_until_it_changes_or_the_player_pauses() {
    with_battery(|mut saves, core, host, ram, _| {
        let start = Instant::now();
        let mut now = start;
        saves.schedule(start);
        let mut checkpoint = |saves: &mut Saves, host: &mut Host<'_>| {
            now += CHECKPOINT_INTERVAL;
            core.ram = core.ram.map(|byte| byte + 1); // Only changes are written.
            assert!(!saves.after_step(|| now, core, host).unwrap());
            let announced = poll_completion(saves, now, core, host);
            assert_eq!(!std::mem::take(&mut saves.warning).is_empty(), announced);
            announced
        };
        fs::write(ram, [99]).unwrap();
        assert!(checkpoint(&mut saves, host));
        assert!(!checkpoint(&mut saves, host));
        fs::remove_file(ram).unwrap();
        assert!(!checkpoint(&mut saves, host));
        fs::write(ram, [99]).unwrap();
        // It was saved in between, so this is a new problem.
        assert!(checkpoint(&mut saves, host));
    });
}

#[test]
fn blocked_writer_never_stalls_steps_or_queues_another_image() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        saves.writer = Some(
            Writer::spawn(move |files| {
                entered.send(()).unwrap();
                blocked.recv_timeout(TIMEOUT).unwrap();
                files.publish()
            })
            .unwrap(),
        );
        let start = Instant::now();
        saves.schedule(start);
        assert!(
            !saves
                .after_step(|| start + CHECKPOINT_INTERVAL, core, host)
                .unwrap()
        );
        started.recv_timeout(TIMEOUT).unwrap();
        core.ram = Ok(7);
        core.rtc = 8;
        for interval in 2..=20 {
            assert!(
                !saves
                    .after_step(|| start + CHECKPOINT_INTERVAL * interval, core, host)
                    .unwrap()
            );
        }
        assert_eq!(core.reads, [1, 1]);
        assert!(!ram.exists() && !rtc.exists());
        assert!(files(ram.ancestors().nth(3).unwrap()).ram(1).is_err());
        assert!(files(rtc.ancestors().nth(4).unwrap()).rtc(1).is_err());
        release.send(()).unwrap();
        saves.checkpoint(core, host).unwrap();
        assert_eq!(core.reads, [2, 2]);
        assert_eq!(fs::read(ram.with_extension("srm.prev")).unwrap()[0], 1);
        assert_eq!(fs::read(rtc.with_extension("rtc.prev")).unwrap()[0], 2);
        assert_eq!(fs::read(ram).unwrap(), [7]);
        assert_eq!(fs::read(rtc).unwrap(), [8]);
    });
}

#[test]
fn exit_drains_the_old_checkpoint_before_capturing_the_final_image() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let now = Instant::now();
        saves.schedule(now);
        saves
            .after_step(|| now + CHECKPOINT_INTERVAL, core, host)
            .unwrap();
        core.ram = Ok(9);
        core.rtc = 10;
        let pending = saves.capture(core, host);
        assert_eq!(fs::read(ram).unwrap(), [1]);
        assert_eq!(fs::read(rtc).unwrap(), [2]);
        pending.commit().unwrap();
        assert_eq!(fs::read(ram).unwrap(), [9]);
        assert_eq!(fs::read(rtc).unwrap(), [10]);
    });
}

#[test]
fn failed_spawn_keeps_locks_and_retries_without_synchronous_fallback() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let now = Instant::now();
        saves.schedule(now);
        let due = now + CHECKPOINT_INTERVAL;
        assert!(
            saves
                .after_step_with(
                    || due,
                    core,
                    host,
                    || Err(io::Error::other("out of threads"))
                )
                .unwrap()
        );
        assert!(std::mem::take(&mut saves.warning).contains("will retry"));
        assert!(files(ram.ancestors().nth(3).unwrap()).ram(1).is_err());
        assert!(files(rtc.ancestors().nth(4).unwrap()).rtc(1).is_err());
        saves.after_step(|| due, core, host).unwrap();
        assert_eq!(core.reads, [0, 0]);
        assert!(!ram.exists() && !rtc.exists());
        saves
            .after_step(|| due + CHECKPOINT_INTERVAL, core, host)
            .unwrap();
        drop(saves);
        assert_eq!(fs::read(ram).unwrap(), [1]);
        assert_eq!(fs::read(rtc).unwrap(), [2]);
    });
}

#[test]
fn writer_failure_prevents_final_capture_and_commit() {
    with_battery(|mut saves, core, host, ram, rtc| {
        let start = Instant::now();
        saves.schedule(start);
        saves
            .after_step_with(
                || start + CHECKPOINT_INTERVAL,
                core,
                host,
                || Writer::spawn(|_| panic!("writer failed")),
            )
            .unwrap();
        let pending = saves.capture(core, host);
        assert_eq!(pending.commit().unwrap_err(), WRITER_FAILED);
        assert_eq!(core.reads, [1, 1]);
        assert!(!ram.exists() && !rtc.exists());
    });
}

#[test]
fn playlists_and_disc_sheets_are_not_identified_by_their_text() {
    for name in ["Game.m3u", "Game.CUE", "Game.gdi"] {
        assert!(is_sheet(Path::new(name)), "{name}");
    }
    for name in ["Game.chd", "Game.gb", "cue"] {
        assert!(!is_sheet(Path::new(name)), "{name}");
    }
}

#[test]
fn checkpoint_distinguishes_publication_failure_from_a_fatal_core_read() {
    with_battery(|mut saves, core, host, ram, rtc| {
        fs::write(ram, [99]).unwrap();
        let warning = saves.checkpoint(core, host).unwrap();
        assert!(warning.contains("RAM save failed"));
        assert_eq!(std::mem::take(&mut saves.warning), warning);
        assert_eq!(fs::read(ram).unwrap(), [99]);
        assert_eq!(fs::read(rtc).unwrap(), [2]);
        fs::remove_file(ram).unwrap();
        core.ram = Ok(7);
        assert!(saves.checkpoint(core, host).unwrap().is_empty());
        assert_eq!(fs::read(ram).unwrap(), [7]);
        assert!(!rtc.with_extension("rtc.prev").exists());
        core.ram = Err("read failed");
        assert!(
            saves
                .checkpoint(core, host)
                .unwrap_err()
                .contains("read failed")
        );
    });
}

#[test]
fn checkpoint_reports_a_drained_writer_failure_even_if_the_latest_image_succeeds() {
    with_battery(|mut saves, core, host, ram, rtc| {
        saves.writer = Some(Writer::spawn(|_| "RTC save failed".into()).unwrap());
        let now = Instant::now();
        saves.schedule(now);
        saves
            .after_step(|| now + CHECKPOINT_INTERVAL, core, host)
            .unwrap();
        core.rtc = 4;
        let warning = saves.checkpoint(core, host).unwrap();
        assert!(warning.contains("RTC save failed"));
        assert_eq!(fs::read(ram).unwrap(), [1]);
        assert_eq!(fs::read(rtc).unwrap(), [4]);
    });
}

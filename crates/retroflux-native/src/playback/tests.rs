use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use retroflux_input::Button;
use retroflux_sdk::{Content, NativeSession};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);

#[test]
fn discovery_and_dispatch_agree_for_this_build() {
    for ext in crate::EXTENSIONS {
        let path = format!("game.{}", ext.to_ascii_uppercase());
        assert!(Cartridge::new(path.into(), Path::new("saves")).is_ok());
    }
    let members = Cartridge::member_extensions();
    for (ext, enabled) in [
        ("pulse", true),
        ("gb", cfg!(feature = "gb")),
        ("gbc", cfg!(feature = "gb")),
        ("gba", cfg!(feature = "gba")),
        ("nes", cfg!(feature = "nes")),
        ("sfc", cfg!(feature = "snes")),
        ("gg", cfg!(feature = "sega")),
        ("chd", cfg!(feature = "playstation")),
        ("cue", cfg!(feature = "playstation")),
        (
            "bin",
            cfg!(feature = "sega") != cfg!(feature = "playstation"),
        ),
        ("so", false),
    ] {
        let archived = match ext {
            "bin" => cfg!(feature = "sega"),
            "chd" | "cue" => false,
            _ => enabled,
        };
        assert_eq!(members.iter().any(|s| s == ext), archived, "{ext}");
        let member = format!("nested/game.{}", ext.to_ascii_uppercase());
        let cart = Cartridge::from_member("outer.zip".into(), Path::new("saves"), &member, vec![3]);
        assert_eq!(cart.is_ok(), archived, "{ext}");
        if let Ok(mut cart) = cart {
            assert_eq!(cart.paths().0, Path::new("outer.zip"));
            assert_eq!(cart.read().unwrap(), [3]);
        }
        assert_eq!(crate::EXTENSIONS.contains(&ext), enabled, "{ext}");
        let path = format!("game.{ext}");
        assert_eq!(
            Cartridge::new(path.into(), Path::new("saves")).is_ok(),
            enabled,
            "{ext}"
        );
    }
}

#[test]
fn controller_samples_keep_ports_separate_and_clear_together_on_suspend() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    let mut pads = [Pad::default(); PLAYERS];
    pads[1].buttons[Button::A as usize] = true;
    playback.send(Command::Resume);
    playback.send(Command::Pads(pads));
    assert_eq!(playback.controls.state.lock().unwrap().pads, pads);
    playback.send(Command::Suspend);
    playback.send(Command::Pads(pads));
    assert_eq!(
        playback.controls.state.lock().unwrap().pads,
        [Pad::default(); PLAYERS]
    );
}

#[cfg(feature = "nintendo")]
#[test]
#[ignore = "requires the four original package conformance probes"]
fn switch_native_systems_and_reopen_slots() {
    let saves = switch_cartridges("RETROFLUX_NATIVE_PROBES", &["gb", "gba", "nes", "sfc"]);
    let count = |ext: &str| {
        saves
            .path()
            .read_dir()
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|e| e == ext))
            .count()
    };
    assert_eq!(count("srm"), 4);
    assert_eq!(count("rtc"), 1);
    assert_eq!(count("state0"), 4);
}

#[cfg(feature = "sega")]
#[test]
#[ignore = "requires local conformance.md, conformance.sms and conformance.gg cartridges"]
fn switch_sega_systems_and_reopen_slots() {
    switch_cartridges("RETROFLUX_SEGA_PROBES", &["md", "sms", "gg"]);
}

#[cfg(any(feature = "nintendo", feature = "sega"))]
fn switch_cartridges(variable: &str, formats: &[&str]) -> tempfile::TempDir {
    let probes = std::path::PathBuf::from(std::env::var_os(variable).unwrap());
    let saves = tempfile::tempdir().unwrap();
    for reload in [false, true] {
        for ext in formats {
            let path = probes.join(format!("conformance.{ext}"));
            let (playback, wakes) = worker(Cartridge::new(path, saves.path()).unwrap());
            playback.send(Command::Resume);
            assert!(next(&playback, &wakes).settings.is_some());
            playback.send(Command::Pause);
            assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
            if !reload {
                playback.command(Action::Save);
                assert_eq!(next(&playback, &wakes).message, "Saved state 0", "{ext}");
            }
            playback.command(Action::Reset);
            assert_eq!(next(&playback, &wakes).message, "Reset");
            playback.command(Action::Load);
            assert!(next(&playback, &wakes).loaded, "{ext}");
            playback.join().unwrap();
        }
    }
    saves
}

#[cfg(feature = "playstation")]
#[test]
#[ignore = "requires a trusted local disc and pinned firmware"]
fn disc_card_layouts_have_independent_saves_and_slots() {
    use native_retroflux_psx::Core;
    let dir = tempfile::tempdir().unwrap();
    let path = std::path::PathBuf::from(std::env::var_os("RETROFLUX_TEST_DISC").unwrap());
    let launch = || worker(Cartridge::new(path.clone(), dir.path()).unwrap());
    assert!(launch().0.join().unwrap_err().contains("system folder"));
    let system = dir.path().join("system");
    std::fs::create_dir(&system).unwrap();
    std::fs::copy(
        std::env::var_os("RETROFLUX_TEST_BIOS").unwrap(),
        system.join(Core::FIRMWARE[0].name),
    )
    .unwrap();
    for (i, value) in ["enabled", "disabled", "disabled"].into_iter().enumerate() {
        let (playback, wakes) = launch();
        let send = |action| {
            playback.command(action);
            next(&playback, &wakes)
        };
        playback.send(Command::Resume);
        assert!(next(&playback, &wakes).settings.is_some());
        playback.send(Command::Pause);
        assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
        let slot = send(Action::Load);
        assert_eq!(slot.loaded, i == 2, "{}", slot.message);
        assert_eq!(send(Action::Save).message, "Saved state 0");
        assert_eq!(send(Action::Reset).message, "Reset");
        assert!(send(Action::Load).loaded);
        assert_eq!(
            send(Action::Edit(Edit::Set(
                Field::Core("retroflux_psx_card2".into()),
                value.into()
            )))
            .message,
            "Save and reload to apply"
        );
        assert_eq!(
            send(Action::Edit(Edit::Save { game: true })).message,
            "Saved for game"
        );
        playback.join().unwrap();
    }
    let mut sizes: Vec<_> = dir
        .path()
        .read_dir()
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "srm"))
        .map(|entry| entry.metadata().unwrap().len())
        .collect();
    sizes.sort();
    assert_eq!(sizes, [131072, 262144]);
}

fn cartridge() -> tempfile::NamedTempFile {
    let file = tempfile::Builder::new()
        .suffix(".pulse")
        .tempfile()
        .unwrap();
    std::fs::write(file.path(), [3]).unwrap();
    file
}

// Synthetic MBC3 cartridge with 8 KiB battery RAM and an RTC. Loop at entry.
#[cfg(feature = "gb")]
fn gb_image() -> Vec<u8> {
    let mut rom = vec![0; 32 * 1024];
    rom[0x100..0x102].copy_from_slice(&[0x18, 0xfe]);
    rom[0x147] = 0x10;
    rom[0x149] = 2;
    rom[0x14d] = rom[0x134..0x14d]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
    rom
}

#[test]
fn video_only_resume_primes_the_converter_without_overriding_audio_rates() {
    let mut mode = Pulse::load(Content::None).unwrap().av_info();
    mode.sample_rate_hz = 0.0;
    assert_eq!(initial_audio_rate(mode), 48_000.0);
    mode.sample_rate_hz = 32_768.0;
    assert_eq!(initial_audio_rate(mode), 32_768.0);
}

#[test]
fn resume_announces_on_a_repeat_and_coalesces_with_a_new_frame() {
    use retroflux_sdk::{CoreError, CoreInfo, FrameContext, Pixels, Step};

    struct Still {
        shown: bool,
    }

    impl Emulator for Still {
        const INFO: CoreInfo = Pulse::INFO;

        fn load(_: Content<'_>) -> Result<Self, CoreError> {
            Ok(Self { shown: false })
        }

        fn av_info(&self) -> AvInfo {
            Pulse::load(Content::None).unwrap().av_info()
        }

        fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
            if self.shown {
                assert!(frame.repeat_frame());
                return Ok(Step::Shutdown);
            }
            self.shown = true;
            frame.present(Pixels::Rgb565(&[[0; 16]; 8]));
            Ok(Step::Continue)
        }

        fn reset(&mut self) {}
    }

    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    let controls = Controls::default();
    let queue = |cmd| {
        controls
            .state
            .lock()
            .unwrap()
            .queue
            .push_back(Event::Control(cmd))
    };
    queue(Command::Resume);
    let wakes = std::cell::Cell::new(0);
    let wake = || {
        if wakes.get() == 0 {
            queue(Command::Pause);
            queue(Command::Resume);
        }
        wakes.set(wakes.get() + 1);
    };
    let (mut player, _frames) = Player::new(Instant::now());
    player.command(Transport::Pause, Instant::now());
    play::<Still>(
        Cartridge::new(file.path().into(), dir.path()).unwrap(),
        player,
        Worker {
            controls: &controls,
            wake: &wake,
        },
        |_, _| None,
        cartridge::cartridge,
    )
    .unwrap();
    let updates = controls.state.into_inner().unwrap().updates;
    let indicators: Vec<_> = updates.iter().map(|s| s.indicator).collect();
    assert_eq!(indicators, [None, Some("Paused"), None]);
    assert_eq!(wakes.get(), 3, "frame + status, pause, status only");
}

#[test]
#[cfg(feature = "gb")]
fn game_boy_publishes_native_frames_and_checkpoints_on_pause() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.GB");
    std::fs::write(&path, gb_image()).unwrap();
    let cart = Cartridge::new(path, dir.path()).unwrap();
    assert_eq!(cart.name(), "Retroflux GB");
    let (wake, wakes) = mpsc::channel();
    let (open, opens) = mpsc::channel();
    let (playback, mut frames) = Playback::spawn(
        cart,
        move || {
            let _ = wake.send(());
        },
        move |mode, volume| {
            open.send((mode.sample_rate_hz, volume)).unwrap();
            None
        },
    )
    .unwrap();
    playback.send(Command::Resume);
    assert_eq!(opens.recv_timeout(TIMEOUT).unwrap(), (32768.0, 100));
    wakes.recv_timeout(TIMEOUT).unwrap();
    let (_, size) = frames.latest().unwrap();
    assert_eq!((size.width, size.height), (160, 144));
    playback.send(Command::Pause);
    playback.send(Command::Resume);
    assert_eq!(opens.recv_timeout(TIMEOUT).unwrap(), (32768.0, 100));
    let files: Vec<_> = dir
        .path()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let ram = files
        .iter()
        .find(|p| p.extension().unwrap() == "srm")
        .unwrap();
    assert_eq!(ram.metadata().unwrap().len(), 8192);
    assert!(files.iter().any(|p| p.extension().unwrap() == "rtc"));
    playback.join().unwrap();
}

#[test]
#[cfg(feature = "gb")]
fn battery_follows_content_between_launches_and_rejects_truncated_saves() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = gb_image();
    let (mut player, _) = Player::new(Instant::now());
    let mut input = LiveInput::<()>::new(Default::default());
    let mut discard = Discard;
    let mut host = player.host(&mut discard, &mut input);
    let load = || NativeSession::<GameBoy>::load(Content::Bytes(&bytes)).unwrap();
    let mut first = load();
    let cart = Cartridge::new("before.gb".into(), dir.path()).unwrap();
    let mut saves = Saves::restore(&cart, &bytes, &mut first, &mut host).unwrap();
    first.battery()[23].set(99);
    saves.checkpoint(&mut first, &mut host).unwrap();
    drop(saves);
    let mut renamed = Cartridge::from_member(
        "after.zip".into(),
        dir.path(),
        "nested/other.gbc",
        bytes.clone(),
    )
    .unwrap();
    let (mut second, member) = cartridge::cartridge::<GameBoy>(&mut renamed, &[]).unwrap();
    let files = Saves::restore(&renamed, &member, &mut second, &mut host).unwrap();
    assert_eq!(second.battery()[23].get(), 99);
    drop(files);
    let save = dir
        .path()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| p.extension().unwrap() == "srm")
        .unwrap();
    std::fs::write(&save, [42]).unwrap();
    assert!(Saves::restore(&renamed, &bytes, &mut second, &mut host).is_err());
    assert_eq!(std::fs::read(save).unwrap(), [42]);
}

#[test]
#[cfg(feature = "gb")]
fn transient_save_conflict_on_pause_keeps_session_and_retries_on_exit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cart.gb");
    let bytes = gb_image();
    std::fs::write(&path, &bytes).unwrap();
    let cart = Cartridge::new(path, dir.path()).unwrap();
    let file =
        retroflux_runtime::SaveFile::open(dir.path(), cart.name(), &bytes[..], 8192).unwrap();
    let save = file.path().to_owned();
    drop(file);
    let (open, opens) = mpsc::channel();
    let (playback, _frames) = Playback::spawn(
        cart,
        || {},
        move |_, _| {
            open.send(()).unwrap();
            None
        },
    )
    .unwrap();
    playback.send(Command::Resume);
    opens.recv_timeout(TIMEOUT).unwrap();
    std::fs::write(&save, [42]).unwrap();
    playback.send(Command::Pause);
    playback.send(Command::Resume);
    opens.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(std::fs::read(&save).unwrap(), [42]);
    std::fs::remove_file(&save).unwrap();
    playback.join().unwrap();
    assert_eq!(save.metadata().unwrap().len(), 8192);
}

#[test]
#[cfg(feature = "gb")]
fn reject_unrecognized_empty_and_oversized_cartridges() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Cartridge::new("wrong.unknown".into(), dir.path()).is_err());
    let path = dir.path().join("game.gb");
    let file = std::fs::File::create(&path).unwrap();
    let mut cart = Cartridge::new(path, dir.path()).unwrap();
    assert!(cart.read().is_err());
    file.set_len(8 * 1024 * 1024 + 1).unwrap();
    assert!(cart.read().is_err());
}

#[test]
fn invalid_cartridge_wakes_host_without_opening_audio_or_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    std::fs::write(file.path(), [16]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::new(file.path().into(), dir.path()).unwrap(),
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(playback.finished());
    assert!(frames.latest().is_none());
    assert!(playback.join().unwrap_err().contains("starting column"));
}

#[test]
fn muted_playback_samples_latest_pad_and_resets_it_across_focus_loss() {
    let (wake, wakes) = mpsc::channel();
    let (opened, opens) = mpsc::channel();
    let (release, ready) = mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::new(file.path().into(), dir.path()).unwrap(),
        move || {
            let _ = wake.send(());
        },
        move |_, volume| {
            assert_eq!(volume, 10, "keep the Pulse square wave quiet");
            // Hold device setup while the event thread changes input.
            opened.send(()).unwrap();
            ready.recv_timeout(TIMEOUT).unwrap();
            None
        },
    )
    .unwrap();
    playback.send(Command::Resume);
    opens.recv_timeout(TIMEOUT).unwrap();
    let mut reverse = Pad::default();
    reverse.buttons[Button::B as usize] = true;
    let mut pads = [Pad::default(); PLAYERS];
    playback.send(Command::Pads(pads));
    pads[0] = reverse;
    playback.send(Command::Pads(pads));
    release.send(()).unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    playback.send(Command::Pause);
    playback.send(Command::Resume);
    opens.recv_timeout(TIMEOUT).unwrap();
    let pixels = frames.latest().unwrap().0.take_upload().unwrap().unwrap().2;
    assert!(pixels.as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
    // Discard any other wakes before pause, while the second open is held.
    wakes.try_iter().for_each(drop);
    release.send(()).unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    let pixels = frames.latest().unwrap().0.take_upload().unwrap().unwrap().2;
    assert!(pixels.as_chunks::<4>().0.contains(&[0, 255, 0, 255]));
    playback.join().unwrap();
}

#[test]
fn losing_the_audio_device_keeps_video_running_and_resume_reopens_sound() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Tone.pulse");
    std::fs::write(&path, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (open, devices) = mpsc::channel();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::new(path, dir.path()).unwrap(),
        move || {
            let _ = wake.send(());
        },
        move |mode, _| {
            let (output, render) = Output::simulated(initial_audio_rate(mode), 48_000, 32).unwrap();
            open.send(render).unwrap();
            Some(Sound::new(output, mode))
        },
    )
    .unwrap();
    let resume = || {
        playback.send(Command::Resume);
        let mut render = devices.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(next(&playback, &wakes).indicator, None);
        // Drive only the device clock. Pulse provides opposite stereo channels.
        let end = Instant::now() + TIMEOUT;
        loop {
            let mut samples = [0.0; 128];
            render(&mut samples);
            if samples
                .as_chunks::<2>()
                .0
                .iter()
                .any(|&[left, right]| left != 0.0 && left == -right)
            {
                return render;
            }
            wakes
                .recv_timeout(
                    end.checked_duration_since(Instant::now())
                        .expect("no Pulse audio"),
                )
                .unwrap();
        }
    };
    drop(resume()); // Abandon the callback while the worker is still running.
    frames.latest().unwrap();
    let before = frames.timing().unwrap().sequence;
    let end = Instant::now() + TIMEOUT;
    while frames.timing().unwrap().sequence < before + 2 {
        wakes
            .recv_timeout(
                end.checked_duration_since(Instant::now())
                    .expect("video stalled after device loss"),
            )
            .unwrap();
        frames.latest().unwrap();
    }
    assert!(devices.try_recv().is_err(), "do not reopen on every step");
    playback.send(Command::Pause);
    assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
    let mut device = resume();
    playback.send(Command::Pause);
    assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
    let mut samples = [1.0; 1024];
    device(&mut samples);
    assert!(samples[..480].iter().any(|&x| x != 0.0));
    assert!(samples[480..].iter().all(|&x| x == 0.0));
    device(&mut samples);
    assert_eq!(samples, [0.0; 1024]);
    playback.send(Command::Resume);
    assert_eq!(next(&playback, &wakes).indicator, None);
    assert!(devices.try_recv().is_err(), "menu reopened healthy audio");

    playback.send(Command::Pause);
    assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
    drop(device); // Loss while blocked in the menu: no step can detect it.
    // Keep the reader alive but don't run another callback. Bound the join
    // itself so even a broken drain can't hang the test in Playback::drop.
    let _unresponsive = resume();
    let (done, joined) = mpsc::channel();
    thread::spawn(move || done.send(playback.join()).unwrap());
    joined
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap();
}

#[test]
fn stop_while_paused_notifies_completion_without_a_frame() {
    let (wake, wakes) = mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::new(file.path().into(), dir.path()).unwrap(),
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
    assert!(!playback.finished());
    playback.send(Command::Stop);
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(playback.finished());
    assert!(frames.latest().is_none());
    playback.join().unwrap();
}

#[test]
fn drop_stops_a_sleeping_worker() {
    let (wake, wakes) = mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    let (playback, _) = Playback::spawn(
        Cartridge::new(file.path().into(), dir.path()).unwrap(),
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
    drop(playback);
    // No wake can arrive after the host has gone away.
    assert_eq!(wakes.try_recv(), Ok(()));
    assert_eq!(wakes.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

use retroflux_frontend::preview::{Preview, SLOT_COUNT};
use retroflux_frontend::settings::{Edit, Field};

fn worker(cart: Cartridge) -> (Playback, mpsc::Receiver<()>) {
    let (wake, wakes) = mpsc::channel();
    let (playback, _frames) = Playback::spawn(
        cart,
        move || {
            let _ = wake.send(());
        },
        |_, _| None,
    )
    .unwrap();
    (playback, wakes)
}

fn next(playback: &Playback, wakes: &mpsc::Receiver<()>) -> Status {
    let end = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = playback.try_status() {
            return status;
        }
        assert!(!playback.finished(), "playback stopped before status");
        wakes
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap();
    }
}

#[test]
#[cfg(feature = "gb")]
fn empty_battery_and_clock_warn_once_on_native_startup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.gb");
    std::fs::write(&path, gb_image()).unwrap();
    let launch = || worker(Cartridge::new(path.clone(), dir.path()).unwrap());
    let (playback, wakes) = launch();
    playback.send(Command::Resume);
    assert!(next(&playback, &wakes).message.is_empty());
    playback.join().unwrap();
    for entry in dir.path().read_dir().unwrap() {
        let file = entry.unwrap().path();
        if matches!(
            file.extension().and_then(|s| s.to_str()),
            Some("srm" | "rtc")
        ) {
            std::fs::write(file, []).unwrap();
        }
    }
    let (playback, wakes) = launch();
    playback.send(Command::Resume);
    let warning = next(&playback, &wakes).message;
    assert!(warning.contains("RAM: Empty save"), "{warning}");
    assert!(warning.contains("RTC: Empty save"), "{warning}");
    playback.send(Command::Pause);
    assert!(next(&playback, &wakes).message.is_empty());
    playback.join().unwrap();
}

#[test]
fn paused_reset_and_restore_remove_the_old_menu_background() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.pulse");
    std::fs::write(&path, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::new(path, dir.path()).unwrap(),
        move || {
            let _ = wake.send(());
        },
        |_, _| None,
    )
    .unwrap();
    for action in [Action::Reset, Action::Load] {
        playback.send(Command::Resume);
        next(&playback, &wakes);
        playback.send(Command::Pause);
        assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
        assert!(frames.latest().is_some());
        playback.command(Action::Save);
        assert!(matches!(
            next(&playback, &wakes).slot.preview,
            Preview::Image(..)
        ));
        playback.command(action);
        let status = next(&playback, &wakes);
        assert!(status.loaded || status.message == "Reset");
        assert!(frames.latest().is_none());
    }
    playback.join().unwrap();
}

#[test]
fn paused_commands_restore_real_state_in_order_and_keep_load_notice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.pulse");
    let saves = dir.path().join("saves");
    std::fs::write(&path, [3]).unwrap();
    let (playback, wakes) = worker(Cartridge::new(path, &saves).unwrap());
    playback.command(Action::Slot(false));
    wakes.recv_timeout(TIMEOUT).unwrap();
    let empty = playback.try_status().unwrap();
    assert_eq!(empty.indicator, Some("Paused"));
    assert_eq!(empty.slot.number, SLOT_COUNT - 1);
    assert!(matches!(empty.slot.preview, Preview::Empty));
    playback.command(Action::Load);
    let failed = next(&playback, &wakes);
    assert!(!failed.loaded);
    assert!(failed.message.contains("Load failed"));
    let slots = StateSlots::new(
        &saves,
        Pulse::INFO.name,
        Pulse::INFO.version,
        Some(&[3][..]),
    )
    .unwrap();
    // Valid state container but the payload has the wrong size for Pulse.
    slots.save(SLOT_COUNT - 1, &[12, 13]).unwrap();
    playback.command(Action::Load);
    let rejected = next(&playback, &wakes);
    assert!(!rejected.loaded);
    assert!(rejected.message.contains("Load failed"));
    slots.save(SLOT_COUNT - 1, &[12]).unwrap();
    for action in [
        Action::Load,
        Action::Slot(true),
        Action::Save,
        Action::Reset,
        Action::Slot(true),
        Action::Save,
        Action::Quit,
    ] {
        playback.command(action);
    }
    // Leave the whole batch unread until exit, as with a coalesced looper wake.
    while !playback.finished() {
        wakes.recv_timeout(TIMEOUT).unwrap();
    }
    assert!(playback.try_status().unwrap().loaded);
    let updates: Vec<_> = std::iter::from_fn(|| playback.try_status()).collect();
    assert_eq!(updates.len(), 5);
    assert!(updates.iter().all(|s| !s.loaded));
    assert_eq!(updates[0].slot.number, 0);
    assert_eq!(updates[2].message, "Reset");
    assert_eq!(slots.load(0).unwrap(), [12]);
    assert_eq!(slots.load(1).unwrap(), [3]);
    playback.join().unwrap();
}

#[test]
#[cfg(feature = "gb")]
fn both_native_cores_save_published_thumbnails_and_restore_after_reset() {
    for (filename, bytes) in [("image.gb", gb_image()), ("image.pulse", vec![3])] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(filename);
        std::fs::write(&path, bytes).unwrap();
        let (playback, wakes) = worker(Cartridge::new(path, dir.path()).unwrap());
        playback.send(Command::Resume);
        let settings = next(&playback, &wakes).settings.unwrap();
        if filename.ends_with(".gb") {
            assert_eq!(settings.options.len(), GameBoy::OPTIONS.len());
            assert!(settings.options.iter().any(|o| o.info.is_some()));
            assert!(
                settings
                    .descriptors
                    .iter()
                    .any(|d| d.device == 1 && d.id == Button::A as u32)
            );
        }
        playback.send(Command::Pause);
        playback.command(Action::Save);
        playback.command(Action::Reset);
        playback.command(Action::Preview);
        playback.command(Action::Load);
        assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
        let saved = next(&playback, &wakes);
        assert_eq!(saved.message, "Saved state 0");
        assert!(matches!(saved.slot.preview, Preview::Image(..)));
        assert_eq!(next(&playback, &wakes).message, "Reset");
        assert!(matches!(
            next(&playback, &wakes).slot.preview,
            Preview::Image(..)
        ));
        assert!(next(&playback, &wakes).loaded);
        playback.join().unwrap();
    }
}

#[test]
fn native_options_and_shortcuts_layer_per_game_over_system() {
    let dir = tempfile::tempdir().unwrap();
    let launch = |name: &str, member: &str| {
        let path = dir.path().join(name);
        worker(Cartridge::from_member(path, dir.path(), member, vec![3]).unwrap())
    };
    let (playback, wakes) = launch("first.zip", "original.pulse");
    let edit = |edit| {
        playback.command(Action::Edit(edit));
        next(&playback, &wakes)
    };
    edit(Edit::Set(Field::Fast, "4".into()));
    assert_eq!(edit(Edit::Save { game: false }).message, "Saved for system");
    edit(Edit::Set(Field::Shortcut(0), "L1".into()));
    let stride = Field::Core("pulse_stride".into());
    let invalid = edit(Edit::Set(stride.clone(), "99".into()));
    assert_eq!(invalid.settings.unwrap().options[0].value, "1");
    edit(Edit::Set(stride, "2".into()));
    assert_eq!(edit(Edit::Save { game: true }).message, "Saved for game");
    assert_eq!(edit(Edit::Restore).settings.unwrap().options[0].value, "1");
    playback.join().unwrap();
    // Game overrides follow the outer archive, not its member or bytes.
    for (name, member, stride, binding) in [
        ("first.zip", "renamed.pulse", "2", Some(Button::L)),
        ("other.zip", "original.pulse", "1", None),
    ] {
        let (playback, wakes) = launch(name, member);
        playback.command(Action::Preview);
        let settings = next(&playback, &wakes).settings.unwrap();
        assert_eq!(settings.front.fast, 4);
        assert_eq!(settings.front.shortcuts.buttons[0], binding);
        assert_eq!(settings.options[0].value, stride);
        playback.join().unwrap();
    }
}

#[test]
fn restore_keeps_unavailable_effects_disabled_and_rejects_stale_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.pulse");
    std::fs::write(&path, [3]).unwrap();
    let (playback, wakes) = worker(Cartridge::new(path, dir.path()).unwrap());
    let send = |action| {
        playback.command(action);
        next(&playback, &wakes)
    };
    let disabled = send(Action::EffectUnavailable).settings.unwrap();
    assert_eq!(disabled.front.video.scanlines, None);
    for (field, error) in [
        (Field::Pad(PLAYERS, Button::A), "Invalid port"),
        (Field::Shortcut(usize::MAX), "Invalid shortcut"),
    ] {
        let rejected = send(Action::Edit(Edit::Set(field, "B".into())));
        assert_eq!(rejected.message, error);
        let settings = rejected.settings.unwrap();
        assert_eq!(settings.front.pads, disabled.front.pads);
        assert_eq!(settings.front.shortcuts, disabled.front.shortcuts);
    }
    let restored = send(Action::Edit(Edit::Restore)).settings.unwrap();
    assert_eq!(restored.front.video.scanlines, None);
    playback.join().unwrap();
}

#[test]
fn mute_and_fast_forward_update_indicators_without_losing_pause() {
    let dir = tempfile::tempdir().unwrap();
    let file = cartridge();
    let (playback, wakes) = worker(Cartridge::new(file.path().into(), dir.path()).unwrap());
    playback.command(Action::Mute);
    assert_eq!(
        next(&playback, &wakes).settings.unwrap().front.sound,
        Some(false)
    );
    playback.send(Command::Resume);
    assert_eq!(next(&playback, &wakes).indicator, Some("Muted"));
    for (command, expected) in [
        (Action::ToggleFast, Some("Fast forward")),
        (Action::HoldFast(true), Some("Fast forward")),
        (Action::ToggleFast, Some("Fast forward")),
        (Action::HoldFast(false), Some("Muted")),
        (Action::Mute, None),
    ] {
        playback.command(command);
        assert_eq!(next(&playback, &wakes).indicator, expected);
    }
    playback.send(Command::Pause);
    playback.send(Command::Resume);
    assert_eq!(next(&playback, &wakes).indicator, Some("Paused"));
    assert_eq!(next(&playback, &wakes).indicator, None);
    playback.join().unwrap();
}

#[test]
fn pulse_edit_changes_the_next_step_and_restore_resets_core_and_pad() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test.pulse");
    let settings = Settings::open::<Pulse>(&path, dir.path()).unwrap();
    let mut session =
        NativeSession::<Pulse>::load_with_options(Content::Bytes(&[3]), &settings.choices())
            .unwrap();
    let slots = StateSlots::new(
        dir.path(),
        Pulse::INFO.name,
        Pulse::INFO.version,
        Some(&[3][..]),
    )
    .unwrap();
    let (mut player, _frames) = Player::new(Instant::now());
    let mut input = LiveInput::new(Default::default());
    let mut menu = Actions::new::<Pulse>(settings, slots, &mut input);
    let mut pads = [Pad::default(); PLAYERS];
    pads[0].buttons[Button::A as usize] = true;
    input.set_pads(pads);
    for (edit, expected) in [
        (Edit::Set(Field::Core("pulse_stride".into()), "2".into()), 5),
        (Edit::Set(Field::Pad(0, Button::B), "A".into()), 3),
        (Edit::Restore, 4),
    ] {
        menu.execute(Action::Edit(edit), &mut session, &mut player, &mut input)
            .unwrap();
        session
            .step(&mut player.host(&mut Discard, &mut input))
            .unwrap();
        let mut column = [0];
        session.serialize(&mut column).unwrap();
        assert_eq!(column, [expected]);
    }
}

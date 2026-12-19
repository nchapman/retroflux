use std::sync::mpsc;
use std::time::Duration;

use retroflux_input::Button;

use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);

fn cartridge() -> tempfile::NamedTempFile {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), [3]).unwrap();
    file
}

// Synthetic MBC3 cartridge with 8 KiB battery RAM and an RTC. Loop at entry.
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
    let renamed = Cartridge::new("after.gbc".into(), dir.path()).unwrap();
    let mut second = load();
    let files = Saves::restore(&renamed, &bytes, &mut second, &mut host).unwrap();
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
fn reject_unrecognized_empty_and_oversized_cartridges() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Cartridge::new("wrong.gba".into(), dir.path()).is_err());
    let path = dir.path().join("game.gb");
    let file = std::fs::File::create(&path).unwrap();
    let cart = Cartridge::new(path, dir.path()).unwrap();
    assert!(cart.read().is_err());
    file.set_len(8 * 1024 * 1024 + 1).unwrap();
    assert!(cart.read().is_err());
}

#[test]
fn invalid_cartridge_wakes_host_without_opening_audio_or_publishing() {
    let file = cartridge();
    std::fs::write(file.path(), [16]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (playback, mut frames) = Playback::start(Cartridge::Pulse(file.path().into()), move || {
        wake.send(()).unwrap()
    })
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
    let file = cartridge();
    let (playback, mut frames) = Playback::spawn(
        Cartridge::Pulse(file.path().into()),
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
    playback.send(Command::Pad(Pad::default()));
    playback.send(Command::Pad(reverse));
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
fn stop_while_paused_notifies_completion_without_a_frame() {
    let (wake, wakes) = mpsc::channel();
    let file = cartridge();
    let (playback, mut frames) = Playback::start(Cartridge::Pulse(file.path().into()), move || {
        wake.send(()).unwrap()
    })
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
    let file = cartridge();
    let (playback, _) = Playback::start(Cartridge::Pulse(file.path().into()), move || {
        wake.send(()).unwrap()
    })
    .unwrap();
    drop(playback);
    // No wake can arrive after the host has gone away.
    assert_eq!(wakes.try_recv(), Ok(()));
    assert_eq!(wakes.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

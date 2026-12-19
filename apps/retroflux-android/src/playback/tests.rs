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

#[test]
fn invalid_cartridge_wakes_host_without_opening_audio_or_publishing() {
    let file = cartridge();
    std::fs::write(file.path(), [16]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (playback, mut frames) =
        Playback::start(file.path().into(), move || wake.send(()).unwrap()).unwrap();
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
        file.path().into(),
        move || {
            let _ = wake.send(());
        },
        move |_| {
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
    let (playback, mut frames) =
        Playback::start(file.path().into(), move || wake.send(()).unwrap()).unwrap();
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
    let (playback, _) =
        Playback::start(file.path().into(), move || wake.send(()).unwrap()).unwrap();
    drop(playback);
    // No wake can arrive after the host has gone away.
    assert_eq!(wakes.try_recv(), Ok(()));
    assert_eq!(wakes.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

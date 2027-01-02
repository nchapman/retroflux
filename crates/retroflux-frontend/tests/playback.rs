//! Exercise the event-driven host boundary, not just the worker's command queue.
#[path = "../../../tests/support/mod.rs"]
mod support;

use retroflux_frontend::playback::Game;
use retroflux_frontend::{Backend, Control, Launch, Status};
use retroflux_input::Pad;
use retroflux_libretro::LibretroCore;
use retroflux_runtime::{ContentId, GameFiles, SaveFolders, StateSlots};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

// The reusable loader holds one process-wide lease until worker teardown.
static LOADER: Mutex<()> = Mutex::new(());
static PULSE: LazyLock<PathBuf> = LazyLock::new(|| support::build_core("retroflux-pulse-libretro"));

fn open() -> Result<LibretroCore, String> {
    #[allow(unsafe_code)]
    // SAFETY: Only the synchronous workspace Pulse fixture is opened. Tests
    // serialize sessions, including teardown, before switching worker threads.
    unsafe { LibretroCore::open_reusable(&*PULSE) }.map_err(|e| e.to_string())
}

fn fixture() -> (std::sync::MutexGuard<'static, ()>, support::TestDir) {
    let guard = LOADER.lock().unwrap();
    LazyLock::force(&PULSE);
    (guard, support::TestDir::new("device"))
}
use retroflux_frontend::settings::{Edit, Field};
use retroflux_frontend::{Command, Platform};
use retroflux_input::Button;
use std::sync::mpsc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

fn launch(path: &Path) -> Launch {
    Launch {
        game: retroflux_library::Game::new(
            path.into(),
            retroflux_library::System::new(
                path.parent().unwrap().into(),
                path.with_file_name("ES-DE"),
            )
            .into(),
        ),
        platform: Platform::TrimuiBrick,
        fresh: false,
        adopt: false,
    }
}

/// Where a game opened by [`launch`] keeps its files.
fn files(root: &Path, rom: &Path) -> GameFiles {
    core_files(root, rom, "Pulse")
}

fn core_files(root: &Path, rom: &Path, core: &str) -> GameFiles {
    let system = rom.parent().unwrap().file_name().unwrap().to_str().unwrap();
    SaveFolders::within(root)
        .game(Some(system), Path::new(rom.file_stem().unwrap()), core)
        .unwrap()
}

fn slots(root: &Path, rom: &Path) -> StateSlots {
    let content = ContentId::new(Some(std::io::Cursor::new(&[3][..]))).unwrap();
    files(root, rom).states("Pulse", content).unwrap()
}

fn buttons(held: &[Button]) -> Pad {
    let mut pad = Pad::default();
    for &button in held {
        pad.buttons[button as usize] = true;
    }
    pad
}

#[test]
fn rejected_content_wakes_for_join_without_opening_audio() {
    let (_guard, dir) = fixture();
    let invalid = dir.0.join("invalid.pulse");
    std::fs::write(&invalid, [255]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let game = Game::start_libretro_with_audio(
        launch(&invalid),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(game.finished());
    assert!(game.finish().unwrap_err().contains("rejected"));
}

#[test]
fn menu_binding_from_worker_survives_focus_changes_and_quit() {
    use Button::*;
    let (_guard, dir) = fixture();
    let rom = dir.0.join("Test.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
    let chord = buttons(&[Start, Select]);
    game.pad(Pad::default());
    assert!(!game.pad(chord));
    game.pad(Pad::default());
    let control = &mut game.screen().unwrap().control;
    control.command(Command::Edit(Edit::Set(Field::Menu, "true".into())));
    wakes.recv_timeout(TIMEOUT).unwrap();
    let settings = control.status().unwrap().settings.unwrap();
    assert!(settings.front.shortcuts.start_select);

    // Pausing before the first resume must not open the audio device on focus.
    assert!(game.pad(chord));
    assert!(game.screen().unwrap().menu_open());
    assert!(!game.pad(chord));
    game.set_active(true);
    assert!(!game.running());
    game.pad(Pad::default());
    assert!(game.pad(buttons(&[Down])));
    assert!(game.repeat_deadline().is_some());
    game.set_active(false);
    game.pad(Pad::default());
    assert!(game.pad(buttons(&[B])));
    assert!(!game.screen().unwrap().menu_open());
    assert!(game.repeat_deadline().is_none());
    assert!(!game.running());

    game.screen().unwrap().control.command(Command::Quit);
    game.set_active(true);
    assert!(!game.running());
    game.finish().unwrap();
}

#[test]
fn menu_retains_healthy_audio_but_resume_replaces_a_lost_device() {
    use retroflux_audio::{Output, Sound};
    use retroflux_frontend::pause::Key;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("Tone.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (opened, devices) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        move |mode, volume| {
            assert_eq!(volume, 100);
            let output = Output::custom(mode.sample_rate_hz, 48_000, 32, volume, 512, |reader| {
                let (stream, closed) = mpsc::channel::<()>();
                opened.send((closed, reader)).unwrap();
                stream
            })
            .unwrap();
            Some(Sound::new(output, mode))
        },
    )
    .unwrap();
    assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
    game.set_active(true);
    let (first, reader) = devices.recv_timeout(TIMEOUT).unwrap();
    next(&mut game, &wakes);
    for _ in 0..3 {
        game.menu_key(Key::Toggle);
        assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
        assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Empty));
        game.menu_key(Key::Toggle);
        next(&mut game, &wakes);
        assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    // Abandon the callback while no steps can observe the failure.
    game.menu_key(Key::Toggle);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    drop(reader);
    game.menu_key(Key::Toggle);
    next(&mut game, &wakes);
    assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let (second, _second_reader) = devices.try_recv().unwrap();

    game.menu_key(Key::Toggle);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    game.set_active(false);
    assert_eq!(
        second.recv_timeout(TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    game.set_active(true);
    assert!(!game.running());
    // Synchronize with the worker: restoring a visible menu isn't a resume.
    game.screen().unwrap().control.command(Command::Preview);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    for (number, request, expected) in [(7, 1, 7), (255, 2, 7), (0, 3, 0)] {
        game.screen()
            .unwrap()
            .control
            .command(Command::SelectSlot { number, request });
        let reply = next(&mut game, &wakes);
        assert_eq!(reply.menu_slot, Some(request));
        assert_eq!(reply.slot.number, expected);
        assert!(!matches!(reply.slot.preview, Preview::Pending));
    }
    assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
    game.menu_key(Key::Toggle);
    let (third, _third_reader) = devices.recv_timeout(TIMEOUT).unwrap();
    drop(game);
    assert_eq!(third.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

fn power_game(
    root: &Path,
    opened: mpsc::Sender<(mpsc::Receiver<()>, retroflux_audio::StereoReader)>,
) -> (retroflux_frontend::Application<Game>, mpsc::Receiver<()>) {
    use retroflux_audio::{Output, Sound};
    use retroflux_frontend::{Application, menu::Menu};

    let rom = root.join("sleep.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let game = Game::start_libretro_with_audio(
        launch(&rom),
        root,
        open,
        move || wake.send(()).unwrap(),
        move |mode, volume| {
            let output = Output::custom(mode.sample_rate_hz, 48_000, 32, volume, 512, |reader| {
                let (stream, closed) = mpsc::channel::<()>();
                opened.send((closed, reader)).unwrap();
                stream
            })
            .unwrap();
            Some(Sound::new(output, mode))
        },
    );
    let mut app = Application::new(Platform::TrimuiBrick, Menu::new(None, true));
    app.start(game);
    (app, wakes)
}

#[test]
fn sleep_waits_for_stream_release_and_preserves_pause_until_explicit_resume() {
    use retroflux_frontend::{Activity, pause::Key};

    let (_guard, dir) = fixture();
    let (opened, devices) = mpsc::channel();
    let (mut app, wakes) = power_game(&dir.0, opened);
    let active = Activity::window(true, true);
    app.set_activity(active);
    let (closed, _reader) = devices.recv_timeout(TIMEOUT).unwrap();
    next(app.game().unwrap(), &wakes);
    for _ in 0..2 {
        let reply = app.prepare_sleep().unwrap();
        assert!(app.prepare_sleep().is_none());
        reply.recv_timeout(TIMEOUT).unwrap().unwrap();
        assert_eq!(closed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        app.set_activity(active);
        let game = app.game().unwrap();
        assert!(game.menu_open() && !game.running());
        assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    app.game().unwrap().menu_key(Key::Toggle);
    let (_closed, _reader) = devices.recv_timeout(TIMEOUT).unwrap();
    app.close().unwrap();
}

#[test]
fn doze_wakes_to_pause_until_explicit_resume_after_quick_and_deep_sleep() {
    use retroflux_frontend::Activity;

    let (_guard, dir) = fixture();
    let (opened, devices) = mpsc::channel();
    let (mut app, wakes) = power_game(&dir.0, opened);
    app.require_resume_after_wake();
    let active = Activity::window(true, true);
    app.set_activity(active);
    let (closed, mut reader) = devices.recv_timeout(TIMEOUT).unwrap();
    next(app.game().unwrap(), &wakes);
    // A directly started worker is not a library selection.
    assert!(app.begin_durable_doze().is_none());
    for deep in [false, true] {
        assert!(app.game().unwrap().running());
        app.begin_doze()
            .unwrap()
            .recv_timeout(TIMEOUT)
            .unwrap()
            .unwrap();
        if deep {
            app.deepen_doze()
                .unwrap()
                .recv_timeout(TIMEOUT)
                .unwrap()
                .unwrap();
            assert_eq!(closed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
        assert!(app.wake_doze(active));
        let game = app.game().unwrap();
        assert!(game.menu_open() && !game.running());
        if !deep {
            let mut samples = [1; 1024];
            reader.render(&mut samples);
            reader.render(&mut samples);
            assert!(samples.iter().all(|sample| *sample == 0));
        }
        assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
        game.pad(Pad::default());
        assert!(game.pad(buttons(&[Button::A])));
        assert!(game.running());
        if deep {
            let (_closed, _reader) = devices.recv_timeout(TIMEOUT).unwrap();
        }
    }
    app.close().unwrap();
}

#[test]
fn doze_retains_audio_until_deepened_and_resumes_only_its_own_pause() {
    use retroflux_frontend::{Activity, pause::Key};

    let (_guard, dir) = fixture();
    let (opened, devices) = mpsc::channel();
    let (mut app, wakes) = power_game(&dir.0, opened);
    let active = Activity::window(true, true);
    app.set_activity(active);
    let (closed, mut reader) = devices.recv_timeout(TIMEOUT).unwrap();
    next(app.game().unwrap(), &wakes);
    for deep in [false, true] {
        assert!(app.deepen_doze().is_none());
        let reply = app.begin_doze().unwrap();
        assert!(app.begin_doze().is_none());
        assert!(app.prepare_sleep().is_none());
        reply.recv_timeout(TIMEOUT).unwrap().unwrap();
        assert!(app.game().unwrap().menu_open());
        assert_eq!(closed.try_recv(), Err(mpsc::TryRecvError::Empty));
        let mut samples = [1; 1024];
        reader.render(&mut samples); // Finish any fade to silence.
        reader.render(&mut samples);
        assert!(samples.iter().all(|sample| *sample == 0));
        if deep {
            app.deepen_doze()
                .unwrap()
                .recv_timeout(TIMEOUT)
                .unwrap()
                .unwrap();
            assert!(app.deepen_doze().is_none());
            assert_eq!(closed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
        app.wake_doze(active);
        assert!(app.game().unwrap().running());
    }
    let (_closed, _reader) = devices.recv_timeout(TIMEOUT).unwrap();
    let game = app.game().unwrap();
    game.menu_key(Key::Toggle);
    game.pad(Pad::default());
    game.pad(buttons(&[Button::Down]));
    assert!(game.repeat_deadline().is_some());
    app.begin_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap();
    app.wake_doze(active);
    assert!(app.game().unwrap().repeat_deadline().is_none());
    assert!(app.game().unwrap().menu_open());
    app.game().unwrap().menu_key(Key::Toggle);
    app.begin_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap();
    app.wake_doze(Activity::window(false, true));
    app.set_activity(active);
    assert!(app.game().unwrap().menu_open());

    // Cancellation discards the right to resume even if success arrives late.
    app.game().unwrap().menu_key(Key::Toggle);
    let reply = app.begin_doze().unwrap();
    app.restore(active);
    reply.recv_timeout(TIMEOUT).unwrap().unwrap();
    assert!(!app.wake_doze(active));
    assert!(app.deepen_doze().is_none());
    assert!(app.game().unwrap().menu_open());
    app.close().unwrap();
}

fn next(game: &mut Game, wakes: &mpsc::Receiver<()>) -> Status {
    let end = std::time::Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = game.screen().unwrap().control.status() {
            return status;
        }
        assert!(!game.finished(), "worker exited before update");
        wakes
            .recv_timeout(end.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
    }
}

#[test]
fn worker_replies_in_order_without_replacing_unchanged_settings() {
    use std::sync::Arc;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("settings.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    let fast = Command::Edit(Edit::Set(Field::Fast, "4".into()));
    let stride = Field::Core("pulse_stride".into());
    for command in [
        Command::Preview,
        fast.clone(),
        fast,
        Command::Edit(Edit::Save { game: true }),
        Command::Edit(Edit::Set(stride.clone(), "99".into())),
        Command::Advance,
        Command::Edit(Edit::Set(stride, "1".into())),
        Command::Mute,
    ] {
        game.screen().unwrap().control.command(command);
    }
    let initial = next(&mut game, &wakes).settings.unwrap();
    let changed = next(&mut game, &wakes).settings.unwrap();
    assert!(!Arc::ptr_eq(&initial, &changed));
    assert_eq!(initial.front.fast, 0);
    assert_eq!(changed.front.fast, 4);
    for message in ["", "Saved for game", "Could not apply changes", ""] {
        let reply = next(&mut game, &wakes);
        assert_eq!(reply.message, message);
        assert!(Arc::ptr_eq(&changed, &reply.settings.unwrap()), "{message}");
    }
    // A successful core edit runs the visibility callback even on reapplication.
    let refreshed = next(&mut game, &wakes).settings.unwrap();
    assert!(!Arc::ptr_eq(&changed, &refreshed));
    let muted = next(&mut game, &wakes).settings.unwrap();
    assert_eq!(muted.front.sound, Some(false));
    game.set_active(true);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Muted"));
    game.set_active(false);
    let paused = next(&mut game, &wakes).settings.unwrap();
    assert!(!Arc::ptr_eq(&muted, &paused));
    game.screen().unwrap().control.command(Command::Mute);
    let reply = next(&mut game, &wakes);
    assert_eq!(reply.message, "Audio disabled");
    assert!(Arc::ptr_eq(&paused, &reply.settings.unwrap()));
    game.finish().unwrap();
}

#[test]
fn options_and_slots_survive_relaunch_and_battery_is_checkpointed_on_pause() {
    let (_guard, dir) = fixture();
    let start = |name: &str| {
        let path = dir.0.join(name);
        std::fs::write(&path, [3]).unwrap();
        let (wake, wakes) = mpsc::channel();
        let game = Game::start_libretro_with_audio(
            launch(&path),
            &dir.0,
            open,
            move || wake.send(()).unwrap(),
            |_, _| None,
        )
        .unwrap();
        (game, wakes)
    };
    let (mut game, wakes) = start("first.pulse");
    let mut send = |command| {
        game.screen().unwrap().control.command(command);
        next(&mut game, &wakes)
    };
    assert!(!send(Command::Load).loaded);
    assert_eq!(send(Command::Slot(false)).slot.number, 9);
    assert_eq!(send(Command::Save).message, "Saved state 9");
    send(Command::Edit(Edit::Set(Field::Fast, "4".into())));
    assert_eq!(
        send(Command::Edit(Edit::Save { game: false })).message,
        "Saved for system"
    );
    let stride = Field::Core("pulse_stride".into());
    let invalid = send(Command::Edit(Edit::Set(stride.clone(), "99".into())));
    assert_eq!(invalid.settings.unwrap().options[0].value, "1");
    send(Command::Edit(Edit::Set(stride, "2".into())));
    assert_eq!(
        send(Command::Edit(Edit::Save { game: true })).message,
        "Saved for game"
    );
    assert_eq!(
        send(Command::Edit(Edit::Restore)).settings.unwrap().options[0].value,
        "1"
    );
    send(Command::Mute);
    game.set_active(true);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Muted"));
    game.screen().unwrap().control.command(Command::ToggleFast);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Fast forward"));
    game.set_active(false);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    let rom = dir.0.join("first.pulse");
    let battery = files(&dir.0, &rom).ram_path();
    assert_eq!(std::fs::read(battery).unwrap().len(), 1);
    game.finish().unwrap();

    assert!(slots(&dir.0, &rom).path(StateSlots::RESUME).is_file());
    for (name, expected, saved) in [("first.pulse", "2", true), ("other.pulse", "1", false)] {
        let (mut game, wakes) = start(name);
        game.screen().unwrap().control.command(Command::Slot(false));
        let settings = next(&mut game, &wakes).settings.unwrap();
        assert_eq!(settings.front.fast, 4);
        assert_eq!(settings.options[0].value, expected);
        // Games with identical content still keep separate slots.
        game.screen()
            .unwrap()
            .control
            .command(Command::LoadFromMenu(17));
        let status = next(&mut game, &wakes);
        assert_eq!(status.menu_load, Some(17));
        assert_eq!(status.loaded, saved);
        game.finish().unwrap();
    }
}

use retroflux_frontend::{AppResult, Presentation, preview::Preview};
use retroflux_video::{FrameReceiver, Scale, SoftwareImage, SoftwareVideo};

#[derive(Default)]
struct PulseDisplay {
    column: Option<usize>,
    packed: Option<bool>,
}

impl PulseDisplay {
    fn inspect(&mut self, background: Option<(&mut SoftwareVideo, retroflux_core::Geometry)>) {
        let Some((video, _)) = background else {
            self.clear_frame();
            return;
        };
        let (_, _, image) = video.take_image_if_needed(true).unwrap().unwrap();
        self.packed = Some(matches!(image, SoftwareImage::Rgb565(_)));
        let (_, _, rgba) = video.take_upload_if_needed(true).unwrap().unwrap();
        self.column = Some(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .position(|p| p[1] != 0)
                .unwrap(),
        );
    }
}

impl Presentation for PulseDisplay {
    fn game_transition(
        &self,
        _: retroflux_ui::clean::Transition,
    ) -> retroflux_ui::clean::Transition {
        retroflux_ui::clean::Transition::Instant
    }
    fn clear_frame(&mut self) {
        *self = Self::default();
    }
    fn set_scale(&mut self, _: Scale) {}
    fn draw_latest(
        &mut self,
        _: (u32, u32),
        frames: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        self.inspect(frames.latest());
        Ok(self.column.is_some())
    }
    fn draw_ui<M>(
        &mut self,
        _: (u32, u32),
        _: &mut retroflux_ui::Ui,
        _: &retroflux_ui::Frame<M>,
        background: Option<(&mut SoftwareVideo, retroflux_core::Geometry)>,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        self.inspect(background);
        Ok(false)
    }
}

#[test]
fn first_software_frame_uses_the_presenters_storage_not_the_platform() {
    use retroflux_frontend::emulators::Resolver;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("pulse/Bar.pulse");
    std::fs::create_dir(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, [3]).unwrap();
    std::fs::write(dir.0.join("libretroflux_pulse_libretro.so"), []).unwrap();
    let resolver = Resolver::package(&dir.0, &dir.0);
    for platform in [
        Platform::MiyooMini,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::Android,
        Platform::Desktop,
    ] {
        for packed in [false, true] {
            let mut request = launch(&rom);
            request.platform = platform;
            request.fresh = true;
            let plan = resolver.plan(request).unwrap();
            let plan = if packed { plan.prefer_rgb565() } else { plan };
            let (wake, wakes) = mpsc::channel();
            let mut game = plan
                .start_with_audio(|_| open(), move || wake.send(()).unwrap(), |_, _| None)
                .unwrap();
            game.screen().unwrap().control.command(Command::Advance);
            next(&mut game, &wakes);
            game.screen().unwrap().control.command(Command::Save);
            let Preview::Image(_, _, pixels) = next(&mut game, &wakes).slot.preview else {
                panic!("missing preview")
            };
            assert_eq!(&pixels[12..16], &[0, 255, 0, 255]);
            let mut display = PulseDisplay::default();
            game.screen()
                .unwrap()
                .draw(&mut display, (320, 240), || {})
                .unwrap();
            assert_eq!(display.packed, Some(packed), "{platform:?}");
            game.finish().unwrap();
        }
    }
}

#[test]
fn paused_reset_and_restore_retire_displayed_frames() {
    let (_guard, dir) = fixture();
    let rom = dir.0.join("timeline.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    for action in [Command::Reset, Command::ResetFromMenu(42), Command::Load] {
        game.set_active(true);
        next(&mut game, &wakes);
        game.set_active(false);
        assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
        let mut display = PulseDisplay::default();
        game.screen()
            .unwrap()
            .draw(&mut display, (320, 240), || {})
            .unwrap();
        assert!(display.column.is_some());
        game.screen().unwrap().control.command(Command::Save);
        assert!(matches!(
            next(&mut game, &wakes).slot.preview,
            Preview::Image(..)
        ));
        // A replaced slot's old thumbnail must not survive a discontinuity.
        slots(&dir.0, &rom).save(0, &[7]).unwrap();
        game.screen().unwrap().control.command(action.clone());
        let status = next(&mut game, &wakes);
        assert_eq!(
            status.menu_reset,
            (action == Command::ResetFromMenu(42)).then_some(42)
        );
        assert_eq!(status.loaded, action == Command::Load);
        assert!(matches!(status.slot.preview, Preview::Legacy));
        game.screen()
            .unwrap()
            .draw(&mut display, (320, 240), || {})
            .unwrap();
        assert!(
            display.column.is_none(),
            "old frame still visible after {action:?}"
        );
    }
    // Exercise the actual pause backdrop, including steps after discontinuities.
    use retroflux_frontend::pause::Key;
    game.menu_key(Key::Toggle);
    game.set_active(true);
    let draw = |game: &mut Game| {
        let mut display = PulseDisplay::default();
        game.screen()
            .unwrap()
            .draw(&mut display, (320, 240), || {})
            .unwrap();
        assert!(game.menu_open() && !game.running());
        display.column
    };
    assert_eq!(draw(&mut game), None);
    for (command, column) in [
        (Command::Reset, None),
        (Command::Advance, Some(3)),
        (Command::Save, Some(3)),
        (Command::Advance, Some(4)),
        (Command::Advance, Some(5)),
        (Command::Load, None),
        (Command::Advance, Some(4)),
    ] {
        game.screen().unwrap().control.command(command);
        assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
        assert_eq!(draw(&mut game), column);
    }
    // Even a refusal may have opened the tray. Retire the image and query
    // the drive again instead of inferring success from the requested index.
    game.screen().unwrap().control.command(Command::Preview);
    let before = next(&mut game, &wakes).settings.unwrap();
    game.screen()
        .unwrap()
        .control
        .command(Command::ChangeDisc(1));
    let refused = next(&mut game, &wakes);
    assert!(refused.message.starts_with("Disc change failed:"));
    assert!(!std::sync::Arc::ptr_eq(&before, &refused.settings.unwrap()));
    assert_eq!(draw(&mut game), None);
    game.finish().unwrap();
}

#[test]
fn retained_audio_is_silent_during_rapid_advances() {
    use retroflux_audio::{Output, Sound};
    use retroflux_frontend::pause::Key;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("tone.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let (opened, devices) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        move |mode, volume| {
            let output = Output::custom(mode.sample_rate_hz, 48_000, 32, volume, 512, |reader| {
                opened.send(reader).unwrap();
            })
            .unwrap();
            Some(Sound::new(output, mode))
        },
    )
    .unwrap();
    game.set_active(true);
    let mut reader = devices.recv_timeout(TIMEOUT).unwrap();
    next(&mut game, &wakes);
    game.menu_key(Key::Toggle);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    let mut samples = [0; 1024];
    reader.render(&mut samples);
    for _ in 0..8 {
        game.screen().unwrap().control.command(Command::Advance);
    }
    for _ in 0..8 {
        assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    }
    reader.render(&mut samples);
    assert!(samples.iter().all(|sample| *sample == 0));
    assert!(game.menu_open() && !game.running());
    game.finish().unwrap();
}

#[test]
fn function_keys_follow_the_live_application_from_library_to_pause_and_back() {
    use retroflux_frontend::keyboard::{Code::*, Response};
    use retroflux_frontend::{Application, menu::Menu};

    let (_guard, dir) = fixture();
    let mut app = Application::<Game>::new(Platform::Desktop, Menu::default());
    assert!(matches!(
        app.keyboard(F2, true, false, false),
        Some(Response::Resize(640, 480))
    ));
    assert!(app.keyboard(F2, true, true, false).is_none());
    assert!(app.keyboard(F2, true, false, true).is_none());

    let rom = dir.0.join("keyboard.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let mut request = launch(&rom);
    request.platform = Platform::Desktop;
    let (wake, wakes) = mpsc::channel();
    app.start(Game::start_libretro_with_audio(
        request,
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    ));
    let game = app.game().unwrap();
    game.set_active(true);
    next(game, &wakes);
    for (code, message) in [(F2, "Saved state 0"), (F4, "Loaded state 0")] {
        assert!(matches!(
            app.keyboard(code, true, false, false),
            Some(Response::Redraw)
        ));
        assert_eq!(next(app.game().unwrap(), &wakes).message, message);
    }

    assert!(matches!(
        app.keyboard(F1, true, false, false),
        Some(Response::Redraw)
    ));
    assert!(app.game().unwrap().menu_open());
    assert!(app.keyboard(F1, true, true, false).is_none());
    assert!(app.keyboard(F2, true, false, false).is_none());
    assert!(matches!(
        app.keyboard(KeyP, true, false, false),
        Some(Response::Redraw)
    ));
    assert!(!app.game().unwrap().menu_open());

    app.close().unwrap();
    assert!(matches!(
        app.keyboard(F1, true, false, false),
        Some(Response::Resize(320, 240))
    ));
}

#[test]
fn losing_focus_releases_momentary_fast_forward_even_without_a_key_up() {
    let (_guard, dir) = fixture();
    let rom = dir.0.join("focus.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    game.shortcut(Command::HoldFast(true));
    assert_eq!(next(&mut game, &wakes).indicator, Some("Fast forward"));
    game.set_active(false);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    game.set_active(true);
    assert_eq!(next(&mut game, &wakes).indicator, None);
    game.finish().unwrap();
}

#[test]
fn warm_checkpoint_conflict_is_visible_even_without_a_new_pause_transition() {
    use retroflux_frontend::Activity;

    let (_guard, dir) = fixture();
    let ram = files(&dir.0, &dir.0.join("sleep.pulse"))
        .ram(1)
        .unwrap()
        .path()
        .to_owned();
    let (opened, _devices) = mpsc::channel();
    let (mut app, wakes) = power_game(&dir.0, opened);
    let active = Activity::window(true, true);
    app.set_activity(active);
    next(app.game().unwrap(), &wakes);
    std::fs::write(&ram, [99]).unwrap();
    let game = app.game().unwrap();
    game.menu_key(retroflux_frontend::pause::Key::Toggle);
    assert!(next(game, &wakes).message.contains("RAM save failed"));

    let error = app
        .begin_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap_err();
    app.restore(active);
    assert!(error.contains("RAM save failed"), "{error}");
    assert_eq!(std::fs::read(&ram).unwrap(), [99]);
    std::fs::remove_file(&ram).unwrap();
    let game = app.game().unwrap();
    assert!(game.menu_open());
    let status = game
        .screen()
        .unwrap()
        .control
        .status()
        .expect("missing warning on return to Pause");
    assert!(status.message.contains("RAM save failed"));
    app.shutdown(Ok(())).unwrap();
}

#[test]
fn power_checkpoint_rejects_a_conflict_without_overwriting_the_other_save() {
    use retroflux_frontend::{Activity, Application, menu::Menu};
    let (_guard, dir) = fixture();
    let rom = dir.0.join("power-conflict.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let ram = files(&dir.0, &rom).ram(1).unwrap().path().to_owned();
    let (wake, wakes) = mpsc::channel();
    let mut app = Application::new(Platform::Handheld, Menu::default());
    app.start(Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    ));
    let active = Activity::window(true, true);
    app.set_activity(active);
    next(app.game().unwrap(), &wakes);
    std::fs::write(&ram, [99]).unwrap();
    for _ in 0..2 {
        let error = app
            .prepare_sleep()
            .unwrap()
            .recv_timeout(TIMEOUT)
            .unwrap()
            .unwrap_err();
        assert!(error.contains("RAM save failed"), "{error}");
        assert_eq!(std::fs::read(&ram).unwrap(), [99]);
        app.set_activity(active);
        assert!(!app.game().unwrap().running());
    }
    app.game()
        .unwrap()
        .menu_key(retroflux_frontend::pause::Key::Toggle);
    let error = app
        .begin_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap_err();
    assert!(error.contains("RAM save failed"), "{error}");
    assert!(app.deepen_doze().is_none());
    app.wake_doze(active);
    assert!(app.game().unwrap().menu_open());
    assert_eq!(std::fs::read(&ram).unwrap(), [99]);
    std::fs::remove_file(&ram).unwrap();
    app.shutdown(Ok(())).unwrap();
    assert!(slots(&dir.0, &rom).path(StateSlots::RESUME).exists());
}

#[test]
fn checkpoint_conflict_is_visible_and_a_rejected_load_keeps_the_game_running() {
    use std::fs;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("conflict.pulse");
    fs::write(&rom, [3]).unwrap();
    let ram = files(&dir.0, &rom).ram(1).unwrap().path().to_owned();
    let slots = slots(&dir.0, &rom);
    slots.save(0, &[255]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    fs::write(&ram, [99]).unwrap();
    game.set_active(false);
    let pause = next(&mut game, &wakes);
    assert_eq!(pause.indicator, Some("Paused"));
    assert!(pause.message.contains("RAM save failed"));
    assert_eq!(fs::read(&ram).unwrap(), [99]);
    fs::remove_file(&ram).unwrap();
    game.screen().unwrap().control.command(Command::Load);
    let status = next(&mut game, &wakes);
    assert_eq!(status.message, "Load failed slot 0");
    assert!(!status.loaded && status.undo.is_none());
    game.set_active(true);
    next(&mut game, &wakes);
    game.finish().unwrap();
    assert_eq!(fs::read(&ram).unwrap().len(), 1);
    assert!(slots.path(StateSlots::RESUME).exists());
}

#[test]
fn undo_swaps_overwritten_saves_but_never_rewinds_a_load() {
    use retroflux_frontend::Undo;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("undo.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let slots = slots(&dir.0, &rom);
    slots.save(0, &[9]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    let mut send = |command| {
        game.screen().unwrap().control.command(command);
        next(&mut game, &wakes)
    };
    let status = send(Command::Undo);
    assert_eq!(status.message, "Nothing to undo");
    assert_eq!(send(Command::Save).undo, Some(Undo::Save));
    assert_eq!(slots.load(0).unwrap(), [3]);
    for expected in [9, 3, 9] {
        let status = send(Command::Undo);
        assert_eq!(status.message, "Restored slot 0");
        assert_eq!(status.undo, Some(Undo::Save));
        assert_eq!(slots.load(0).unwrap(), [expected]);
    }
    // Loading replaces the running game's state, not the slot.
    let status = send(Command::Load);
    assert!(status.loaded);
    assert_eq!(status.undo, None);
    assert_eq!(send(Command::Undo).message, "Nothing to undo");
    // An empty slot has nothing to bring back.
    send(Command::Slot(true));
    assert_eq!(send(Command::Save).undo, None);
    assert_eq!(slots.load(1).unwrap(), [9]);
    game.finish().unwrap();
}

#[test]
fn shutdown_during_menu_reset_never_resumes_play() {
    use retroflux_frontend::pause::Key;

    if !rerunning() {
        let name = "shutdown_during_menu_reset_never_resumes_play";
        assert!(
            rerun(name, Some("save-reset-shutdown"))
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let dir = support::TestDir::new("reset");
    let core = support::build_core("retroflux-test-core");
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected resume"),
    )
    .unwrap();
    game.menu_key(Key::Toggle);
    game.set_active(true);
    let mut display = PulseDisplay::default();
    game.screen()
        .unwrap()
        .draw(&mut display, (640, 480), || {})
        .unwrap();
    for key in [Key::Last, Key::Up, Key::Accept, Key::Accept] {
        game.menu_key(key);
    }
    wakes.recv_timeout(TIMEOUT).unwrap();
    game.screen()
        .unwrap()
        .draw(&mut display, (640, 480), || {})
        .unwrap();
    assert!(game.menu_open() && !game.running());
    assert!(game.finish().unwrap_err().contains("shutdown"));
}

#[test]
fn paused_load_and_reset_report_the_restored_disc_immediately() {
    const CHILD: &str = "RETROFLUX_DISC_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "paused_load_and_reset_report_the_restored_disc_immediately",
            ])
            .env(CHILD, "1")
            .env("RETROFLUX_SCENARIO", "state-disc")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = support::TestDir::new("drive");
    let core = support::build_cdylib_profile("retroflux-test-core", None, true);
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected resume"),
    )
    .unwrap();
    for (command, expected) in [
        (Command::ChangeDisc(1), 1),
        (Command::Save, 1),
        (Command::ChangeDisc(0), 0),
        (Command::Load, 1),
        (Command::Reset, 0),
    ] {
        game.screen().unwrap().control.command(command);
        let status = next(&mut game, &wakes);
        assert_eq!(
            status.settings.unwrap().disc.unwrap().current,
            Some(expected),
            "{}",
            status.message
        );
    }
    game.finish().unwrap();
}

#[test]
fn the_inserted_disc_is_remembered_for_the_next_launch() {
    const CHILD: &str = "RETROFLUX_PLAYLIST_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "the_inserted_disc_is_remembered_for_the_next_launch",
            ])
            .env(CHILD, "1")
            .env("RETROFLUX_SCENARIO", "state-playlist")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = support::TestDir::new("playlist");
    let core = support::build_cdylib_profile("retroflux-test-core", None, true);
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    // Report the disc at launch, then optionally change it. Without a step
    // there's no resume state, which would also bring back the disc.
    let play = |fresh, change: Option<u32>| {
        let mut request = launch(&rom);
        request.fresh = fresh;
        let (wake, wakes) = mpsc::channel();
        let core = core.clone();
        let mut game = Game::start_libretro_with_audio(
            request,
            &dir.0,
            move || {
                #[allow(unsafe_code)]
                // SAFETY: One synchronous workspace diagnostic core in an isolated process.
                unsafe { LibretroCore::open_reusable(core) }.map_err(|e| e.to_string())
            },
            move || wake.send(()).unwrap(),
            |_, _| None,
        )
        .unwrap();
        let mut send = |command| {
            game.screen().unwrap().control.command(command);
            let status = next(&mut game, &wakes);
            status.settings.unwrap().disc.unwrap().current
        };
        let first = send(Command::Save);
        if let Some(disc) = change {
            assert_eq!(send(Command::ChangeDisc(disc)), Some(disc));
        }
        game.finish().unwrap();
        first
    };
    assert_eq!(play(false, Some(1)), Some(0));
    assert_eq!(play(false, None), Some(1));
    // Leaving again without playing or changing it keeps the record.
    assert_eq!(play(true, None), Some(0));
    assert_eq!(play(false, None), Some(1));
    assert_eq!(play(true, Some(1)), Some(0));
    assert_eq!(play(false, Some(0)), Some(1));
    assert_eq!(play(false, None), Some(0));
}

#[test]
fn a_game_that_exits_by_itself_can_still_be_resumed() {
    const CHILD: &str = "RETROFLUX_EXIT_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_game_that_exits_by_itself_can_still_be_resumed",
            ])
            .env(CHILD, "1")
            .env("RETROFLUX_SCENARIO", "observe-memory")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = support::TestDir::new("exit");
    let core = support::build_cdylib_profile("retroflux-test-core", None, true);
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || {
            let _ = wake.send(());
        },
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    while !game.finished() {
        wakes.recv_timeout(TIMEOUT).unwrap();
    }
    game.finish().unwrap();
    let content = ContentId::new(Some(std::io::Cursor::new(&b"test"[..]))).unwrap();
    let states = core_files(&dir.0, &rom, "Diagnostic").states("Diagnostic", content);
    assert!(states.unwrap().path(StateSlots::RESUME).exists());
}

/// Run one test again in its own process, optionally as a diagnostic scenario.
fn rerun(name: &str, scenario: Option<&str>) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture"])
        .env("RETROFLUX_CHILD", "1");
    if let Some(scenario) = scenario {
        command.env("RETROFLUX_SCENARIO", scenario);
    }
    command
}

fn rerunning() -> bool {
    std::env::var_os("RETROFLUX_CHILD").is_some()
}

#[test]
fn a_resized_battery_region_is_recovered_and_the_game_still_resumes() {
    if !rerunning() {
        let name = "a_resized_battery_region_is_recovered_and_the_game_still_resumes";
        assert!(rerun(name, Some("save-resize")).status().unwrap().success());
        return;
    }
    let dir = support::TestDir::new("resize");
    let core = support::build_core("retroflux-test-core");
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let files = core_files(&dir.0, &rom, "Diagnostic");
    let ram = files.ram_path();
    std::fs::create_dir_all(ram.parent().unwrap()).unwrap();
    std::fs::write(&ram, [1, 11, 21, 0]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || {
            let _ = wake.send(());
        },
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    let error = game.finish().unwrap_err();
    assert!(error.contains("game.srm.recovered"), "{error}");
    assert_eq!(std::fs::read(&ram).unwrap(), [1, 11, 21, 0]);
    let recovered = std::fs::read(ram.with_extension("srm.recovered")).unwrap();
    assert_eq!(recovered.len(), 3);
    let content = ContentId::new(Some(std::io::Cursor::new(&b"test"[..]))).unwrap();
    let states = files.states("Diagnostic", content).unwrap();
    assert!(
        states
            .resume(files.battery_id().unwrap())
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_closed_terminal_does_not_prevent_the_final_save() {
    if !rerunning() {
        let name = "a_closed_terminal_does_not_prevent_the_final_save";
        let mut child = rerun(name, None)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Building the core still needs the terminal, so close it after that.
        let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().ends_with("core built")));
        drop(child.stderr.take());
        drop(child.stdin.take());
        lines.for_each(drop);
        assert!(child.wait().unwrap().success());
        return;
    }
    let (_guard, dir) = fixture();
    println!("core built");
    std::io::stdin().read_line(&mut String::new()).unwrap();
    let rom = dir.0.join("hangup.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || {
            let _ = wake.send(());
        },
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    game.finish().unwrap();
    assert!(files(&dir.0, &rom).ram_path().exists());
    assert!(slots(&dir.0, &rom).path(StateSlots::RESUME).exists());
}

#[test]
fn failed_teardown_preserves_the_last_pause_checkpoint() {
    const CHILD: &str = "RETROFLUX_TEARDOWN_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "failed_teardown_preserves_the_last_pause_checkpoint",
            ])
            .env(CHILD, "1")
            .env("RETROFLUX_SCENARIO", "save-bad-unload")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let core = support::build_core("retroflux-test-core");
    let dir = support::TestDir::new("teardown");
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    game.set_active(false);
    assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
    let ram = files(&dir.0, &rom).ram_path();
    let checkpoint = std::fs::read(&ram).unwrap();
    game.set_active(true);
    next(&mut game, &wakes);
    // Esc requests quit while running. It must not trigger a pause checkpoint.
    game.shortcut(retroflux_frontend::Command::Quit);
    game.finish().unwrap_err();
    assert_eq!(std::fs::read(ram).unwrap(), checkpoint);
}

#[test]
fn resume_respects_fresh_stale_and_damaged_states() {
    use std::fs;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("resume.pulse");
    fs::write(&rom, [3]).unwrap();
    let slots = slots(&dir.0, &rom);
    let files = files(&dir.0, &rom);
    let resume_with = |state: &[u8]| {
        slots
            .save_resume(state, files.battery_id().unwrap())
            .unwrap();
    };
    let start = |fresh| {
        let mut request = launch(&rom);
        request.fresh = fresh;
        let (wake, wakes) = mpsc::channel();
        let game = Game::start_libretro_with_audio(
            request,
            &dir.0,
            open,
            move || wake.send(()).unwrap(),
            |_, _| None,
        )
        .unwrap();
        (game, wakes)
    };
    // Inspect the startup column in a manual slot before any real-time steps.
    let run = |fresh, play| {
        let (mut game, wakes) = start(fresh);
        game.screen().unwrap().control.command(Command::Save);
        assert_eq!(next(&mut game, &wakes).message, "Saved state 0");
        if play {
            game.set_active(true);
            next(&mut game, &wakes);
        }
        game.finish().unwrap();
        slots.load(0).unwrap()
    };
    assert_eq!(run(false, true), [3]);
    assert_eq!(run(false, false), slots.load(StateSlots::RESUME).unwrap());
    resume_with(&[9]);
    assert_eq!(run(true, false), [3]);
    assert_eq!(run(false, false), [9]);
    // A save copied from elsewhere usually keeps its old modification time.
    let ram = files.ram_path();
    let battery = fs::read(&ram).unwrap();
    fs::write(&ram, [battery[0].wrapping_add(1)]).unwrap();
    fs::File::options()
        .write(true)
        .open(&ram)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(run(false, false), [3]);
    fs::write(&ram, battery).unwrap();
    assert_eq!(run(false, false), [9]);

    // A core may accept a state that is stuck in its boot screen. Start Fresh
    // followed by one step and a clean exit must replace even a valid state.
    let (mut game, wakes) = start(true);
    game.screen().unwrap().control.command(Command::Advance);
    next(&mut game, &wakes);
    game.finish().unwrap();
    assert_eq!(run(false, false), [4]);

    // Neither a rejected nor a damaged state blocks the game. The next exit
    // replaces it and keeps the old file.
    let state = slots.path(StateSlots::RESUME);
    let aside = state.with_extension("auto.prev");
    resume_with(&[1; 64]);
    let rejected = fs::read(&state).unwrap();
    for old in [rejected, b"damaged".to_vec()] {
        fs::write(&state, &old).unwrap();
        let (mut game, wakes) = start(false);
        game.set_active(true);
        assert!(next(&mut game, &wakes).message.contains("Couldn't resume"));
        game.finish().unwrap();
        assert_eq!(fs::read(&aside).unwrap(), old);
        assert_eq!(run(false, false), slots.load(StateSlots::RESUME).unwrap());
    }
}

#[test]
fn another_games_saves_are_used_only_with_consent() {
    use std::fs;

    let (_guard, dir) = fixture();
    let start = |request| {
        let (wake, wakes) = mpsc::channel();
        let game = Game::start_libretro_with_audio(
            request,
            &dir.0,
            open,
            move || wake.send(()).unwrap(),
            |_, _| None,
        )
        .unwrap();
        (game, wakes)
    };
    let play = |request| {
        let (mut game, wakes) = start(request);
        game.set_active(true);
        next(&mut game, &wakes);
        assert!(!game.needs_consent());
        game.finish().unwrap();
    };
    let first = dir.0.join("Game.pulse");
    let second = dir.0.join("Game.pulse2");
    fs::write(&first, [3]).unwrap();
    play(launch(&first));
    let saved = files(&dir.0, &first).ram_path();
    let progress = fs::read(&saved).unwrap();
    let resume = fs::read(slots(&dir.0, &first).path(StateSlots::RESUME)).unwrap();

    // The same name with another extension, as when a folder has both formats.
    fs::write(&second, [4]).unwrap();
    for fresh in [false, true] {
        let mut request = launch(&second);
        request.fresh = fresh;
        let (game, wakes) = start(request);
        wakes.recv_timeout(TIMEOUT).unwrap();
        assert!(game.needs_consent());
        assert!(game.finish().unwrap_err().contains("another game"));
        assert_eq!(fs::read(&saved).unwrap(), progress);
        let state = slots(&dir.0, &first).path(StateSlots::RESUME);
        assert_eq!(fs::read(state).unwrap(), resume);
    }
    play(launch(&first));
    let adopt = || {
        let mut request = launch(&second);
        (request.fresh, request.adopt) = (true, true);
        request
    };
    // Accepting saves that turn out not to work leaves the owner unchanged.
    let progress = fs::read(&saved).unwrap();
    fs::write(&saved, [1, 2]).unwrap();
    let (game, wakes) = start(adopt());
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(game.finish().unwrap_err().contains("can't use"));
    fs::write(&saved, progress).unwrap();
    play(launch(&first));
    play(adopt());
    // Now they belong to the second game, and the first has to ask.
    play(launch(&second));
    let (game, wakes) = start(launch(&first));
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(game.needs_consent());
    game.finish().unwrap_err();
}

#[test]
fn panic_publishes_completion_before_the_final_wake() {
    let dir = support::TestDir::new("panic");
    let (wake, wakes) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let game = Game::start_libretro_with_audio(
        launch(&dir.0.join("Test.pulse")),
        &dir.0,
        || panic!("core open panicked"),
        move || {
            let _ = wake.send(());
            let _ = wait.recv_timeout(TIMEOUT);
        },
        |_, _| None,
    )
    .unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    // The worker is still in wake, so JoinHandle::is_finished cannot help.
    let finished = game.finished();
    release.send(()).unwrap();
    assert!(finished);
    assert_eq!(game.finish().unwrap_err(), "Playback worker panicked");
}

#[test]
fn interrupted_fresh_launch_before_first_step_preserves_resume() {
    use std::fs;

    let (_guard, dir) = fixture();
    let rom = dir.0.join("resume.pulse");
    fs::write(&rom, [3]).unwrap();
    let slots = slots(&dir.0, &rom);
    let battery = files(&dir.0, &rom).battery_id().unwrap();
    slots.save_resume(&[9], battery).unwrap();
    for suspend in [true, false] {
        let mut request = launch(&rom);
        request.fresh = true;
        let (wake, wakes) = mpsc::channel();
        let (opening, opened) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let mut game = Game::start_libretro_with_audio(
            request,
            &dir.0,
            open,
            move || wake.send(()).unwrap(),
            move |_, _| {
                opening.send(()).unwrap();
                wait.recv_timeout(TIMEOUT).unwrap();
                None
            },
        )
        .unwrap();
        game.set_active(true);
        opened.recv_timeout(TIMEOUT).unwrap();
        if suspend {
            game.set_active(false);
        } else {
            game.screen().unwrap().control.set_paused(true);
        }
        release.send(()).unwrap();
        assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
        game.finish().unwrap();
    }
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        open,
        move || wake.send(()).unwrap(),
        |_, _| None,
    )
    .unwrap();
    game.screen().unwrap().control.command(Command::Save);
    assert_eq!(next(&mut game, &wakes).message, "Saved state 0");
    game.finish().unwrap();
    assert_eq!(slots.load(0).unwrap(), [9]);
}

#[test]
fn rapid_advances_use_the_stepping_clock_and_stop_on_failure() {
    const CHILD: &str = "RETROFLUX_ADVANCE_FIXTURE";
    let Ok(scenario) = std::env::var(CHILD) else {
        for scenario in ["descriptor-pads", "save-bad-step"] {
            let dir = support::TestDir::new("advance");
            let trace = dir.0.join("trace");
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rapid_advances_use_the_stepping_clock_and_stop_on_failure",
                ])
                .env(CHILD, scenario)
                .env("RETROFLUX_SCENARIO", scenario)
                .env("RETROFLUX_TRACE", &trace)
                .status()
                .unwrap();
            assert!(status.success());
            let log = std::fs::read_to_string(trace).unwrap();
            assert_eq!(log.lines().filter(|line| *line == "run").count(), 2);
            if scenario == "descriptor-pads" {
                assert_eq!(log.matches("throttle mode=1 rate=0 ").count(), 2);
                assert_eq!(log.matches("frame-time usec=16666").count(), 2);
            }
        }
        return;
    };
    let core = support::build_core("retroflux-test-core");
    let dir = support::TestDir::new("step");
    let rom = dir.0.join("game.diag");
    std::fs::write(&rom, b"test").unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start_libretro_with_audio(
        launch(&rom),
        &dir.0,
        move || {
            #[allow(unsafe_code)]
            // SAFETY: One synchronous workspace diagnostic core in an isolated process.
            unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())
        },
        move || wake.send(()).unwrap(),
        |_, _| panic!("advance opened audio"),
    )
    .unwrap();
    game.menu_key(retroflux_frontend::pause::Key::Toggle);
    game.set_active(true);
    let failing = scenario == "save-bad-step";
    for _ in 0..if failing { 3 } else { 2 } {
        game.screen().unwrap().control.command(Command::Advance);
    }
    if failing {
        assert!(game.finish().is_err());
        assert!(!files(&dir.0, &rom).ram_path().exists());
    } else {
        // The second run repeats the image; it still gets its own acknowledgement.
        for _ in 0..2 {
            assert_eq!(next(&mut game, &wakes).indicator, Some("Paused"));
        }
        assert!(game.menu_open() && !game.running());
        game.finish().unwrap();
    }
}

use retroflux_frontend::{
    Application,
    emulators::Resolver,
    environment::card::{Profile, Storage},
};

fn pulse_card(root: &Path) -> (Storage<impl Profile>, PathBuf, Resolver) {
    use std::fs;
    #[derive(Clone, Copy)]
    struct Card;
    impl Profile for Card {
        fn data_directory(&self) -> &str {
            "data"
        }
        fn platform(&self) -> Platform {
            Platform::Handheld
        }
    }
    let card = Storage::local(Card, root).unwrap();
    let rom = card.roms.join("pulse/Pulse.pulse");
    fs::write(&rom, [3]).unwrap();
    fs::write(root.join("libretroflux_pulse_libretro.so"), []).unwrap();
    let resolver = Resolver::package(root, &card.saves);
    (card, rom, resolver)
}

fn poll_resume(
    app: &mut Application<Game>,
    hint: &[u8],
) -> Option<retroflux_frontend::playback::LaunchPlan> {
    use std::{task::Poll, time::Instant};
    let end = Instant::now() + TIMEOUT;
    loop {
        assert!(Instant::now() < end);
        app.update();
        if let Poll::Ready(result) = app.cold_resume(hint) {
            return result;
        }
        std::thread::yield_now();
    }
}

fn launch_one_frame(app: &mut Application<Game>, resolver: &Resolver) -> mpsc::Receiver<()> {
    use retroflux_frontend::{Event, Request};
    assert!(poll_resume(app, b"../../other.pulse").is_none());
    assert!(app.playable());
    app.draw(&mut PulseDisplay::default(), (640, 480), || {})
        .unwrap();
    let Some(Request::Launch(launch)) = app.input(Event::Button(Button::A, false)) else {
        panic!("manual launch")
    };
    let (wake, wakes) = mpsc::channel();
    app.start(resolver.plan(launch).unwrap().start_with_audio(
        |_| open(),
        move || wake.send(()).unwrap(),
        |_, _| None,
    ));
    let game = app.game().unwrap();
    assert!(!game.menu_open());
    game.screen().unwrap().control.command(Command::Advance);
    next(game, &wakes);
    wakes
}

#[test]
fn durable_doze_publishes_exact_pulse_state_before_quick_or_deep_wake() {
    use std::fs;
    let (_guard, dir) = fixture();
    let (card, rom, resolver) = pulse_card(&dir.0);
    let mut app = card.application([]).unwrap();
    app.set_resolver(resolver.clone());
    let wakes = launch_one_frame(&mut app, &resolver);
    let files = core_files(&card.saves, &rom, "retroflux_pulse");
    let content = ContentId::new(Some(std::io::Cursor::new(&[3][..]))).unwrap();
    let slots = files.states("Pulse", content).unwrap();
    let state = slots.path(StateSlots::RESUME);
    let ram = files.ram_path();
    assert!(
        app.draw(&mut PulseDisplay::default(), (640, 480), || {})
            .unwrap()
            .presented
            .is_some()
    );
    app.require_resume_after_wake();
    slots.save(2, &[7]).unwrap();
    let active = retroflux_frontend::Activity::window(true, true);
    app.game()
        .unwrap()
        .menu_key(retroflux_frontend::pause::Key::Toggle);
    app.set_activity(active);
    // A foreign battery image must survive; a failed automatic slot must
    // not tear down the running worker or authorize a second stage.
    fs::write(&ram, [99]).unwrap();
    let fail = |app: &mut Application<Game>| {
        // The launch's history write can still be in flight.
        let end = std::time::Instant::now() + TIMEOUT;
        let reply = loop {
            if let Some((_, reply)) = app.begin_durable_doze() {
                break reply;
            }
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        };
        let error = reply.recv_timeout(TIMEOUT).unwrap().unwrap_err();
        assert!(app.deepen_doze().is_none());
        app.restore(active);
        assert!(app.game().unwrap().menu_open());
        error
    };
    assert!(fail(&mut app).contains("RAM save failed"));
    assert!(!state.exists());
    assert_eq!(fs::read(&ram).unwrap(), [99]);
    fs::remove_file(&ram).unwrap();
    fs::create_dir(&state).unwrap();
    assert!(fail(&mut app).contains("Saving sleep state"));
    fs::remove_dir(&state).unwrap();
    for deep in [false, true] {
        let (selection, reply) = app.begin_durable_doze().expect("ready to sleep");
        assert_eq!(
            selection,
            format!(
                "pause-v1:{}",
                blake3::hash(rom.as_os_str().as_encoded_bytes())
            )
        );
        reply.recv_timeout(TIMEOUT).unwrap().unwrap();
        assert_eq!(
            slots.resume(files.battery_id().unwrap()).unwrap(),
            Some(vec![4])
        );
        assert_eq!(fs::read(&ram).unwrap(), [1]);
        if deep {
            app.deepen_doze()
                .unwrap()
                .recv_timeout(TIMEOUT)
                .unwrap()
                .unwrap();
            assert_eq!(
                slots.resume(files.battery_id().unwrap()).unwrap(),
                Some(vec![4])
            );
        }
        assert!(app.wake_doze(active));
        assert!(app.game().unwrap().menu_open());
        assert_eq!(slots.load(2).unwrap(), [7]);
    }
    let saved = fs::read(&state).unwrap();
    // Start actual playback, then sleep again. No shutdown has run yet.
    let game = app.game().unwrap();
    while game.screen().unwrap().control.status().is_some() {}
    game.menu_key(retroflux_frontend::pause::Key::Toggle);
    next(game, &wakes);
    assert!(game.running());
    let (selection, reply) = app.begin_durable_doze().unwrap();
    reply.recv_timeout(TIMEOUT).unwrap().unwrap();
    let steps = fs::read(&ram).unwrap()[0];
    assert!(steps > 1);
    assert_eq!(
        slots.resume(files.battery_id().unwrap()).unwrap(),
        Some(vec![steps.wrapping_add(3) % 16])
    );
    assert!(app.wake_doze(active));
    assert!(app.game().unwrap().menu_open());
    // Close directly from durable deep doze, without a wake or another frame.
    let (sleep_resume, reply) = app.begin_durable_doze().unwrap();
    assert_eq!(sleep_resume, selection);
    reply.recv_timeout(TIMEOUT).unwrap().unwrap();
    app.deepen_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap();
    assert_eq!(
        app.shutdown_with_resume(Ok(())).unwrap().unwrap(),
        format!("{sleep_resume}\n")
    );
    assert_eq!(slots.load(2).unwrap(), [7]);
    drop(app);

    // Only one core can be loaded at a time. Boot with the bytes copied
    // while asleep at frame one, not the newer files from clean shutdown.
    fs::write(&state, saved).unwrap();
    fs::write(&ram, [1]).unwrap();
    let mut app = card.application([]).unwrap();
    app.set_resolver(resolver);
    let plan = poll_resume(&mut app, format!("{selection}\n").as_bytes()).unwrap();
    let (wake, wakes) = mpsc::channel();
    app.start(plan.start_with_audio(
        |_| open(),
        move || wake.send(()).unwrap(),
        |_, _| unreachable!(),
    ));
    let game = app.game().unwrap();
    next(game, &wakes);
    assert!(game.menu_open() && !game.running());
    app.set_activity(active);
    let (_, reply) = app.begin_durable_doze().expect("sleep from cold Pause");
    reply.recv_timeout(TIMEOUT).unwrap().unwrap();
    app.deepen_doze()
        .unwrap()
        .recv_timeout(TIMEOUT)
        .unwrap()
        .unwrap();
    assert!(app.wake_doze(active));
    assert_eq!(
        slots.resume(files.battery_id().unwrap()).unwrap(),
        Some(vec![4])
    );
    assert_eq!(fs::read(&ram).unwrap(), [1]);
    app.shutdown(Ok(())).unwrap();
}

#[test]
fn cold_resume_uses_the_selected_game_and_never_primes_pulse() {
    use retroflux_frontend::{DeviceKey, DeviceResponse};
    use std::{fs, time::Instant};
    let (_guard, dir) = fixture();
    let (card, rom, resolver) = pulse_card(&dir.0);
    let boot = || {
        let mut app = card.application([]).unwrap();
        app.set_resolver(resolver.clone());
        app
    };
    let mut app = boot();
    let _wakes = launch_one_frame(&mut app, &resolver);
    let hint = app.shutdown_with_resume(Ok(())).unwrap().unwrap();
    assert!(hint.len() <= 1024 && !hint.contains("Pulse"));
    drop(app);
    // Identical contents under another selection are not a launch request.
    let renamed = rom.with_file_name("Elsewhere.pulse");
    fs::rename(&rom, &renamed).unwrap();
    let mut other = boot();
    assert!(poll_resume(&mut other, hint.as_bytes()).is_none());
    assert!(other.playable());
    assert!(other.shutdown_with_resume(Ok(())).unwrap().is_none());
    drop(other);
    fs::rename(&renamed, &rom).unwrap();
    let files = core_files(&card.saves, &rom, "retroflux_pulse");
    let content = ContentId::new(Some(std::io::Cursor::new(&[3][..]))).unwrap();
    let slots = files.states("Pulse", content).unwrap();
    let state = slots.path(StateSlots::RESUME);
    let ram = files.ram_path();
    let saved = fs::read(&state).unwrap();
    assert_eq!(fs::read(&ram).unwrap(), [1]);
    let restore = || {
        let mut app = boot();
        let plan = poll_resume(&mut app, hint.as_bytes()).expect("resume plan");
        let (wake, wakes) = mpsc::channel();
        let (opened, audio) = mpsc::channel();
        app.start(plan.start_with_audio(
            |_| open(),
            move || wake.send(()).unwrap(),
            move |_, _| {
                opened.send(()).unwrap();
                None
            },
        ));
        let game = app.game().unwrap();
        game.set_active(true);
        assert!(game.menu_open() && !game.running());
        wakes.recv_timeout(TIMEOUT).unwrap();
        (app, wakes, audio)
    };
    for play in [false, true] {
        let (mut app, wakes, audio) = restore();
        let (tx, panel) = mpsc::channel();
        app.set_live_brightness_provider(move |level| {
            tx.send(level).unwrap();
            Some((level.unwrap_or(4), 10))
        });
        let end = Instant::now() + TIMEOUT;
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        let game = app.game().unwrap();
        assert!(!game.pad(buttons(&[Button::A])));
        game.pad(Pad::default());
        game.set_active(false);
        game.set_active(true);
        let mut display = PulseDisplay::default();
        app.draw(&mut display, (640, 480), || {}).unwrap();
        assert!(display.column.is_none());
        assert_eq!(app.device_key(DeviceKey::Menu, true), DeviceResponse::None);
        assert_eq!(
            app.device_key(DeviceKey::VolumeDown, true),
            DeviceResponse::None
        );
        assert_eq!(
            app.device_key(DeviceKey::VolumeDown, false),
            DeviceResponse::Redraw
        );
        assert_eq!(app.device_key(DeviceKey::Menu, false), DeviceResponse::None);
        assert_eq!(panel.recv_timeout(TIMEOUT).unwrap(), None);
        assert_eq!(panel.recv_timeout(TIMEOUT).unwrap(), Some(3));
        app.draw(&mut display, (640, 480), || {}).unwrap();
        app.warn_low_battery(5, true);
        app.draw(&mut display, (640, 480), || {}).unwrap();
        assert!(display.column.is_none());
        let game = app.game().unwrap();
        assert!(game.menu_open() && !game.running() && !game.transitioning());
        assert!(audio.try_recv().is_err());
        if play {
            assert!(game.pad(buttons(&[Button::A])));
            assert!(game.running());
            audio.recv_timeout(TIMEOUT).unwrap();
            next(game, &wakes);
            assert!(app.shutdown_with_resume(Err("host failed".into())).is_err());
            // Pulse increments RAM on every retro_run, even a hidden priming
            // step, but only serializes its column. The two must stay in sync.
            let steps = fs::read(&ram).unwrap()[0];
            assert_eq!(
                slots.load(StateSlots::RESUME).unwrap()[0],
                (steps.wrapping_add(3)) % 16
            );
        } else {
            assert_eq!(app.shutdown_with_resume(Ok(())).unwrap().unwrap(), hint);
            assert_eq!(fs::read(&state).unwrap(), saved);
            assert_eq!(fs::read(&ram).unwrap(), [1]);
        }
    }
    for mode in ["missing", "stale", "rejected"] {
        match mode {
            "missing" => fs::remove_file(&state).unwrap(),
            "stale" => {
                fs::write(&state, &saved).unwrap();
                fs::write(&ram, [7]).unwrap();
            }
            _ => slots
                .save_resume(&[255], files.battery_id().unwrap())
                .unwrap(),
        }
        let before = (fs::read(&state).ok(), fs::read(&ram).unwrap());
        let (mut app, _wakes, audio) = restore();
        assert!(app.game().unwrap().finished());
        app.finished(Some(&mut PulseDisplay::default()));
        assert!(app.playable() && audio.try_recv().is_err());
        assert!(app.shutdown_with_resume(Ok(())).unwrap().is_none());
        assert_eq!((fs::read(&state).ok(), fs::read(&ram).unwrap()), before);
    }
}

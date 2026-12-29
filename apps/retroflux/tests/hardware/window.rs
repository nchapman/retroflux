//! One real window and one shared playback worker per process. Never take a
//! core path from the environment: use only the local Pulse or C test build.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use retroflux_frontend::Control;
#[cfg(target_os = "linux")]
use retroflux_frontend::playback::NativeDisplay;
use retroflux_frontend::playback::{Game, Resources};
use retroflux_frontend::{Backend, Launch, Platform, WgpuDisplay};
use retroflux_libretro::{HardwareApi, LibretroCore};
use retroflux_video::{PassSize, Presenter, Scale, ShaderPass};
use winit::event_loop::EventLoop;
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::window::Window;

#[cfg(target_os = "linux")]
#[path = "../../src/launcher/wayland.rs"]
mod wayland;

pub const SCANLINES: &str = include_str!("../../../../examples/shaders/scanlines.wgsl");
const CONTENT: &[u8] = &[7]; // Pulse accepts one initial column in 0..16.
const CHILD: &str = "RETROFLUX_TEST_WINDOW_CASE";
static REPORT: OnceLock<String> = OnceLock::new();

pub fn pulse() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_retroflux")).with_file_name(format!(
        "libretroflux_pulse_libretro{}",
        std::env::consts::DLL_SUFFIX
    ))
}

pub fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Bound driver calls and worker teardown too, not just waits between draws.
pub fn isolated(test: &str, case: &str, run: impl FnOnce()) {
    if is_child() {
        if std::env::var(CHILD).as_deref() == Ok(case) {
            run();
            println!("Passed: {case}");
        }
        return;
    }
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = Command::new("timeout");
        command.args(["-k", "5s", "30s"]).env_remove("DISPLAY");
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("python3");
        command.args([
            "-I",
            "-c",
            "import subprocess, sys; sys.exit(subprocess.run(sys.argv[1:], timeout=30).returncode)",
        ]);
        command
    };
    let output = command
        .arg(std::env::current_exe().unwrap())
        .args([test, "--ignored", "--exact", "--nocapture"])
        .env(CHILD, case)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success()
            && stdout.contains(&format!("Passed: {case}"))
            && (test != "compiled_pulse_linux_gles" || stderr.contains("Pulse GLES 2.0: actual")),
        "{case} ({}): {stdout}{stderr}",
        output.status
    );
    if matches!(test, "vulkan_readback_baseline" | "vulkan_metal") {
        assert!(
            stderr.contains("GPU command executed (sync index ")
                && stderr.contains("180 frames after 30 warmup:")
                && stderr.contains("bytes peak process RSS"),
            "missing Vulkan benchmark evidence for {case}: {stderr}"
        );
    }
    println!("{case}: {stdout}{stderr}");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    #[cfg(target_os = "macos")]
    Auto,
    Cpu,
    Gpu,
    #[cfg(target_os = "linux")]
    Fallback,
    #[cfg(target_os = "linux")]
    Native,
}

// The observer only exposes Display. Match whole fields, including the actual
// worker output count: a repeated, software or mixed-transfer run cannot pass.
fn verified_frames(report: &str, vulkan: bool, cpu: bool) -> Option<usize> {
    let mut lines = report.lines().map(str::trim);
    let frames: usize = lines
        .clone()
        .find_map(|line| line.strip_prefix("Output: "))?
        .split_once(" frames, 0 repeats, ")?
        .0
        .parse()
        .ok()?;
    let interface = lines
        .clone()
        .find(|line| line.starts_with("GET_HW_RENDER_INTERFACE "));
    let transfer = if cpu {
        format!("Transfer: 0 GPU frames, {frames} readbacks,")
    } else {
        format!("Transfer: {frames} GPU frames, 0 readbacks,")
    };
    (frames >= 30
        && lines
            .clone()
            .any(|line| line == "SET_HW_RENDER (0xe): true=1 false=0")
        && interface == vulkan.then_some("GET_HW_RENDER_INTERFACE (0x10029): true=1 false=0")
        && lines.any(|line| line.starts_with(&transfer)))
    .then_some(frames)
}

#[cfg(target_os = "linux")]
#[test]
fn reject_software_wrong_api_and_partial_transfer() {
    let gl = "SET_HW_RENDER (0xe): true=1 false=0\nOutput: 37 frames, 0 repeats, 0 stereo samples\nTransfer: 37 GPU frames, 0 readbacks,";
    let vk = format!("{gl}\nGET_HW_RENDER_INTERFACE (0x10029): true=1 false=0");
    assert_eq!(verified_frames(gl, false, false), Some(37));
    assert_eq!(verified_frames(&vk, true, false), Some(37));
    assert_eq!(verified_frames(&vk, false, false), None);
    assert_eq!(verified_frames(gl, true, false), None);
    assert_eq!(verified_frames(gl, false, true), None);
    let cpu = gl.replace("37 GPU frames, 0 readbacks", "0 GPU frames, 37 readbacks");
    assert_eq!(verified_frames(&cpu, false, true), Some(37));
    assert_eq!(verified_frames(&cpu, false, false), None);
    for bad in [
        gl.replace("SET_HW_RENDER", "OTHER"),
        gl.replace("37 GPU", "36 GPU"),
        gl.replace("0 repeats", "1 repeats"),
        gl.replace("37", "29"),
    ] {
        assert_eq!(verified_frames(&bad, false, false), None);
    }
}

#[cfg(target_os = "linux")]
type GlProbe = mpsc::Sender<mpsc::Sender<(u32, u32, Vec<u8>)>>;

#[cfg(target_os = "linux")]
fn check_composition((width, height, rgba): (u32, u32, Vec<u8>), size: (u32, u32)) {
    assert_eq!((width, height), size);
    let pixels = rgba.as_chunks::<4>().0;
    // The middle of the right edge is transparent in Clean's pause shade.
    // Our 4:3 fixture fills this surface. Without the last pass it's blue.
    let sample = (height / 2 * width + width * 95 / 100) as usize;
    assert_eq!(pixels[sample][..3], [0; 3], "missing black viewport pass");
    let mint = pixels.iter().filter(|p| p[..3] == [105, 238, 209]).count();
    assert!(
        mint > 100,
        "missing Clean pause highlight: {mint} mint pixels"
    );
}

struct Host {
    events: EventLoop<()>,
    window: Arc<Window>,
    deadline: Instant,
    wakes: mpsc::Receiver<()>,
}

impl Host {
    #[allow(deprecated, reason = "synchronous test window on the event loop owner")]
    fn new(wakes: mpsc::Receiver<()>) -> Self {
        let mut builder = EventLoop::builder();
        #[cfg(target_os = "linux")]
        {
            use winit::platform::wayland::EventLoopBuilderExtWayland;
            builder.with_wayland().with_any_thread(true);
        }
        let events = builder.build().unwrap();
        let window = Arc::new(
            events
                .create_window(
                    Window::default_attributes()
                        .with_inner_size(winit::dpi::LogicalSize::new(640, 480)),
                )
                .unwrap(),
        );
        Self {
            events,
            window,
            deadline: Instant::now() + Duration::from_secs(20),
            wakes,
        }
    }

    #[allow(
        deprecated,
        reason = "dispatch OS events during the bounded synchronous test"
    )]
    fn poll(&mut self, game: &Game) -> bool {
        assert!(
            Instant::now() < self.deadline,
            "window timed out waiting for playback"
        );
        assert!(!game.finished(), "worker ended early: {:?}", REPORT.get());
        // Native presentation only wakes on startup/status. Keep dispatching
        // Wayland events without depending on a notification per core frame.
        let signaled = self.wakes.recv_timeout(Duration::from_millis(5)).is_ok();
        self.events.pump_events(Some(Duration::ZERO), |_, _| {});
        signaled
    }

    #[cfg(target_os = "linux")]
    fn wait_paused(&mut self, game: &mut Game) {
        loop {
            self.poll(game);
            while let Some(status) = game.screen().unwrap().control.status() {
                if status.settings.is_some() && status.indicator == Some("Paused") {
                    return;
                }
            }
        }
    }

    fn wgpu(&mut self, game: &mut Game, display: &mut WgpuDisplay, minimum: usize) {
        loop {
            if !self.poll(game) {
                continue;
            }
            let draw = game
                .screen()
                .unwrap()
                .draw(display, self.window.inner_size().into(), || {
                    self.window.pre_present_notify()
                })
                .unwrap();
            if draw
                .presented
                .is_some_and(|timing| timing.sequence >= minimum as u64)
            {
                return;
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn native(
        &mut self,
        game: &mut Game,
        mut display: NativeDisplay,
        minimum: usize,
        pause: bool,
        probe: GlProbe,
    ) {
        use retroflux_frontend::{Command, pause::Key};
        while display.active().is_none() {
            self.poll(game);
        }
        assert_eq!(display.active(), Some(true), "native startup fell back");
        while display.draws() == 0 {
            self.poll(game);
        }
        let size = self.window.inner_size().into();
        game.screen()
            .unwrap()
            .draw(&mut display, size, || {})
            .unwrap();
        game.redraw_native();
        // The redraw itself can count as one presentation, not a core step.
        while display.draws() <= minimum {
            self.poll(game);
        }
        if pause {
            // RetroArch 69a4f0e runloop.c:7323 and gfx/video_driver.c:2836-2857
            // redraw cached video without running the core. Bracket our real
            // menu redraw with saves so a hidden extra step cannot pass.
            game.menu_key(Key::Toggle);
            assert!(game.menu_open());
            self.wait_paused(game);
            game.screen().unwrap().control.command(Command::Save);
            self.wait_paused(game);
            for resize in [false, true] {
                let size = if resize {
                    self.window
                        .request_inner_size(winit::dpi::LogicalSize::new(800, 600))
                        .expect("synchronous Wayland resize")
                        .into()
                } else {
                    size
                };
                let before = display.draws();
                game.screen()
                    .unwrap()
                    .draw(&mut display, size, || {})
                    .unwrap();
                let (reply, image) = mpsc::channel();
                probe.send(reply).unwrap();
                game.redraw_native();
                while display.draws() == before {
                    self.poll(game);
                }
                check_composition(image.try_recv().unwrap(), size);
            }
            let control = &mut game.screen().unwrap().control;
            control.command(Command::Slot(true));
            control.command(Command::Save);
            // Even a refused change can leave a tray open. The fixture refuses
            // every selection; a subsequent save must not reuse the old image.
            control.command(Command::ChangeDisc(0));
            control.command(Command::Slot(true));
            control.command(Command::Save);
        }
        println!("Native presentations: {}", display.draws());
    }
}

pub enum Effects {
    Wgsl(Vec<String>),
    #[cfg(target_os = "macos")]
    Preset(PathBuf),
}

pub fn play(
    core: PathBuf,
    api: HardwareApi,
    mode: Mode,
    #[cfg(target_os = "linux")] effects: Vec<String>,
    #[cfg(target_os = "macos")] effects: Effects,
    minimum: usize,
    pause: bool,
) {
    let work = tempfile::tempdir().unwrap();
    let system = retroflux_library::System::new(work.path().into(), work.path().into());
    let content = work.path().join("Demo.pulse");
    std::fs::write(&content, CONTENT).unwrap();
    let launch = Launch {
        game: retroflux_library::Game::new(content, system.into()),
        platform: Platform::Desktop,
        fresh: true,
        adopt: false,
    };
    let resources = Resources::from(work.path());
    let (wake, wakes) = mpsc::sync_channel(1);
    let mut host = Host::new(wakes);
    #[cfg(target_os = "linux")]
    let dedicated = (mode == Mode::Native).then(|| host.window.clone());
    #[cfg(target_os = "linux")]
    let (probe, requests) = mpsc::channel();
    let start = |resources: Resources| {
        let mut game = Game::start_libretro_with_audio(
            launch,
            resources,
            move || {
                #[allow(unsafe_code)]
                // SAFETY: Only this checkout's synchronous Pulse export or the
                // locally compiled GL or Vulkan benchmark fixture enters this process.
                let mut core = unsafe { LibretroCore::open(core) }.map_err(|e| e.to_string())?;
                core.set_hardware_api(api);
                core.on_compatibility_report(|report| REPORT.set(report.to_string()).unwrap());
                #[cfg(target_os = "linux")]
                if let Some(window) = dedicated {
                    #[allow(unsafe_code)]
                    // SAFETY: The Native branch never creates a WGPU presenter;
                    // the window stays dedicated through worker teardown.
                    unsafe {
                        core.request_native_window(move || {
                            let mut target = wayland::native_window(window).unwrap();
                            if pause {
                                target.probe_gl(requests);
                            }
                            Some(target)
                        })
                    };
                }
                #[cfg(target_os = "linux")]
                if mode == Mode::Fallback {
                    #[allow(unsafe_code)]
                    // SAFETY: Refuse the window to force offscreen negotiation.
                    unsafe {
                        core.request_native_window(|| None)
                    };
                }
                Ok(core)
            },
            move || {
                let _ = wake.try_send(());
            },
            |_, _| None,
        )
        .unwrap();
        game.set_active(true);
        game
    };
    // Keep the presenter alive through worker teardown, as the launcher does.
    // Dropping wgpu first can terminate the EGL display used for GL readback.
    let mut presenter;
    let game = match mode {
        #[cfg(target_os = "linux")]
        Mode::Native => {
            let display = NativeDisplay::new(effects);
            let mut game = start(resources.with_native(&display));
            host.native(&mut game, display, minimum, pause, probe);
            game
        }
        #[cfg(target_os = "linux")]
        Mode::Fallback => {
            let display = NativeDisplay::new(Vec::new());
            let (send, receive) = mpsc::channel();
            let mut game = start(resources.with_native(&display).with_gpu_fallback(move || {
                let (reply, context) = mpsc::channel();
                send.send(reply).unwrap();
                context
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|e| e.to_string())
            }));
            let reply = receive.recv_timeout(Duration::from_secs(5)).unwrap();
            let video = Presenter::new(host.window.clone(), Scale::Fit).unwrap();
            reply.send(video.gpu_context()).unwrap();
            presenter = WgpuDisplay::new(video);
            host.wgpu(&mut game, &mut presenter, minimum);
            assert_eq!(display.active(), Some(false));
            game
        }
        _ => {
            let mut video = Presenter::new(host.window.clone(), Scale::Fit).unwrap();
            #[cfg(target_os = "linux")]
            let effects = Effects::Wgsl(effects);
            match effects {
                Effects::Wgsl(sources) => {
                    let passes = sources
                        .iter()
                        .map(|wgsl| ShaderPass {
                            size: PassSize::Viewport,
                            wgsl,
                        })
                        .collect::<Vec<_>>();
                    video.set_shader_passes(&passes).unwrap();
                }
                #[cfg(target_os = "macos")]
                Effects::Preset(path) => {
                    video.set_shader_preset(&path).unwrap();
                }
            };
            let resources = match mode {
                #[cfg(target_os = "macos")]
                Mode::Auto => resources.with_gpu(video.gpu_context()),
                Mode::Gpu => resources.require_gpu(video.gpu_context()),
                _ => resources,
            };
            let mut game = start(resources);
            presenter = WgpuDisplay::new(video);
            host.wgpu(&mut game, &mut presenter, minimum);
            game
        }
    };
    game.finish().unwrap();
    let report = REPORT
        .get()
        .expect("no compatibility report after teardown");
    let vulkan =
        api == HardwareApi::Vulkan || (cfg!(target_os = "macos") && api == HardwareApi::Auto);
    let frames = verified_frames(report, vulkan, mode == Mode::Cpu)
        .unwrap_or_else(|| panic!("wrong API or frame transfer: {report}"));
    assert!(frames >= minimum, "incomplete run: {report}");
    println!("{report}");
    if pause {
        check_preview(work.path(), frames);
    }
}

fn check_preview(root: &Path, frames: usize) {
    use retroflux_frontend::preview::Preview;
    // The library folder of this one-game system is the root itself.
    let system = retroflux_library::System::new(root.into(), root.into()).id;
    let content = retroflux_runtime::ContentId::new(Some(std::io::Cursor::new(CONTENT))).unwrap();
    let slots = retroflux_runtime::SaveFolders::within(root)
        .game(Some(&system), "Demo".as_ref(), "GL benchmark")
        .unwrap()
        .states("GL benchmark", content)
        .unwrap();
    let saved = slots.load(1).unwrap();
    assert_eq!(slots.load(2).unwrap(), saved);
    assert!(slots.preview(2).unwrap().is_none(), "stale disc preview");
    assert_eq!(
        slots.load(0).unwrap(),
        saved,
        "paused redraw advanced the core"
    );
    assert_eq!(
        u32::from_ne_bytes(saved.try_into().unwrap()) as usize,
        frames
    );
    let Preview::Image(64, 48, rgba) = Preview::read(&slots, 1) else {
        panic!("missing unfiltered save preview");
    };
    // hardware-bench.c serializes the NEXT frame. The last moving amber bar
    // must be above blue, without the black final pass or menu pixels.
    let left = ((frames - 1) * 4) % (64 - 32);
    for (index, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let bar = index / 64 < 24 && (left..left + 32).contains(&(index % 64));
        if bar {
            assert_eq!((pixel[0], pixel[2]), (255, 0), "bar pixel {index}");
        } else {
            assert_eq!(pixel[2], 102, "background pixel {index}");
        }
    }
}

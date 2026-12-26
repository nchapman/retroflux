//! Paired with tools/software-bench.c. Measure complete steps, not queue submission.
use super::*;
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Host, InputSource, Session, Step, StereoSample,
};
use retroflux_libretro::{Directories, LibretroCore};

struct NoAudio;
impl AudioSink for NoAudio {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

struct NoInput;
impl InputSource for NoInput {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}

#[derive(Default)]
struct Mode(Option<Geometry>);
impl AvSink for Mode {
    fn configure(&mut self, info: AvInfo) -> bool {
        self.0 = Some(info.geometry);
        info.is_valid()
    }
}

#[test]
#[ignore = "requires GLES and the trusted software-bench fixture; see docs/hardware-bench.md"]
fn software_core_to_gles() -> AppResult<()> {
    let path = std::env::var_os("RF_BENCH_CORE")
        .ok_or("set RF_BENCH_CORE to the trusted software benchmark fixture")?;
    let size = match std::env::var("RF_BENCH_WIDTH")?.as_str() {
        "640" => (640, 480),
        "1280" => (1280, 720),
        "1920" => (1920, 1080),
        _ => return Err("expected RF_BENCH_WIDTH=640, 1280 or 1920".into()),
    };
    let mut screen = Screen::with_size(Device::Brick, false, size)?;
    screen.set_scanlines(std::env::var_os("RF_BENCH_SCANLINES").is_some())?;
    let (mut tx, mut rx) = retroflux_video::frame_channel();
    rx.prefer_rgb565();
    let mut av = Mode::default();
    let dir = tempfile::tempdir()?;
    let dirs = Directories {
        system: dir.path().join("system"),
        save: dir.path().join("save"),
    };
    let repeats = std::env::var_os("RF_BENCH_REPEATS").is_some();
    let (mut audio, mut input) = (NoAudio, NoInput);
    // SAFETY: This opt-in benchmark accepts only our locally built fixture.
    // It is the only session, and all calls and teardown run on this thread.
    let core = unsafe { LibretroCore::open(path)? };
    let mut session = core.start(
        &mut Host {
            video: &mut tx,
            audio: &mut audio,
            input: &mut input,
            av: &mut av,
        },
        None,
        dirs,
    )?;
    // Entry to retro_run 210 closes the 180 intervals starting at entry 30.
    for index in 0..211 {
        assert_eq!(
            session.step(&mut Host {
                video: &mut tx,
                audio: &mut audio,
                input: &mut input,
                av: &mut av
            })?,
            Step::Continue
        );
        let fresh = tx.publish(av.0.ok_or("no AV mode")?)?;
        assert_eq!(fresh, index % 2 == 0 || !repeats);
        let (video, geometry) = rx.latest().ok_or("missing frame")?;
        screen.begin();
        screen.video(size, video, geometry)?;
        // SAFETY: This thread owns the current context. Match the reference fence.
        unsafe { screen.gl.finish() };
    }
    assert_eq!(tx.presentations(), 211);
    if let Some(output) = std::env::var_os("RF_BENCH_RGBA") {
        let mut pixels = vec![0; (size.0 * size.1 * 4) as usize];
        // SAFETY: The current default framebuffer has this exact size, the
        // output has room for every RGBA8 row. Read once, outside the timer.
        unsafe {
            screen.gl.read_pixels(
                0,
                0,
                size.0 as i32,
                size.1 as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            assert_eq!(screen.gl.get_error(), glow::NO_ERROR);
        }
        std::fs::write(output, pixels)?;
    }
    session.close(&mut Host {
        video: &mut tx,
        audio: &mut audio,
        input: &mut input,
        av: &mut av,
    })?;
    Ok(())
}

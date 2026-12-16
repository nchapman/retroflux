use retroflux_pulse::{Pulse, REVERSE};
use retroflux_sdk::{Content, CoreError, Emulator};
use retroflux_test_host::TestHost;

fn main() -> Result<(), CoreError> {
    let mut host = TestHost::<Pulse>::load(Content::None)?;
    host.run_frames(59)?;
    host.input.push([((0, REVERSE), 1)].into());
    host.run_frames(1)?;

    let frame = host.video.last_frame().ok_or("missing video frame")?;
    println!(
        "{}: {} frames, {}x{} {:?}, {} stereo samples",
        Pulse::INFO.name,
        host.video.presentations(),
        frame.width,
        frame.height,
        frame.format,
        host.audio.samples().len()
    );
    Ok(())
}

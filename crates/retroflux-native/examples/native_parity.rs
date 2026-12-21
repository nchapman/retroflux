//! Private, one-route worker for tools/native_parity.py. Only run trusted builds.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use retroflux_compare::capture::Capture;
use retroflux_compare::{Channel, difference};
use retroflux_core::{AvInfo, AvSink, Host, Session, Step};
use retroflux_libretro::{Directories, LibretroCore, read_zip_member};
use retroflux_recording::{Frame, Replay, content_id};
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, CoreError>;

fn text<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key]
        .as_str()
        .ok_or_else(|| format!("missing {key}").into())
}

fn firmware(request: &Value, system: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut remaining = retroflux_sdk::MAX_FIRMWARE_BYTES as u64;
    fs::create_dir(system)?;
    for (name, pin) in request["firmware"]
        .as_object()
        .ok_or("missing firmware map")?
    {
        let path = Path::new(text(pin, "path")?);
        let size = pin["size"].as_u64().ok_or("missing firmware size")?;
        if !retroflux_sdk::valid_firmware_name(name)
            || !path.is_file()
            || !(1..=remaining).contains(&size)
            || path.metadata()?.len() != size
        {
            return Err("invalid firmware".into());
        }
        let bytes = fs::read(path)?;
        if blake3::hash(&bytes).to_string() != text(pin, "blake3")? {
            return Err("firmware differs from plan".into());
        }
        remaining -= size;
        fs::write(system.join(name), &bytes)?;
        files.insert(name.clone(), bytes);
    }
    Ok(files)
}

// retroflux-psx 8f711b9 libretro/src/lib.rs advertises a fixed viewport.
// Compare that contract on AV only; the video sink still checks every raster.
fn viewport(mut info: AvInfo, psx: bool) -> AvInfo {
    if psx {
        info.geometry.width = 320;
        info.geometry.height = 240;
    }
    info
}

struct Viewport<'a>(&'a mut dyn AvSink, bool);
impl AvSink for Viewport<'_> {
    fn configure(&mut self, info: AvInfo) -> bool {
        self.0.configure(viewport(info, self.1))
    }
}

fn step<S: Session>(
    session: &mut S,
    capture: &mut Capture,
    mut input: Frame,
    psx: bool,
) -> Result<Duration>
where
    S::Error: Into<CoreError>,
{
    capture.begin();
    let raw = capture.host(&mut input);
    let mut host = Host {
        av: &mut Viewport(raw.av, psx),
        ..raw
    };
    let start = Instant::now();
    let outcome = session.step(&mut host).map_err(Into::into)?;
    let elapsed = start.elapsed();
    if outcome != Step::Continue {
        return Err("unexpected shutdown".into());
    }
    Ok(elapsed)
}

// Same normalized channels as Parity::step, with independent per-side clocks.
fn compare(left: &mut Capture, right: &mut Capture, frame: u64) -> Result<(bool, usize)> {
    let a = left.finish()?;
    let b = right.finish()?;
    for (channel, x, y) in [
        (Channel::Video, a.video, b.video),
        (Channel::Audio, a.audio, b.audio),
        (
            Channel::Av,
            a.av.ok_or("missing native AV")?,
            b.av.ok_or("missing export AV")?,
        ),
    ] {
        if let Some(diff) = difference(channel, x, y) {
            return Err(format!(
                "frame {frame} {channel:?} (native vs export): {}",
                diff.detail
            )
            .into());
        }
    }
    Ok((!a.video.is_empty(), a.audio.len() / 4))
}

fn run<E: Emulator>(request: &Value, library: &Path) -> Result<Value> {
    let tmp = tempfile::tempdir()?;
    let dirs = Directories {
        system: tmp.path().join("system"),
        save: tmp.path().join("save"),
    };
    let files = firmware(request, &dirs.system)?;
    let firmware: Vec<_> = files
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let options: BTreeMap<String, String> = serde_json::from_value(request["options"].clone())?;
    let choices: Vec<_> = options
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let path = Path::new(text(request, "content")?);
    if !path.is_file() {
        return Err("missing content".into());
    }
    let mut replay = Replay::open(Path::new(text(request, "recording")?))?;
    replay.check_controllers(
        request["single_pad"]
            .as_bool()
            .ok_or("missing controller layout")?,
    )?;
    if replay.frames == 0
        || Some(replay.frames) != request["frames"].as_u64()
        || blake3::Hash::from(replay.checksum).to_string() != text(request, "recording_checksum")?
    {
        return Err("recording differs from lock".into());
    }
    let verify = |id: [u8; 32]| -> Result<()> {
        if blake3::Hash::from(id).to_string() != text(request, "content_id")? {
            return Err("content differs from lock".into());
        }
        replay.check_content(id)?;
        Ok(())
    };
    let psx = text(request, "project")? == "retroflux-psx";
    let mut native = if E::NEED_FULLPATH {
        verify(content_id(Some(File::open(path)?))?)?;
        NativeSession::<E>::load_path(path, &choices, &firmware)?
    } else {
        let bytes = if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            let extensions = E::INFO
                .extensions
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>();
            read_zip_member(path, &extensions)?.1
        } else {
            if path.metadata()?.len() > 256 * 1024 * 1024 {
                return Err("content too large".into());
            }
            fs::read(path)?
        };
        verify(content_id(Some(bytes.as_slice()))?)?;
        NativeSession::<E>::load_with_firmware(Content::Bytes(&bytes), &choices, &firmware)?
    };
    let mut left = Capture::default();
    let mut right = Capture::default();
    let mut neutral = Frame::default();
    if !native.av_info().is_valid()
        || !left
            .host(&mut neutral)
            .av
            .configure(viewport(native.av_info(), psx))
    {
        return Err("invalid AV".into());
    }
    #[allow(unsafe_code)]
    // SAFETY: The operator explicitly selects a trusted, synchronous Retroflux
    // export satisfying LibretroCore::open's ABI contract. One load per process.
    let core = unsafe { LibretroCore::open(library) }?;
    let info = core.system_info()?;
    if info.name != E::INFO.name
        || info.version != E::INFO.version
        || info.need_fullpath != E::NEED_FULLPATH
        || info.extensions != E::INFO.extensions
    {
        return Err("export metadata differs from native core".into());
    }
    let mut export = core.start_with_options(
        &mut right.host(&mut neutral),
        Some(path),
        dirs,
        options.clone(),
    )?;
    if replay.single_pad {
        export.set_single_pad(&mut right.host(&mut neutral))?;
    }
    export.validate_options(&options)?;
    for setting in E::OPTIONS {
        let expected = options
            .get(setting.key)
            .map_or(setting.default, String::as_str);
        if !export
            .options()
            .iter()
            .any(|o| o.key == setting.key && o.value == expected)
        {
            return Err("export startup options differ".into());
        }
    }
    compare(&mut left, &mut right, 0)?;
    let mut native_time = Duration::ZERO;
    let mut export_time = Duration::ZERO;
    let mut video_steps = 0u64;
    let mut samples = 0usize;
    for frame in 1..=replay.frames {
        let input = Frame(replay.read_frame()?);
        native_time += step(&mut native, &mut left, input, psx)
            .map_err(|e| format!("native frame {frame}: {e}"))?;
        export_time += step(&mut export, &mut right, input, false)
            .map_err(|e| format!("export frame {frame}: {e}"))?;
        let (video, audio) = compare(&mut left, &mut right, frame)?;
        video_steps += u64::from(video);
        samples += audio;
    }
    export.close(&mut right.host(&mut neutral))?;
    Ok(
        json!({"frames": replay.frames, "video_steps": video_steps, "stereo_samples": samples,
        "native_ns":native_time.as_nanos(), "export_ns":export_time.as_nanos()}),
    )
}

fn main() -> Result<()> {
    let library = std::env::args_os()
        .nth(1)
        .ok_or("expected trusted export path")?;
    let library = Path::new(&library);
    let request: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let report = match text(&request, "project")? {
        #[cfg(feature = "gb")]
        "retroflux-gb" => run::<retroflux_gb::GameBoy>(&request, library),
        #[cfg(feature = "gba")]
        "retroflux-gba" => run::<native_retroflux_gba::Core>(&request, library),
        #[cfg(feature = "nes")]
        "retroflux-nes" => run::<native_retroflux_nes::Core>(&request, library),
        #[cfg(feature = "snes")]
        "retroflux-snes" => run::<native_retroflux_snes::Core>(&request, library),
        #[cfg(feature = "sega")]
        "retroflux-genesis" => run::<native_retroflux_genesis::Core>(&request, library),
        #[cfg(feature = "playstation")]
        "retroflux-psx" => run::<native_retroflux_psx::Core>(&request, library),
        "retroflux-pulse" => run::<retroflux_pulse::Pulse>(&request, library),
        _ => Err("project not enabled in this build".into()),
    }?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::{AvInfo, Geometry, PixelFormat, StereoSample, VideoFrame};

    fn capture(fps: f64) -> Capture {
        let mut capture = Capture::default();
        assert!(capture.host(&mut Frame::default()).av.configure(AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None
            },
            frames_per_second: fps,
            sample_rate_hz: 48000.0,
        }));
        capture
    }

    #[test]
    fn psx_export_uses_a_fixed_viewport_but_preserves_aspect_and_timing() {
        let raster = AvInfo {
            geometry: Geometry {
                width: 256,
                height: 480,
                aspect_ratio: Some(1.2),
            },
            frames_per_second: 59.94,
            sample_rate_hz: 44100.0,
        };
        let mut expected = raster;
        expected.geometry.width = 320;
        expected.geometry.height = 240;
        assert_eq!(viewport(raster, true), expected);
        assert_eq!(viewport(raster, false), raster);
    }

    #[test]
    fn identifies_load_and_step_differences() {
        let mut left = capture(60.0);
        assert!(
            compare(&mut left, &mut capture(50.0), 0)
                .unwrap_err()
                .to_string()
                .contains("frame 0 Av")
        );
        let mut right = capture(60.0);
        assert_eq!(compare(&mut left, &mut right, 0).unwrap(), (false, 0));
        assert_eq!(
            right
                .host(&mut Frame::default())
                .audio
                .write_samples(&[StereoSample { left: 1, right: -1 }]),
            1
        );
        assert!(
            compare(&mut left, &mut right, 1)
                .unwrap_err()
                .to_string()
                .contains("frame 1 Audio")
        );
        right.begin();
        right
            .host(&mut Frame::default())
            .video
            .submit_frame(VideoFrame {
                data: &[0, 0],
                width: 1,
                height: 1,
                pitch: 2,
                format: PixelFormat::Rgb565,
            });
        assert!(
            compare(&mut left, &mut right, 2)
                .unwrap_err()
                .to_string()
                .contains("frame 2 Video")
        );
    }

    #[test]
    fn pinned_firmware_uses_identical_bytes_and_rejects_drift() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"ok").unwrap();
        let request = json!({"firmware":{"boot.bin":{"path":path,"size":2,"blake3":blake3::hash(b"ok").to_string()}}});
        let system = dir.path().join("system");
        let files = firmware(&request, &system).unwrap();
        assert_eq!(
            files["boot.bin"],
            fs::read(system.join("boot.bin")).unwrap()
        );
        fs::write(path, b"no").unwrap();
        assert!(firmware(&request, &dir.path().join("other")).is_err());
    }
}

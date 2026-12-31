#[path = "../../../tests/support/discs.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use fixture::Changer;
use retroflux_core::{AudioSink, AvSink, Host, InputSource, VideoFrame, VideoSink};
use retroflux_sdk::{AvInfo, Content, Control, Load, NativeSession, Step, StereoSample};

type Player = NativeSession<Changer<false, true>>;
struct Sink;
impl AvSink for Sink {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }
}
impl VideoSink for Sink {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {}
}
impl AudioSink for Sink {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}
impl InputSource for Sink {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}
fn step(player: &mut Player) -> Step {
    player
        .step(&mut Host {
            av: &mut Sink,
            video: &mut Sink,
            audio: &mut Sink,
            input: &mut Sink,
        })
        .unwrap()
}

#[test]
fn initial_selection_is_checked_before_the_first_frame_only() {
    let mut s = Player::load(Content::None).unwrap();
    assert!(s.set_initial_disc(1, "").is_err());
    for (i, path, expected) in [
        (1, "two.bin", 1),
        (1, "stale.bin", 0),
        (u32::MAX, "two.bin", 0),
        (1, "two.bin", 1),
    ] {
        s.set_initial_disc(i, path).unwrap();
        assert_eq!(s.disc_drive().unwrap().selected(), Some(expected));
    }
    assert_eq!(step(&mut s), Step::Continue);
    assert_eq!(s.battery()[0].get(), 1);
    assert!(s.set_initial_disc(0, "one.bin").is_err());
    s.reset().unwrap();
    assert!(s.set_initial_disc(0, "one.bin").is_err());
}

#[test]
fn a_restore_before_the_first_step_ends_initial_selection() {
    let mut s = NativeSession::<Changer<false>>::load(Content::None).unwrap();
    assert!(s.unserialize(&[]).is_err());
    s.set_initial_disc(1, "two.bin").unwrap();
    s.set_disc_ejected(true).unwrap();
    let mut state = [0; 2];
    s.serialize(&mut state).unwrap();

    let mut resumed = NativeSession::<Changer<false>>::load(Content::None).unwrap();
    resumed.unserialize(&state).unwrap();
    assert!(resumed.set_initial_disc(0, "one.bin").is_err());
    let drive = resumed.disc_drive().unwrap();
    assert!(drive.ejected());
    assert_eq!(drive.selected(), Some(1));
}

#[test]
fn open_selection_empty_and_playlist_are_independent() {
    let mut s = Player::load(Content::None).unwrap();
    assert!(s.supports_disc_edits());
    assert!(s.select_disc(Some(0)).is_err());
    assert!(s.remove_disc(0).is_err());
    assert!(s.replace_disc(0, b"bad", None).is_err());
    assert_eq!(s.add_disc().unwrap(), 2);
    assert_eq!(s.disc_drive().unwrap().count(), 3);
    s.set_disc_ejected(true).unwrap();
    s.set_disc_ejected(true).unwrap();
    s.select_disc(Some(0)).unwrap();
    assert!(s.select_disc(Some(2)).is_err());
    assert!(s.select_disc(Some(3)).is_err());
    assert!(s.remove_disc(3).is_err());
    assert!(s.replace_disc(2, &[], Some("third.bin")).is_err());
    assert!(s.select_disc(Some(2)).is_err());
    assert!(s.replace_disc(2, &[255], None).is_err());
    assert!(s.disc_drive().unwrap().image(2).is_none());
    s.replace_disc(2, b"busy", Some("third.bin")).unwrap();
    s.select_disc(Some(2)).unwrap();
    assert!(s.set_disc_ejected(false).is_err());
    assert!(s.disc_drive().unwrap().ejected());
    s.remove_disc(0).unwrap();
    let d = s.disc_drive().unwrap();
    assert_eq!(d.selected(), Some(1));
    assert_eq!(d.image(1).unwrap().path, Some("third.bin"));
    s.select_disc(None).unwrap();
    s.set_disc_ejected(false).unwrap();
    assert_eq!(s.disc_drive().unwrap().selected(), None);
    assert_eq!(step(&mut s), Step::Continue);
    assert_eq!(s.battery()[0].get(), 255);
    s.set_disc_ejected(true).unwrap();
    s.remove_disc(1).unwrap();
    s.remove_disc(0).unwrap();
    assert_eq!(step(&mut s), Step::Shutdown);
    assert!(!s.supports_disc_edits());
    assert!(s.disc_drive().is_none());
    assert!(s.add_disc().is_err());
}

#[test]
fn file_replacements_require_validated_content() {
    let dir = support::TestDir::new("disc");
    let path = dir.0.join("extra.bin");
    let mut s = NativeSession::<Changer<true, true>>::load(Content::None).unwrap();
    s.set_disc_ejected(true).unwrap();
    assert!(s.replace_disc(0, b"data", None).is_err());
    assert!(s.replace_disc_path(0, "relative.bin").is_err());
    assert!(s.replace_disc_path(0, &path).is_err());
    std::fs::write(&path, b"file label").unwrap();
    s.replace_disc_path(0, &path).unwrap();
    assert_eq!(
        s.disc_drive().unwrap().image(0).unwrap().path,
        path.to_str()
    );
    assert_eq!(
        s.disc_drive().unwrap().image(0).unwrap().label,
        Some("file label")
    );
}

#[test]
fn absent_drive_and_av_contract_violation() {
    let mut absent = Player::load(Content::Bytes(b"cart")).unwrap();
    assert!(!absent.supports_disc_edits());
    assert!(absent.disc_drive().is_none());
    assert!(absent.set_disc_ejected(true).is_err());
    assert_eq!(step(&mut absent), Step::Continue);
    let mut s = Player::load(Content::None).unwrap();
    s.set_disc_ejected(true).unwrap();
    assert!(s.replace_disc(0, b"resize", None).is_err());
    assert!(s.is_failed());
    assert!(!s.supports_disc_edits());
    assert!(s.disc_drive().is_none());
    assert!(s.remove_disc(0).is_err());
}

#[test]
fn fixed_playlist_can_switch_but_not_edit() {
    let mut s = NativeSession::<Changer<false>>::load(Content::None).unwrap();
    s.set_disc_ejected(true).unwrap();
    assert!(!s.supports_disc_edits());
    s.select_disc(Some(1)).unwrap();
    assert!(s.add_disc().is_err());
    assert!(s.replace_disc(0, b"new", None).is_err());
    assert!(s.remove_disc(0).is_err());
    assert_eq!(s.disc_drive().unwrap().count(), 2);
}

#[test]
fn file_playlist_uses_original_path_for_metadata() {
    let dir = support::TestDir::new("playlist");
    let path = dir.0.join("set.m3u");
    std::fs::write(&path, "start.bin\nfinish.bin\n").unwrap();
    let mut s = NativeSession::<Changer<true>>::load(Load::path(&path)).unwrap();
    let saved = dir.0.join("finish.bin");
    assert_eq!(
        s.disc_drive().unwrap().image(1).unwrap().path,
        saved.to_str()
    );
    s.set_initial_disc(1, saved.to_str().unwrap()).unwrap();
    assert_eq!(s.disc_drive().unwrap().selected(), Some(1));
}

// Apple filesystems can reject invalid UTF-8 at file creation.
#[cfg(target_os = "linux")]
#[test]
fn native_file_replacement_does_not_require_utf8_metadata() {
    use std::os::unix::ffi::OsStrExt;
    let dir = support::TestDir::new("disc-native");
    let path = dir.0.join(std::ffi::OsStr::from_bytes(b"disc-\xff.bin"));
    std::fs::write(&path, b"new label").unwrap();
    let mut s = NativeSession::<Changer<true, true>>::load(Content::None).unwrap();
    s.set_disc_ejected(true).unwrap();
    s.replace_disc_path(1, path).unwrap();
    let image = s.disc_drive().unwrap().image(1).unwrap();
    assert_eq!(image.label, Some("new label"));
    assert_eq!(image.path, None);
}

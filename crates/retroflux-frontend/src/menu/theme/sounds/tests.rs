use std::fs;

use super::*;

#[test]
fn binds_only_named_sounds_and_reuses_unchanged_paths() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    let mut xml = String::from("<theme><view name=\"all\">");
    for name in EVENTS {
        xml.push_str(&format!(
            r#"<sound name="{name}"><path>./{name}.wav</path></sound>"#
        ));
    }
    xml.push_str(r#"<image name="scroll"><path>./image.png</path></image></view></theme>"#);
    fs::write(dir.path().join("theme.xml"), xml).unwrap();
    let theme = retroflux_theme::Theme::open(dir.path())
        .unwrap()
        .compile("gb", "Game Boy", &Default::default(), 2.)
        .unwrap();
    let mut sounds = Sounds::default();
    sounds.bind(theme.view("all"));
    let first = sounds.paths.clone();
    sounds.bind(theme.view("all"));
    for (i, name) in EVENTS.iter().enumerate() {
        let path = sounds.paths[i].as_ref().unwrap();
        assert!(path.ends_with(format!("{name}.wav")));
        assert!(Arc::ptr_eq(path, first[i].as_ref().unwrap()));
    }
    sounds.play("unknown");
    sounds.bind(&[]);
    assert!(sounds.paths.iter().all(Option::is_none));
    sounds.play("scroll");
    #[cfg(feature = "theme-sounds")]
    assert!(sounds.worker.is_none());
    sounds.stop();
}

#[cfg(feature = "theme-sounds")]
mod playback {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{RwLock, mpsc};
    use std::time::Duration;

    fn wav32() -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        bytes.extend(44100u32.to_le_bytes());
        bytes.extend((44100u32 * 8).to_le_bytes());
        bytes.extend(b"\x08\0\x20\0FLLR\x01\0\0\0x\0data\x08\0\0\0");
        bytes.extend(i32::MIN.to_le_bytes());
        bytes.extend((1i32 << 30).to_le_bytes());
        let size = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    #[test]
    fn accepts_padded_chunks_and_signed_32_bit_pcm_but_not_corrupt_sizes() {
        let mut bytes = wav32();
        let clip = wav::decode(&bytes).unwrap();
        assert_eq!(clip.rate, 44100);
        assert_eq!(clip.frames, [[-1., 0.5]]);
        for n in 0..bytes.len() {
            assert!(wav::decode(&bytes[..n]).is_none());
        }
        bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(wav::decode(&bytes).is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversized.wav");
        fs::write(&path, wav32()).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(3 << 20)
            .unwrap();
        assert!(wav::load(&path).is_none());
    }

    #[test]
    fn signed_24_bit_pcm_preserves_sign_and_full_scale() {
        let mut bytes = wav32();
        bytes[28..32].copy_from_slice(&(44100u32 * 6).to_le_bytes());
        bytes[32..36].copy_from_slice(&[6, 0, 24, 0]);
        bytes.truncate(bytes.len() - 12);
        bytes.extend(6u32.to_le_bytes());
        bytes.extend([0, 0, 0x80, 0, 0, 0x40]);
        let size = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(wav::decode(&bytes).unwrap().frames, [[-1., 0.5]]);
    }

    #[test]
    fn mono_pcm_is_duplicated_and_invalid_formats_are_silent() {
        let mut bytes = wav32();
        bytes[22..24].copy_from_slice(&1u16.to_le_bytes());
        bytes[28..32].copy_from_slice(&(44100u32 * 2).to_le_bytes());
        bytes[32..34].copy_from_slice(&2u16.to_le_bytes());
        bytes[34..36].copy_from_slice(&16u16.to_le_bytes());
        let clip = wav::decode(&bytes).unwrap();
        assert_eq!(clip.frames, [[0.; 2], [-1.; 2], [0.; 2], [0.5; 2]]);
        bytes[20..22].copy_from_slice(&3u16.to_le_bytes());
        assert!(wav::decode(&bytes).is_none());
    }

    struct Fake(mpsc::Sender<Option<Arc<wav::Clip>>>);

    impl worker::Sink for Fake {
        fn restart(&mut self, clip: Arc<wav::Clip>) {
            self.0.send(Some(clip)).unwrap();
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.0.send(None);
        }
    }

    #[test]
    fn stop_does_not_wait_for_stalled_io() {
        let dir = tempfile::tempdir().unwrap();
        let path: Arc<Path> = Arc::from(dir.path().join("a.wav"));
        fs::write(&path, wav32()).unwrap();
        let device = Arc::new(RwLock::new(()));
        let menu = device.clone();
        let (started, opening) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let (events, results) = mpsc::channel();
        let worker = worker::Worker::spawn(move |rx, stopped| {
            worker::run(
                rx,
                || {
                    started.send(()).unwrap();
                    blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                    Some(Fake(events.clone()))
                },
                Duration::from_secs(1),
                &stopped,
                &menu,
            );
        })
        .unwrap();
        worker.play(path);
        let timeout = Duration::from_secs(2);
        opening.recv_timeout(timeout).unwrap();
        let (done, stopped) = mpsc::channel();
        let ui = std::thread::spawn(move || {
            done.send(worker.stop()).unwrap();
        });
        let result = stopped.recv_timeout(timeout);
        assert!(device.try_read().is_err());
        #[cfg(feature = "playback")]
        assert!(crate::playback::game_audio(&device).is_none());
        release.send(()).unwrap();
        ui.join().unwrap();
        result.unwrap().join().unwrap();
        // The cancelled open dropped the sink without starting a voice.
        assert!(results.recv_timeout(timeout).unwrap().is_none());
        assert!(device.try_read().is_ok());
        #[cfg(feature = "playback")]
        assert!(crate::playback::game_audio(&device).is_some());
    }

    #[test]
    fn cancelled_worker_cannot_claim_a_free_device_after_loading_a_clip() {
        let dir = tempfile::tempdir().unwrap();
        let path: Arc<Path> = Arc::from(dir.path().join("late.wav"));
        fs::write(&path, wav32()).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(path).unwrap();
        worker::run(
            rx,
            || -> Option<Fake> { panic!("opened after cancellation") },
            Duration::from_secs(1),
            &AtomicBool::new(true),
            &RwLock::new(()),
        );
    }

    #[test]
    fn worker_coalesces_repeats_caches_across_idle_and_releases_on_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let path: Arc<Path> = Arc::from(dir.path().join("a.wav"));
        fs::write(&path, wav32()).unwrap();
        let (tx, rx) = mpsc::sync_channel(3);
        for _ in 0..3 {
            tx.try_send(path.clone()).unwrap();
        }
        let (events, results) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            worker::run(
                rx,
                || Some(Fake(events.clone())),
                Duration::from_millis(20),
                &AtomicBool::new(false),
                &RwLock::new(()),
            );
        });
        let next = || results.recv_timeout(Duration::from_secs(2)).unwrap();
        let first = next().unwrap();
        assert!(next().is_none());
        fs::remove_file(&path).unwrap();
        tx.send(path).unwrap();
        assert!(Arc::ptr_eq(&first, &next().unwrap()));
        drop(tx);
        thread.join().unwrap();
        assert!(next().is_none());
    }
}

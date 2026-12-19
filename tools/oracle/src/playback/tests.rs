use super::*;

#[test]
fn playback_uses_live_drivers_and_does_not_overwrite_the_state_on_reload() {
    for load in [false, true] {
        let cfg = settings(Path::new("/private/test"), load).unwrap();
        for (key, value) in [
            ("video_driver", "metal"),
            ("video_threaded", "false"),
            ("audio_driver", "coreaudio"),
            ("audio_enable", "true"),
            ("audio_mute_enable", "true"),
            ("savestate_auto_save", if load { "false" } else { "true" }),
            ("savestate_auto_load", if load { "true" } else { "false" }),
        ] {
            assert!(cfg.lines().any(|l| l == format!("{key} = \"{value}\"")));
        }
        assert!(!cfg.contains('@'));
    }
}

#[test]
fn retroarch_requires_state_io_and_rejects_shutdown_even_with_success_markers() {
    let host = Frontend::RetroArch;
    let base = "[Audio] Started synchronous audio driver.\n\
                [Display] Found display driver: \"metal\".\n\
                [Runtime] Content ran for a total of: 00 hours, 00 minutes, 02 seconds.\n";
    let save = format!("{base}[State] Auto save state to \"slot\" succeeded.\n");
    check_log(host, false, &save).unwrap();
    for missing in ["[Audio]", "[Display]"] {
        assert!(check_log(host, false, &save.replace(missing, "")).is_err());
    }
    assert!(check_log(host, false, &format!("{save}[State] write failed.\n")).is_err());
    assert!(check_log(host, false, &format!("{save}[Environ] SHUTDOWN.\n")).is_err());
    assert!(check_log(host, false, &save.replace("02 seconds", "00 seconds")).is_err());
    assert!(check_log(host, true, &save).is_err());
    let queued = format!("{base}[State] Auto-loading save state from \"slot\" succeeded.\n");
    assert!(check_log(host, true, &queued).is_err());
    let loaded = format!("{queued}[State] Loading state \"slot\", 1024 bytes.\n");
    check_log(host, true, &loaded).unwrap();
    assert!(check_log(host, true, &format!("{loaded}[ERROR] Could not load.\n")).is_err());
}

#[test]
fn retroflux_requires_the_requested_frames_and_slot() {
    let log = "Audio queue: 185 callbacks\nLoaded state 0: slot\nFrames: 120\n";
    check_log(Frontend::Retroflux, true, log).unwrap();
    assert!(check_log(Frontend::Retroflux, true, &log.replace("Audio queue:", "")).is_err());
    assert!(check_log(Frontend::Retroflux, false, log).is_err());
    assert!(check_log(Frontend::Retroflux, true, &log.replace("120", "12")).is_err());
    assert!(
        check_log(
            Frontend::Retroflux,
            true,
            &log.replace("state 0", "state 1")
        )
        .is_err()
    );
}

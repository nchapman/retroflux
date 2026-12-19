use super::*;
use std::path::Path;

fn open(dir: &Path, flags: &[&str]) -> Settings {
    let args = crate::config::test_config(flags);
    let input = crate::controls::input(&args.bindings);
    let file = OptionFile::open(dir, dir).unwrap();
    let (prefs, _) = Preferences::load(file, &args).unwrap();
    Settings::new(prefs.menu.unwrap(), &args, &input)
}

#[test]
fn frontend_edits_round_trip_and_respect_launch_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let flags = ["--game-menu"];
    let mut settings = open(dir.path(), &flags);
    for (field, value) in [
        (Field::Scale, "Integer"),
        (Field::Effect, "true"),
        (Field::Sound, "false"),
        (Field::Menu, "true"),
        (Field::Shortcut(0), "L1"),
        (Field::Shortcut(1), "R1"),
        (Field::Shortcut(0), "R1"),
        (Field::Shortcut(2), "Start"),
        (Field::Shortcut(3), "Select"),
    ] {
        settings.front.set(field, value);
    }
    for (value, ratio) in [("2", 2), ("0", 0), ("8", 8)] {
        settings.front.set(Field::Fast, value);
        assert_eq!(settings.front.fast, ratio);
    }
    assert!(settings.save(true).is_err());
    settings.save(false).unwrap();
    let mut saved = open(dir.path(), &flags);
    let mut input = crate::controls::input(&Default::default());
    let mut transport = Transport::default();
    saved.front.apply(&mut input, &mut transport);
    assert!(transport.muted);
    assert_eq!(transport.fast_ratio, 8.0);
    assert!(saved.front.shortcuts.start_select);
    assert_eq!(
        &saved.front.shortcuts.buttons[..4],
        &[Some(Button::R), Some(Button::L), None, None]
    );
    assert_eq!(
        saved.front.video,
        Video {
            scale: Scale::Integer,
            scanlines: Some(true)
        }
    );
    saved.front.set(Field::Scale, "Aspect");
    assert_eq!(saved.front.video.scale, Scale::Fit);
    saved.save(false).unwrap();
    let locked = open(
        dir.path(),
        &[
            "--game-menu",
            "--integer-scale",
            "--shader",
            "unused.wgsl",
            "--mute",
        ],
    );
    assert_eq!(
        locked.front.video,
        Video {
            scale: Scale::Integer,
            scanlines: None
        }
    );
    assert_eq!(locked.front.sound, None);
}

#[test]
fn effect_changes_install_once_and_leave_a_custom_chain_alone() {
    let on = Video {
        scale: Scale::Fit,
        scanlines: Some(true),
    };
    let off = Video {
        scanlines: Some(false),
        ..on
    };
    let custom = Video {
        scanlines: None,
        ..on
    };
    let mut calls = vec![];
    for (previous, video) in [
        (None, on),
        (Some(on), on),
        (Some(on), off),
        (Some(off), custom),
    ] {
        video
            .apply_effect(previous, |passes| {
                calls.push(passes.len());
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(calls, [1, 0]);
}

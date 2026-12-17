use super::*;
use retroflux_core::{Button, InputSource};
use retroflux_input::Pad;
use retroflux_window::KeyCode;

fn argv(flags: &[&str]) -> impl Iterator<Item = OsString> {
    ["--core", "trusted"]
        .into_iter()
        .chain(flags.iter().copied())
        .map(OsString::from)
}

fn parsed(flags: &[&str]) -> ArgMatches {
    cli()
        .try_get_matches_from(
            ["retroflux".into(), "run".into()]
                .into_iter()
                .chain(argv(flags)),
        )
        .unwrap()
        .remove_subcommand()
        .unwrap()
        .1
}

#[test]
fn round_trip_keeps_order_and_only_explicit_frontend_settings() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("profile");
    let args = parsed(&[
        "game.gb",
        "--save-profile",
        "game",
        "--volume",
        "35",
        "--fullscreen",
        "--integer-scale",
        "--bind",
        "1:b=x",
        "--bind",
        "1:b=space",
        "--bind-pad",
        "2:a=south",
        "--controller",
        "1=257",
        "--controller",
        "2=0",
        "--system-dir",
        "firmware",
        "--save-dir",
        "private",
        "--set-option",
        "key=secret",
        "--save-state",
        "3",
        "--frames",
        "42",
    ]);
    save(&path, &args).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "retroflux-profile-v1\nfullscreen\ninteger-scale\nbind=1:b=x\nbind=1:b=space\nbind-pad=2:a=south\ncontroller=1=257\ncontroller=2=0\nvolume=35\n"
    );
    let flags = [
        "--load-profile",
        "game",
        "--volume",
        "100",
        "--windowed",
        "--controller",
        "01=1",
        "--bind",
        "1:b=tab",
        "--",
        "--content.gb",
    ];
    let merged = merge(&load(&path).unwrap(), &parsed(&flags), argv(&flags)).unwrap();
    assert_eq!(
        merged.get_one::<PathBuf>("core").unwrap(),
        Path::new("trusted")
    );
    assert_eq!(
        merged.get_one::<PathBuf>("content").unwrap(),
        Path::new("--content.gb")
    );
    assert_eq!(merged.get_one::<u8>("volume"), Some(&100));
    assert!(!merged.get_flag("fullscreen"));
    assert!(merged.get_flag("integer-scale"));
    assert_eq!(
        controls::controllers(&merged)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [(0, 1), (1, 0)]
    );
    let mut input = controls::input(&merged);
    assert!(!input.uses_key(&KeyCode::KeyX));
    assert!(!input.uses_key(&KeyCode::Space));
    assert!(input.uses_key(&KeyCode::Tab));
    let mut pads = std::array::from_fn(|_| Pad::default());
    pads[1].buttons[Button::B as usize] = true;
    input.set_pads(pads);
    input.poll();
    assert_eq!(input.joypad(1).0, 1 << Button::A as usize);
}

#[test]
fn cli_can_reverse_flags_and_replace_conflicting_settings() {
    for (preset, flags, expected) in [
        (
            &["--mute", "--no-gamepads"][..],
            &["--volume", "45", "--bind-pad", "1:a=north"][..],
            &["bind-pad=1:a=north", "volume=45"][..],
        ),
        (
            &[
                "--volume",
                "50",
                "--audio-latency",
                "64",
                "--bind-pad",
                "1:a=north",
            ],
            &["--mute", "--no-gamepads"],
            &["no-gamepads", "mute"],
        ),
        (
            &["--integer-scale", "--no-gamepads", "--mute"],
            &["--fit-scale", "--gamepads", "--unmute"],
            &[],
        ),
    ] {
        let mut flags = flags.to_vec();
        flags.extend(["--load-profile", "global"]);
        let merged = merge(&parsed(preset), &parsed(&flags), argv(&flags)).unwrap();
        assert_eq!(settings(&merged, None).unwrap(), expected);
    }
}

#[test]
fn invalid_or_unsafe_profiles_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("profile");
    assert!(load(&path).is_err());
    for line in [
        "core=evil",
        "content=game",
        "save-dir=dir",
        "set-option=key=value",
        "headless",
        "record-input=path",
        "load-state=1",
        "volume=101",
        "volume=25\nmute",
        "bind=1:a=--core=evil",
        "controller=01=1\ncontroller=1=0",
        "fullscreen=false",
    ] {
        fs::write(&path, format!("{HEADER}\n{line}\n")).unwrap();
        assert!(load(&path).is_err(), "{line}");
    }
    for bytes in [
        b"unknown-version\n".to_vec(),
        vec![0xff],
        vec![b'x'; MAX_BYTES + 1],
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_err());
    }
}

#[test]
fn game_scope_tracks_bytes_not_names() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("game.gb");
    let path = |file: &Path| {
        location(
            &parsed(&["--save-profile", "game", file.to_str().unwrap()]),
            "save-profile",
        )
        .unwrap()
        .unwrap()
    };
    fs::write(&game, [1]).unwrap();
    let original = path(&game);
    let renamed = temp.path().join("renamed.gb");
    fs::rename(&game, &renamed).unwrap();
    assert_eq!(original, path(&renamed));
    fs::write(&renamed, [2]).unwrap();
    assert_ne!(original, path(&renamed));
    assert!(location(&parsed(&["--save-profile", "game"]), "save-profile").is_err());
}

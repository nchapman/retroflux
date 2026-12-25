use retroflux_core::{Button, Control, Device, InputSource};

use super::super::actions;
use super::{Frame, Gesture, parse};

#[test]
fn mixed_inputs_round_trip_through_recording_controls() {
    let frame = parse("p1:lx=-123+p1:a+p2:ry=400+p2:b+ly=-32768+rx=32767+ry=-1+p3:r3+p4:lx=7+p4:a")
        .unwrap();
    for (port, button, axes) in [
        (0, Button::A, [-123, i16::MIN, i16::MAX, -1]),
        (1, Button::B, [0, 0, 0, 400]),
        (2, Button::R3, [0; 4]),
        (3, Button::A, [7, 0, 0, 0]),
    ] {
        assert_eq!(frame.joypad(port).0, 1 << button as usize);
        for (i, value) in axes.into_iter().enumerate() {
            let control = Control {
                device: Device::Analog,
                index: i as u32 / 2,
                id: i as u32 % 2,
            };
            assert_eq!(frame.state(port, control), value);
        }
    }
}

#[test]
fn old_chords_and_idle_are_byte_compatible() {
    let mut chord = Frame::default();
    chord.0[..2].copy_from_slice(&[0x80, 0x01]);
    assert_eq!(parse("right+A").unwrap(), chord);
    assert_eq!(parse("idle").unwrap(), Frame::default());
}

#[test]
fn fresh_buttons_rearm_independently_and_preserve_axes() {
    let action = Gesture::new("p1:a!+p2:b!+p2:rx=-1200+p1:right", 3).unwrap();
    let previous = parse("a+p2:rx=1200").unwrap();
    let inputs = action.frames(previous, 3).collect::<Vec<_>>();
    assert_eq!(
        inputs,
        [
            parse("right+p2:b+p2:rx=-1200").unwrap(),
            parse("right+a+p2:b+p2:rx=-1200").unwrap(),
            parse("right+p2:rx=-1200").unwrap(),
        ]
    );
}

#[test]
fn one_frame_taps_rearm_without_shortening_other_presses() {
    let action = Gesture::new("right~+a!+p2:b~+p2:rx=-32", 5).unwrap();
    let held = parse("right+p2:b").unwrap();
    let a = parse("a+p2:rx=-32").unwrap();
    for previous in [Frame::default(), held] {
        assert_eq!(
            action.frames(previous, 5).collect::<Vec<_>>(),
            [
                a,
                parse("right+a+p2:b+p2:rx=-32").unwrap(),
                a,
                a,
                parse("p2:rx=-32").unwrap()
            ]
        );
    }
    assert!(Gesture::new("right~", 2).is_err());
    assert!(Gesture::new("right~+right!", 5).is_err());
}

#[test]
fn tap_burst_releases_before_the_final_chord() {
    let gesture = Gesture::new("p2:left*2>down!", 8).unwrap();
    let left = parse("p2:left").unwrap();
    let up = Frame::default();
    let down = parse("down").unwrap();
    assert_eq!(
        gesture
            .frames(parse("p2:left+down").unwrap(), 8)
            .collect::<Vec<_>>(),
        [up, left, up, left, up, down, down, up]
    );
    assert!(!Gesture::new("a*1>idle", 4).unwrap().held(up));
    assert_eq!(
        Gesture::new("a*1>idle", 4).unwrap(),
        Gesture::new("a~", 4).unwrap()
    );
    for bad in [
        "a*0>b",
        "a*4>b",
        "a*3>b!",
        "a*1>b*1>c",
        "a+b*1>b",
        "lx=1*1>b",
        "a*4294967295>b",
    ] {
        assert!(Gesture::new(bad, 8).is_err(), "{bad}");
    }
}

#[test]
fn fresh_presses_require_digital_buttons_and_room_to_release() {
    for label in ["a!!", "idle!", "!", "lx=1!", "a+p1:a!", "p2:b!+p2:B!"] {
        assert!(Gesture::new(label, 3).is_err(), "{label}");
    }
    assert!(Gesture::new("a!", 2).is_err());
    assert_eq!(
        Gesture::new("a!+right", 3).unwrap(),
        Gesture::new("right+p1:A!", 3).unwrap()
    );
}

#[test]
fn malformed_terms_and_repeated_controls_are_rejected() {
    for invalid in [
        "",
        "a+",
        "a++b",
        "p1:",
        "idle+a",
        "p1:idle",
        "a+p1:A",
        "p4:b+p4:b",
        "p0:a",
        "p5:a",
        "p-1:b",
        "p01:a",
        "p:a",
        "1:a",
        "p1:p2:b",
        "p1:lx",
        "a=0",
        "z=2",
        "rx=",
        "rx=1.5",
        "ry=-32769",
        "lx=32768",
        "ly=--2",
        "ly=1=2",
        "lx=0+p1:lx=0",
        "p3:ry=-1+p3:RY=1",
        "p1:rx=0+rx=1",
    ] {
        assert!(parse(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn model_choices_keep_labels_but_compare_complete_frames() {
    let matches = |first: &str, second: &str| {
        crate::cli()
            .find_subcommand("playtest")
            .unwrap()
            .clone()
            .try_get_matches_from([
                "playtest",
                "--core",
                "core",
                "--record-input",
                "test.rfr",
                "--decisions=1",
                "--player=model",
                "--goal=test",
                "--choice",
                first,
                &format!("--choice={second}"),
            ])
            .unwrap()
    };
    let label = "p1:lx=-123+p1:a+p2:ry=400+p2:b";
    let args = matches(label, "p1:lx=-123+p1:a+p2:ry=401+p2:b");
    assert_eq!(
        actions(&args).unwrap()[0],
        (label, Gesture::new(label, 3).unwrap())
    );
    for args in [
        matches("idle", "p4:rx=0"),
        matches(label, "p2:b+p2:ry=400+a+lx=-123"),
    ] {
        assert!(
            actions(&args)
                .unwrap_err()
                .to_string()
                .contains("duplicate choice")
        );
    }
}

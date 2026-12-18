use super::{capture_command, diff, events, rom};
use retroflux_trace::sm83::{Format, Model, Record, TraceReader, bus::Kind, recording};
use std::fs;
use std::path::Path;

pub(super) fn legacy_recording(dir: &Path, guest: &[u8], masks: &[u16]) {
    let mut bytes = b"RFXINPT\x01".to_vec();
    bytes.extend(
        blake3::Hasher::new()
            .update(&[1])
            .update(guest)
            .finalize()
            .as_bytes(),
    );
    for mask in masks {
        bytes.extend(mask.to_le_bytes());
        bytes.extend([0; 38]);
    }
    bytes.extend(blake3::hash(&bytes).as_bytes());
    fs::write(dir.join("route.rfm"), bytes).unwrap();
}

#[test]
fn candidate_mapping_includes_pre_roll_without_changing_trace_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("route.rfm");
    // Hold X/Y and all directions across the start, release, then press A and X.
    let masks = [
        0x2f2, 0x2f2, 0x2f2, 0x2f2, 0, 0x300, 0x10, 0x20, 0x40,
        0x80, // Up, Down, Left, Right individually
        0x01, 0x04, 0x08, // B, Select, Start
    ];
    legacy_recording(dir.path(), &rom(), &masks);
    let reference = recording::Recording::open(&path, &rom(), 3).unwrap();
    let mut seen = Vec::new();
    let candidate = recording::Recording::open_with_mapper(&path, &rom(), 3, |mask| {
        seen.push(mask);
        // Game Boy bit order, without turbo or direction cancellation.
        use retroflux_core::Button::{A, B, Down, Left, Right, Select, Start, Up};
        let pad = retroflux_core::Joypad(mask);
        [A, B, Select, Start, Right, Left, Up, Down]
            .into_iter()
            .enumerate()
            .fold(0, |bits, (bit, button)| {
                bits | (u8::from(pad.pressed(button)) << bit)
            })
    })
    .unwrap();
    assert_eq!(seen, masks);
    assert_eq!(&reference.buttons()[..6], [3, 3, 0, 0, 0, 1]);
    assert_eq!(&candidate.buttons()[..6], [0xf0, 0xf0, 0xf0, 0xf0, 0, 1]);
    for recording in [&reference, &candidate] {
        assert_eq!(&recording.buttons()[6..], [0x40, 0x80, 0x20, 0x10, 2, 4, 8]);
    }
    let header = |input: &recording::Recording| input.header(Format::Instructions, Model::Dmg, 1);
    assert_eq!(header(&candidate), header(&reference));
    assert_eq!(header(&candidate).recording.unwrap().first, 3);
}

#[test]
fn invalid_recordings_are_rejected_before_candidate_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("route.rfm");
    legacy_recording(dir.path(), &rom(), &[0]);
    let rejected = |rom: &[u8], first| {
        assert!(
            recording::Recording::open_with_mapper(&path, rom, first, |_| panic!(
                "unexpected input"
            ))
            .is_err()
        );
    };
    rejected(&[1], 1);
    rejected(&rom(), 0);
    rejected(&rom(), 2);
    let mut data = fs::read(&path).unwrap();
    data[40] ^= 1;
    fs::write(&path, data).unwrap();
    rejected(&rom(), 1);
}

#[test]
fn compares_step_alignment_even_when_cpu_timing_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let make = |first, second, buttons| {
        legacy_recording(dir.path(), &super::bus_rom(), &[0, buttons, 0]);
        let input =
            recording::Recording::open(&dir.path().join("route.rfm"), &super::bus_rom(), first)
                .unwrap();
        let mut writer =
            recording::Writer::new(Vec::new(), &input, Format::Bus, Model::Dmg, 2).unwrap();
        let mut rows = events();
        if first > 1 {
            rows[0].ticks += 100;
            rows[1].ticks += 100;
        }
        writer.push(first, Record::Bus(rows[0])).unwrap();
        writer.push(second, Record::Bus(rows[1])).unwrap();
        writer.finish().unwrap()
    };
    let reference = make(1, 2, 1);
    assert_eq!(&reference[..8], b"RFXSBUS\x02");
    assert_eq!(reference.len(), 85 + 2 * 17);
    assert!(diff(&reference, &reference, &[], 0).contains("Matched 2"));
    let text = diff(&reference, &make(1, 3, 1), &["--ignore-timing"], 1);
    assert!(text.contains("#1 frame=1"), "{text}");
    assert!(
        text.contains("Recording frame: reference 2, candidate 3"),
        "{text}"
    );
    let args = ["--kind", "read", "--ignore-timing"];
    let text = diff(&reference, &make(1, 3, 1), &args, 1);
    assert!(text.contains("reference: #2 frame=2 t=4 Read"));
    assert!(text.contains("candidate: #2 frame=3 t=4 Read"));
    for different in [
        make(1, 2, 2),
        make(2, 2, 1),
        super::bus_trace(Model::Dmg, &events()[..2]),
    ] {
        assert!(diff(&reference, &different, &[], 2).contains("different input recordings"));
        assert!(diff(&reference, &different, &args, 2).contains("different input recordings"));
    }
    for step in [0u32, 4] {
        let mut invalid = reference.clone();
        invalid[102..106].copy_from_slice(&step.to_le_bytes());
        assert!(diff(&reference, &invalid, &[], 2).contains("candidate #2"));
    }
}

#[cfg(unix)]
#[test]
fn recording_adapter_gets_the_full_button_prefix_and_matches_a_native_trace() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    // Capture the current format and compare against a native trace from legacy input.
    let masks = [0x100, 0x81, 0];
    legacy_recording(path, &rom(), &masks);
    let id = retroflux_recording::content_id(Some(rom().as_slice())).unwrap();
    let mut input = retroflux_recording::Recording::create(&path.join("route.rfr"), id).unwrap();
    for mask in masks {
        let mut frame = retroflux_recording::Frame::default();
        frame.0[..2].copy_from_slice(&mask.to_le_bytes());
        input.push(frame).unwrap();
    }
    input.publish(masks.len(), |_| Ok(())).unwrap();
    let recording = recording::Recording::open(&path.join("route.rfm"), &rom(), 2).unwrap();
    let mut native =
        recording::Writer::new(Vec::new(), &recording, Format::Instructions, Model::Dmg, 1)
            .unwrap();
    let mut row = super::expected(Model::Dmg)[4];
    row.ticks = 65732;
    native.push(2, Record::Instruction(row)).unwrap();
    let expected = native.finish().unwrap();

    let adapter = path.join("adapter");
    fs::write(
        &adapter,
        br#"#!/bin/sh
set -e
test "$*" = 'dmg 1 movie 32768 2'
cmp stream -
cat record
"#,
    )
    .unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    let mut stream = rom();
    stream.extend([1, 0x12, 0]);
    fs::write(path.join("stream"), stream).unwrap();
    let mut record = 2u32.to_le_bytes().to_vec();
    row.write_to(&mut record).unwrap();
    fs::write(path.join("record"), record).unwrap();
    let out = capture_command(path, &adapter, "dmg", &rom())
        .args([
            "--instructions",
            "1",
            "--replay-input",
            "route.rfr",
            "--from-frame",
            "2",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(path.join("out.rft")).unwrap(), expected);
}

#[test]
fn invalid_replay_setup_fails_before_executing_an_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let adapter = std::env::current_exe().unwrap();
    let capture = |start: &str| {
        capture_command(path, &adapter, "dmg", &rom())
            .args([
                "--instructions",
                "6",
                "--replay-input",
                "route.rfm",
                "--from-frame",
                start,
            ])
            .output()
            .unwrap()
    };
    legacy_recording(path, &rom(), &[0]);
    let out = capture("2");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("outside the input recording"));
    legacy_recording(path, &[1; 32768], &[0]);
    let out = capture("1");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("different content"));
    assert!(!path.join("out.rft").exists());
}

// The guest selects the action buttons and repeatedly loads JOYP into A.
// The third frame must see the release even after skipping the first two.
pub(super) fn check_joypad(adapter: &Path, model: &str) {
    let mut guest = rom();
    guest[0x100..0x108].copy_from_slice(&[0x3e, 0x10, 0xe0, 0, 0xf0, 0, 0x18, 0xfc]);
    let capture = |kind: &str, first: &str, count: &str| {
        let dir = tempfile::tempdir().unwrap();
        legacy_recording(dir.path(), &guest, &[0x100, 1, 0]);
        let output = capture_command(dir.path(), adapter, model, &guest)
            .args([
                kind,
                count,
                "--replay-input",
                "route.rfm",
                "--from-frame",
                first,
            ])
            .output()
            .unwrap();
        let path = dir.path().join("out.rft");
        if count == "100000" {
            assert_eq!(output.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&output.stderr).contains("recording ended"));
            assert!(!path.exists());
            return Vec::new();
        }
        assert!(output.status.success(), "{output:?}");
        let bytes = fs::read(path).unwrap();
        let mut reader = TraceReader::new(bytes.as_slice(), bytes.len() as u64).unwrap();
        let mut rows = Vec::new();
        while let Some(record) = reader.read().unwrap() {
            rows.push((reader.frame().unwrap(), record));
        }
        rows
    };
    let all = capture("--bus-events", "1", "31000");
    let mut values = Vec::new();
    for &(step, record) in &all {
        if let Record::Bus(e) = record
            && e.kind == Kind::Read
            && e.address == 0xff00
            && values.last() != Some(&(step, e.data))
        {
            values.push((step, e.data));
        }
    }
    assert_eq!(values, [(1, 0xde), (2, 0xdd), (3, 0xdf)]);
    let third = all.iter().position(|(step, _)| *step == 3).unwrap();
    assert_eq!(capture("--bus-events", "3", "12"), all[third..third + 12]);
    let instructions = capture("--instructions", "2", "5");
    assert!(instructions.iter().any(|(step, record)| matches!(record,
        Record::Instruction(i) if *step == 2 && i.pc == 0x106 && i.a == 0xdd && i.ticks > 0)));
    capture("--instructions", "3", "100000");
}

#[test]
fn inspect_filters_by_recorded_step_and_validates_past_the_window() {
    use super::inspect;
    let dir = tempfile::tempdir().unwrap();
    legacy_recording(dir.path(), &rom(), &[0; 3]);
    let recording = recording::Recording::open(&dir.path().join("route.rfm"), &rom(), 1).unwrap();
    let mut writer =
        recording::Writer::new(Vec::new(), &recording, Format::Bus, Model::Dmg, 13).unwrap();
    for (index, event) in events().into_iter().enumerate() {
        let step = match index {
            0..=5 => 1,
            6..=9 => 2,
            _ => 3,
        };
        writer.push(step, Record::Bus(event)).unwrap();
    }
    let mut bytes = writer.finish().unwrap();
    let query = |frames| ["--address", "0xc000", "--kind", "write", "--frames", frames];
    assert_eq!(
        inspect(&bytes, &query("1-2"), 0),
        "#6 frame=1 t=20 Write address=C000 data=0F\n#10 frame=2 t=36 Write address=C000 data=F0\n"
    );
    assert_eq!(
        inspect(&bytes, &query("2-2"), 0),
        "#10 frame=2 t=36 Write address=C000 data=F0\n"
    );
    for invalid in ["0-2", "2-1", "1-", "1-2-3", "a-b"] {
        assert!(inspect(&bytes, &query(invalid), 2).contains("--frames"));
    }
    *bytes.last_mut().unwrap() = 1;
    assert!(inspect(&bytes, &query("1-2"), 2).contains("#13: reserved bus byte"));
}

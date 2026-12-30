use std::fs;
use std::path::Path;
use std::process::Command;

use retroflux_trace::sm83::bus::{self, Event, Kind};
use retroflux_trace::sm83::{Format, Instruction, Model, Record, TraceHeader, TraceReader, Writer};
#[path = "trace/investigate.rs"]
mod investigate;
#[path = "trace/replay.rs"]
mod replay;

fn rom() -> Vec<u8> {
    let mut rom = vec![0; 32768];
    // LD A,$0F; ADD A,1; SWAP A; LD B,$42; JR to itself.
    rom[0x100..0x10a].copy_from_slice(&[0x3e, 15, 0xc6, 1, 0xcb, 0x37, 6, 0x42, 0x18, 0xfe]);
    rom[0x143] = 0x80;
    rom
}

// Independent fetch expectations, including deferred flags and the CB prefix.
fn expected(model: Model) -> [Instruction; 6] {
    let start = Instruction {
        ticks: 0,
        pc: 0x100,
        opcode: 0x3e,
        sp: 0xfffe,
        a: if model == Model::Dmg { 1 } else { 0x11 },
        f: 0xb0,
        b: 0,
        c: 0x13,
        d: 0,
        e: 0xd8,
        h: 1,
        l: 0x4d,
    };
    let add = Instruction {
        ticks: 8,
        pc: 0x102,
        opcode: 0xc6,
        a: 15,
        ..start
    };
    let swap = Instruction {
        ticks: 16,
        pc: 0x104,
        opcode: 0xcb37,
        a: 16,
        f: 0x20,
        ..add
    };
    let load = Instruction {
        ticks: 24,
        pc: 0x106,
        opcode: 6,
        a: 1,
        f: 0,
        ..swap
    };
    let branch = Instruction {
        ticks: 32,
        pc: 0x108,
        opcode: 0x18,
        b: 0x42,
        ..load
    };
    [
        start,
        add,
        swap,
        load,
        branch,
        Instruction {
            ticks: 44,
            ..branch
        },
    ]
}

fn trace(model: Model, rom: &[u8], records: &[Instruction]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new(), model, rom, records.len() as u32).unwrap();
    for &record in records {
        writer.push(record).unwrap();
    }
    writer.finish().unwrap()
}

fn diff(a: &[u8], b: &[u8], args: &[&str], status: i32) -> String {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("ref.rft"), a).unwrap();
    fs::write(dir.path().join("test.rft"), b).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir.path())
        .args([
            "diff-trace",
            "--reference",
            "ref.rft",
            "--candidate",
            "test.rft",
        ])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    String::from_utf8(if status == 2 {
        output.stderr
    } else {
        output.stdout
    })
    .unwrap()
}

#[test]
fn instruction_reader_and_writer_keep_the_original_v1_layout() {
    let rows = expected(Model::Dmg);
    let bytes = trace(Model::Dmg, &rom(), &rows);
    assert_eq!(&bytes[..13], b"RFXSM83\x01\x00\x06\x00\x00\x00");
    assert_eq!(bytes.len(), 45 + 6 * 22);
    let header = TraceHeader::new(Format::Instructions, Model::Dmg, &rom(), 6);
    let mut encoded = Vec::new();
    header.write_to(&mut encoded).unwrap();
    assert_eq!(encoded, &bytes[..45]);
    let mut reader = TraceReader::new(bytes.as_slice(), header.file_size()).unwrap();
    assert_eq!(reader.header(), header);
    for row in rows {
        assert_eq!(reader.read().unwrap(), Some(Record::Instruction(row)));
    }
    assert_eq!(reader.read().unwrap(), None);
}

#[test]
fn native_writer_rejects_bad_budgets_and_incomplete_cb_fetches() {
    let start = expected(Model::Dmg)[0];
    assert!(Writer::new(Vec::new(), Model::Dmg, &rom(), 0).is_err());
    let mut writer = Writer::new(Vec::new(), Model::Dmg, &rom(), 2).unwrap();
    assert!(
        writer
            .push(Instruction {
                opcode: 0xcb,
                ..start
            })
            .is_err()
    );
    writer.push(start).unwrap();
    assert!(writer.push(start).is_err());
    assert!(writer.finish().is_err());

    let mut writer = Writer::new(Vec::new(), Model::Dmg, &rom(), 1).unwrap();
    writer.push(start).unwrap();
    assert!(writer.push(Instruction { ticks: 4, ..start }).is_err());
}

#[test]
fn partial_record_write_cannot_be_retried_into_a_successful_trace() {
    use std::io::{self, Write};

    struct FailOnce(usize);
    impl Write for FailOnce {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                self.0 = usize::MAX;
                return Err(io::Error::other("interrupted capture"));
            }
            let n = self.0.min(bytes.len());
            self.0 -= n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // The v1 header and only the first three bytes of the tick count fit.
    let mut writer = Writer::new(FailOnce(45 + 3), Model::Dmg, &rom(), 1).unwrap();
    let rows = expected(Model::Dmg);
    assert_eq!(
        writer.push(rows[0]).unwrap_err().to_string(),
        "interrupted capture"
    );
    let retry = writer.push(rows[1]);
    assert!(writer.finish().is_err());
    assert!(retry.is_err());
}

#[test]
fn stops_at_first_mismatch_with_bounded_history_and_each_changed_field() {
    let mut rows = expected(Model::Dmg);
    let reference = trace(Model::Dmg, &rom(), &rows);
    rows[3].a = 0x10;
    rows[3].f = 0x20;
    rows[3].pc = 0x105;
    rows[4].sp = 0x1000;
    let candidate = trace(Model::Dmg, &rom(), &rows);
    let text = diff(&reference, &candidate, &["--history", "1"], 1);
    assert!(text.contains("before instruction #4"), "{text}");
    assert!(text.contains("#3 t=16 PC=0104 op=CB37"));
    assert!(!text.contains("#2 "));
    assert!(text.contains("PC: 0x0106 vs 0x0105"));
    assert!(text.contains("A: 0x01 vs 0x10"));
    assert!(text.contains("F: 0x00 vs 0x20"));
    assert!(!text.contains("0x1000"));
}

#[test]
fn timing_can_be_ignored_without_masking_later_opcode_differences() {
    let mut rows = expected(Model::Dmg);
    let reference = trace(Model::Dmg, &rom(), &rows);
    rows[1].ticks = 12;
    let candidate = trace(Model::Dmg, &rom(), &rows);
    assert!(diff(&reference, &candidate, &[], 1).contains("T-cycles: 8 vs 12"));
    assert!(diff(&reference, &candidate, &["--ignore-timing"], 0).contains("Matched 6"));
    rows[2].opcode = 0xcb36;
    let candidate = trace(Model::Dmg, &rom(), &rows);
    let text = diff(
        &reference,
        &candidate,
        &["--ignore-timing", "--history", "0"],
        1,
    );
    assert!(text.contains("opcode: 0xCB37 vs 0xCB36"));
    assert!(!text.contains("#2 "));
}

#[test]
fn rejects_wrong_inputs_and_truncated_or_malformed_records() {
    let rows = expected(Model::Dmg);
    let a = trace(Model::Dmg, &rom(), &rows);
    for (bad, reason) in [
        (
            trace(Model::Cgb, &rom(), &rows),
            "different hardware models",
        ),
        (trace(Model::Dmg, &[1; 32768], &rows), "different ROMs"),
        (
            trace(Model::Dmg, &rom(), &rows[..5]),
            "different instruction budgets",
        ),
        (a[..a.len() - 1].to_vec(), "trace length"),
    ] {
        assert!(diff(&a, &bad, &[], 2).contains(reason));
    }
    let mut bad = a.clone();
    bad[45 + 22..45 + 22 + 8].fill(0);
    assert!(diff(&a, &bad, &[], 2).contains("candidate #2"));
}

fn capture_command(dir: &Path, adapter: &Path, model: &str, guest: &[u8]) -> Command {
    fs::write(dir.join("guest.gb"), guest).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir)
        .args(["trace", "--adapter"])
        .arg(adapter)
        .args(["--model", model, "--output", "out.rft", "guest.gb"]);
    cmd
}

fn capture(dir: &Path, adapter: &Path, model: &str) -> Command {
    let mut cmd = capture_command(dir, adapter, model, &rom());
    cmd.args(["--instructions", "6"]);
    cmd
}

fn bus_rom() -> Vec<u8> {
    let mut guest = rom();
    // LD HL,$C000; LD (HL),$0F; SWAP (HL); JR to itself.
    guest[0x100..0x109].copy_from_slice(&[0x21, 0, 0xc0, 0x36, 15, 0xcb, 0x36, 0x18, 0xfe]);
    guest
}

fn events() -> [Event; 13] {
    use Kind::{Fetch, Read, Write};
    [
        (0, Fetch, 0x100, 0x21),
        (4, Read, 0x101, 0),
        (8, Read, 0x102, 0xc0),
        (12, Fetch, 0x103, 0x36),
        (16, Read, 0x104, 15),
        (20, Write, 0xc000, 15),
        (24, Fetch, 0x105, 0xcb),
        (28, Fetch, 0x106, 0x36),
        (32, Read, 0xc000, 15),
        (36, Write, 0xc000, 0xf0),
        (40, Fetch, 0x107, 0x18),
        (44, Read, 0x108, 0xfe),
        (52, Fetch, 0x107, 0x18),
    ]
    .map(|(ticks, kind, address, data)| Event {
        ticks,
        kind,
        address,
        data,
    })
}

fn bus_trace(model: Model, events: &[Event]) -> Vec<u8> {
    let mut writer = bus::Writer::new(Vec::new(), model, &bus_rom(), events.len() as u32).unwrap();
    for &event in events {
        writer.push(event).unwrap();
    }
    writer.finish().unwrap()
}

#[test]
fn bus_writer_checks_budget_first_fetch_and_timing() {
    let start = events()[0];
    assert!(bus::Writer::new(Vec::new(), Model::Dmg, &bus_rom(), 0).is_err());
    let mut writer = bus::Writer::new(Vec::new(), Model::Dmg, &bus_rom(), 2).unwrap();
    assert!(
        writer
            .push(Event {
                kind: Kind::Read,
                ..start
            })
            .is_err()
    );
    assert!(writer.push(Event { ticks: 4, ..start }).is_err());
    writer.push(start).unwrap();
    assert!(writer.push(start).is_err());
    assert!(writer.finish().is_err());
    let mut writer = bus::Writer::new(Vec::new(), Model::Dmg, &bus_rom(), 1).unwrap();
    writer.push(start).unwrap();
    assert!(writer.push(events()[1]).is_err());
}

#[test]
fn bus_diff_reports_each_changed_field_and_uses_reference_history() {
    let mut rows = events();
    let reference = bus_trace(Model::Dmg, &rows);
    rows[8].ticks = 33;
    let candidate = bus_trace(Model::Dmg, &rows);
    assert!(diff(&reference, &candidate, &[], 1).contains("T-cycles: 32 vs 33"));
    assert!(
        diff(&reference, &candidate, &["--ignore-timing"], 0).contains("Matched 13 bus events")
    );
    rows[9].kind = Kind::Read;
    rows[9].address = 0xc001;
    rows[9].data = 15;
    let candidate = bus_trace(Model::Dmg, &rows);
    let text = diff(
        &reference,
        &candidate,
        &["--history", "1", "--ignore-timing"],
        1,
    );
    assert!(text.contains("at bus event #10"));
    assert!(text.contains("#9 t=32 Read address=C000 data=0F"));
    assert!(!text.contains("#8 "));
    assert!(text.contains("kind: Write vs Read"));
    assert!(text.contains("address: 0xC000 vs 0xC001"));
    assert!(text.contains("data: 0xF0 vs 0x0F"));
}

#[test]
fn bus_format_rejects_mixed_and_invalid_traces() {
    let a = bus_trace(Model::Dmg, &events());
    assert_eq!(&a[..8], b"RFXSBUS\x01");
    assert_eq!(a.len(), 45 + 13 * 13);
    assert_eq!(
        &a[45 + 9 * 13..45 + 10 * 13],
        &[36, 0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0xf0, 2, 0]
    );
    let reader = TraceReader::new(a.as_slice(), a.len() as u64).unwrap();
    assert_eq!(reader.header().format, Format::Bus);
    let instructions = trace(Model::Dmg, &bus_rom(), &expected(Model::Dmg));
    assert!(diff(&a, &instructions, &[], 2).contains("instruction and bus traces"));
    let prefix = bus_trace(Model::Dmg, &events()[..7]);
    assert!(diff(&a, &prefix, &[], 2).contains("different bus event budgets"));
    assert!(diff(&a, &a[..a.len() - 1], &[], 2).contains("trace length"));
    for (offset, value, reason) in [
        (11, 1, "first bus event"),
        (13, 0, "T-cycles"),
        (13 + 11, 3, "unknown bus event kind"),
        (13 + 12, 1, "reserved"),
    ] {
        let mut bad = a.clone();
        bad[45 + offset] = value;
        assert!(diff(&a, &bad, &["--ignore-timing"], 2).contains(reason));
    }
}

#[test]
fn capture_requires_exactly_one_positive_budget() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &[][..],
        &["--bus-events", "0"],
        &["--bus-events", "1", "--instructions", "1"],
    ] {
        let output = capture_command(dir.path(), Path::new("missing"), "dmg", &rom())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("--bus-events")
        );
    }
}

#[cfg(unix)]
#[test]
fn synthetic_bus_adapter_receives_exact_arguments_and_only_valid_output_is_published() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let adapter = dir.path().join("adapter");
    fs::write(
        &adapter,
        br#"#!/bin/sh
set -e
test "$*" = 'cgb 13 bus'
cmp guest.gb -
cat records
"#,
    )
    .unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    let expected = bus_trace(Model::Cgb, &events());
    let run = || {
        capture_command(dir.path(), &adapter, "cgb", &bus_rom())
            .args(["--bus-events", "13"])
            .output()
            .unwrap()
    };
    let path = dir.path().join("out.rft");
    let records = dir.path().join("records");
    let mut bad = expected[45..].to_vec();
    *bad.last_mut().unwrap() = 1;
    fs::write(&records, bad).unwrap();
    assert_eq!(run().status.code(), Some(2));
    assert!(!path.exists());
    fs::write(records, &expected[45..]).unwrap();
    let output = run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(path).unwrap(), expected);
}

#[cfg(unix)]
#[test]
fn failed_or_short_capture_is_not_published_and_existing_files_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.rft");
    for executable in ["/usr/bin/false", "/usr/bin/true"] {
        let output = capture(dir.path(), Path::new(executable), "dmg")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(!path.exists());
    }
    fs::write(&path, b"keep").unwrap();
    let output = capture(dir.path(), Path::new("/usr/bin/true"), "dmg")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
#[ignore = "mise run gambatte:trace builds the pinned local adapter"]
fn gambatte() {
    let adapter = std::env::var_os("RETROFLUX_TRACE_ADAPTER").unwrap();
    for (name, model) in [("dmg", Model::Dmg), ("cgb", Model::Cgb)] {
        let dir = tempfile::tempdir().unwrap();
        let output = capture(dir.path(), Path::new(&adapter), name)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let actual = fs::read(dir.path().join("out.rft")).unwrap();
        let expected = trace(model, &rom(), &expected(model));
        assert!(diff(&actual, &expected, &[], 0).contains("Matched 6"));

        let dir = tempfile::tempdir().unwrap();
        let output = capture_command(dir.path(), Path::new(&adapter), name, &bus_rom())
            .args(["--bus-events", "13"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        replay::check_joypad(Path::new(&adapter), name);
        let actual = fs::read(dir.path().join("out.rft")).unwrap();
        let expected = bus_trace(model, &events());
        assert!(diff(&actual, &expected, &[], 0).contains("Matched 13 bus events"));
    }
}

fn inspect(bytes: &[u8], args: &[&str], status: i32) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.rft");
    fs::write(&path, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .arg("inspect-trace")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    String::from_utf8(if status == 2 {
        output.stderr
    } else {
        output.stdout
    })
    .unwrap()
}

#[test]
fn inspect_neutral_bus_preserves_event_numbers_without_inventing_steps() {
    let bytes = bus_trace(Model::Dmg, &events());
    assert_eq!(
        inspect(&bytes, &["--address", "0xc000"], 0),
        "#6 t=20 Write address=C000 data=0F\n#9 t=32 Read address=C000 data=0F\n#10 t=36 Write address=C000 data=F0\n"
    );
    assert_eq!(
        inspect(&bytes, &["--address", "49152", "--kind", "read"], 0),
        "#9 t=32 Read address=C000 data=0F\n"
    );
    assert_eq!(
        inspect(&bytes, &["--address", "0x100", "--kind", "fetch"], 0),
        "#1 t=0 Fetch address=0100 data=21\n"
    );
    assert_eq!(inspect(&bytes, &["--address", "0xe000"], 0), "");
}

#[test]
fn inspect_rejects_invalid_queries_and_incompatible_traces() {
    let bytes = bus_trace(Model::Dmg, &events());
    for address in ["0x10000", "0x", "xyz", "65536"] {
        assert!(inspect(&bytes, &["--address", address], 2).contains("--address"));
    }
    assert!(inspect(&bytes, &[], 2).contains("--address"));
    assert!(inspect(&bytes, &["--address", "0", "--kind", "dma"], 2).contains("--kind"));
    assert!(inspect(&bytes, &["--address", "0", "--frames", "1-2"], 2).contains("recording"));
    let instructions = trace(Model::Dmg, &rom(), &expected(Model::Dmg));
    assert!(inspect(&instructions, &["--address", "0"], 2).contains("bus trace"));
    assert!(inspect(&bytes[0..bytes.len() - 1], &["--address", "0"], 2).contains("length"));
}

#[test]
fn filtered_fetches_skip_unrelated_reads_but_keep_original_positions() {
    let mut rows = events().to_vec();
    let candidate = bus_trace(Model::Dmg, &rows);
    rows.remove(1);
    let reference = bus_trace(Model::Dmg, &rows);
    let args = ["--kind", "fetch", "--history", "1"];
    let text = diff(&reference, &candidate, &args, 0);
    assert!(text.contains("Matched 6 filtered bus events"), "{text}");
    assert!(text.contains("reference 12, candidate 13"));
    assert!(diff(&reference, &candidate, &[], 2).contains("different bus event budgets"));
    rows[5].data = 0x42;
    rows[6].data = 0x43;
    let text = diff(&bus_trace(Model::Dmg, &rows), &candidate, &args, 1);
    assert!(text.contains("filtered bus event #3"), "{text}");
    assert!(
        text.contains("Selected events: reference 6, candidate 6"),
        "{text}"
    );
    assert!(text.contains("#3 t=12 Fetch"));
    assert!(!text.contains("t=0 Fetch"));
    assert!(text.contains("reference: #6 t=24 Fetch address=0105 data=42"));
    assert!(text.contains("candidate: #7 t=24 Fetch address=0105 data=CB"));
    assert!(text.contains("data: 0x42 vs 0xCB"));
    assert!(!text.contains("data=43"));
}

#[test]
fn filtered_read_checks_time_and_data_and_intersects_both_filters() {
    let mut rows = events();
    let reference = bus_trace(Model::Dmg, &rows);
    rows[1].data = 1;
    rows[5].data = 1;
    rows[8].ticks = 33;
    let candidate = bus_trace(Model::Dmg, &rows);
    assert!(diff(&reference, &candidate, &[], 1).contains("at bus event #2"));
    assert!(diff(&reference, &candidate, &["--address", "49152"], 1).contains("reference: #6"));
    let args = ["--address", "0xc000", "--kind", "read", "--ignore-timing"];
    assert!(diff(&reference, &candidate, &args[..4], 1).contains("T-cycles: 32 vs 33"));
    assert!(diff(&reference, &candidate, &args, 0).contains("Matched 1 filtered bus event"));
    rows[8].data = 2;
    assert!(
        diff(&reference, &bus_trace(Model::Dmg, &rows), &args, 1).contains("data: 0x0F vs 0x02")
    );
}

#[test]
fn filtered_diff_distinguishes_extra_events_on_either_side_from_no_evidence() {
    let full = bus_trace(Model::Dmg, &events());
    let args = ["--kind", "write"];
    for end in [5, 9] {
        let prefix = bus_trace(Model::Dmg, &events()[..end]);
        for (a, b, side) in [(&full, &prefix, "reference"), (&prefix, &full, "candidate")] {
            let text = diff(a, b, &args, 1);
            assert!(text.contains(&format!("{side}: #{} ", end + 1)), "{text}");
            assert!(text.contains("no more selected events"));
        }
    }
    let mut rows = events();
    rows[9].kind = Kind::Read;
    let text = diff(&full, &bus_trace(Model::Dmg, &rows), &args, 1);
    assert!(text.contains("reference: #10 t=36 Write"));
    assert!(text.contains("candidate: no more selected events"));
    assert!(diff(&full, &full, &["--address", "0xff41"], 2).contains("no selected bus events"));
}

#[test]
fn filtered_diff_rejects_invalid_filters_incompatible_traces_and_corrupt_tails() {
    let bytes = bus_trace(Model::Dmg, &events());
    for args in [
        ["--kind", "dma"],
        ["--address", "0x10000"],
        ["--address", "xyz"],
    ] {
        assert!(diff(&bytes, &bytes, &args, 2).contains(args[0]));
    }
    let args = ["--kind", "write"];
    let instructions = trace(Model::Dmg, &rom(), &expected(Model::Dmg));
    assert!(diff(&instructions, &instructions, &args, 2).contains("bus trace"));
    assert!(diff(&bytes, &instructions, &args, 2).contains("instruction and bus traces"));
    let other_model = bus_trace(Model::Cgb, &events());
    assert!(diff(&bytes, &other_model, &args, 2).contains("different hardware models"));
    let mut other_rom = bytes.clone();
    other_rom[13] ^= 1;
    assert!(diff(&bytes, &other_rom, &args, 2).contains("different ROMs"));
    let mut bad = bytes.clone();
    *bad.last_mut().unwrap() = 1;
    assert!(diff(&bytes, &bad, &args, 2).contains("candidate #13"));
    let prefix = bus_trace(Model::Dmg, &events()[..5]);
    assert!(diff(&bad, &prefix, &args, 2).contains("reference #13"));
}

use std::fs;
use std::path::Path;
use std::process::Command;

use retroflux_trace::sm83::{Instruction, Model, Writer};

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
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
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

fn capture(dir: &Path, adapter: &Path, model: &str) -> Command {
    fs::write(dir.join("guest.gb"), rom()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
    cmd.current_dir(dir)
        .args(["trace", "--adapter"])
        .arg(adapter)
        .args([
            "--model",
            model,
            "--instructions",
            "6",
            "--output",
            "out.rft",
            "guest.gb",
        ]);
    cmd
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
    }
}

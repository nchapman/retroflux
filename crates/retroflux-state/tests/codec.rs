use retroflux_state::{Kind, Reader, Result, State, Writer, decode, encode};

#[test]
fn portable_bits_no_implicit_headers() -> Result<()> {
    let mut bytes = [0; 9];
    let mut w = Writer::new(&mut bytes);
    w.write(&[-2i16, 0x1234])?;
    w.write(&true)?;
    w.write(&(-0.0f32))?;
    w.finish()?;
    assert_eq!(bytes, [254, 255, 0x34, 0x12, 1, 0, 0, 0, 128]);
    let mut r = Reader::new(&bytes);
    assert_eq!(r.read::<[i16; 2]>()?, [-2, 0x1234]);
    assert!(r.read::<bool>()?);
    assert_eq!(r.read::<f32>()?.to_bits(), 0x80000000);
    r.finish()
}

#[test]
fn rejects_wrong_lengths_before_output() {
    for len in [0, 1, 3] {
        let mut bytes = vec![0xaa; len];
        let err = encode(&5u16, &mut bytes).unwrap_err();
        assert_eq!(bytes, vec![0xaa; len]);
        assert_eq!(err, decode::<u16>(&bytes).unwrap_err());
        if len < 2 {
            assert_eq!(
                err.kind,
                Kind::Short {
                    needed: 2,
                    remaining: len
                }
            );
        } else {
            assert_eq!(err.kind, Kind::Trailing(1));
            assert_eq!(err.offset, 2);
        }
    }
}

#[test]
fn malformed_fields_report_absolute_offsets_and_context() {
    let mut r = Reader::new(&[1, 0, 0, 2]);
    let err = r
        .section("mix", 4, |r| {
            r.version(1)?;
            r.section("flags", 2, |r| r.read::<[bool; 2]>())
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "mix: flags: byte 3: invalid bool: 2");
    let err = Reader::new(&[2, 0]).version(1).unwrap_err();
    assert_eq!(
        err.kind,
        Kind::Version {
            expected: 1,
            found: 2
        }
    );
    let err = Reader::new(&[200]).tag::<i8>("mode").unwrap_err();
    assert_eq!(
        err.kind,
        Kind::Invalid {
            field: "mode",
            value: 200
        }
    );
}

#[test]
fn cursor_overflow_does_not_advance_the_reader() -> Result<()> {
    let mut r = Reader::new(&[0]);
    r.bytes(1)?;
    assert_eq!(r.bytes(usize::MAX).unwrap_err().kind, Kind::Overflow);
    r.finish()
}

#[test]
fn explicit_padding_overwrites_only_the_reserved_bytes() -> Result<()> {
    let mut bytes = vec![0xff; 16_386];
    let mut w = Writer::new(&mut bytes);
    w.write(&1u8)?;
    w.zeros(16_384)?;
    w.write(&2u8)?;
    w.zeros(0)?;
    w.finish()?;
    assert_eq!(bytes[0], 1);
    assert!(bytes[1..16_385].iter().all(|&b| b == 0));
    assert_eq!(bytes[16_385], 2);
    Ok(())
}

#[test]
fn rejected_padding_does_not_write_or_advance_inside_a_section() -> Result<()> {
    let mut bytes = [0xff; 5];
    let mut w = Writer::new(&mut bytes);
    w.write(&1u8)?;
    let err = w
        .section("audio", 3, |w| {
            w.write(&2u8)?;
            assert_eq!(w.zeros(usize::MAX).unwrap_err().kind, Kind::Overflow);
            assert_eq!(w.position(), 2);
            let result = w.zeros(3);
            assert_eq!(w.position(), 2);
            result
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "audio: byte 2: need 3 bytes, 2 left");
    assert_eq!(bytes, [1, 2, 0xff, 0xff, 0xff]);
    Ok(())
}

#[test]
fn a_bad_component_cannot_consume_its_neighbor() {
    #[derive(Debug)]
    struct Bad;
    impl State for Bad {
        const SIZE: usize = 1;
        fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
            w.bytes(&[0, 1])
        }
        fn decode(_: &mut Reader<'_>) -> Result<Self> {
            Ok(Bad)
        }
    }
    let mut bytes = [42; 2];
    let err = Writer::new(&mut bytes).write(&Bad).unwrap_err();
    assert_eq!(
        err.kind,
        Kind::Short {
            needed: 2,
            remaining: 1
        }
    );
    assert_eq!(bytes, [42; 2]);
    let err = Reader::new(&bytes).read::<Bad>().unwrap_err();
    assert_eq!(err.kind, Kind::Trailing(1));
}

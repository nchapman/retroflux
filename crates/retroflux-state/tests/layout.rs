use retroflux_state::{
    Error, Kind, Reader, Writer, state_fields, state_record, state_slice, state_tags,
};

mod fixed {
    use super::*;
    use retroflux_state::Result;

    state_fields!(Field, Error, const SIZE, save, load);

    #[test]
    fn nested_arrays_match_owned_state_bytes() -> Result<()> {
        let samples = [[-2i16, 0x1234], [0, i16::MIN]];
        let mut expected = [0; <[[i16; 2]; 2] as Field>::SIZE];
        retroflux_state::encode(&samples, &mut expected)?;
        let mut bytes = [0; 8];
        let mut writer = Writer::new(&mut bytes);
        samples.save(&mut writer)?;
        writer.finish()?;
        assert_eq!(bytes, expected);
        let mut candidate = [[0i16; 2]; 2];
        let mut reader = Reader::new(&expected);
        candidate.load(&mut reader)?;
        reader.finish()?;
        assert_eq!(candidate, samples);
        Ok(())
    }

    impl Field for usize {
        const SIZE: usize = 1;
        fn save(&self, dst: &mut Writer<'_>) -> Result<()> {
            dst.write(&u8::try_from(*self).map_err(|_| Error::new(dst.position(), Kind::Overflow))?)
        }
        fn load(&mut self, src: &mut Reader<'_>) -> Result<()> {
            *self = src.read::<u8>()?.into();
            Ok(())
        }
    }

    #[derive(Debug, PartialEq)]
    enum Lamp {
        On,
        Off,
    }
    state_tags!(Field, Error, const SIZE, save, load; Lamp { Off = 11, On = 3 });

    struct Panel {
        lamp: Lamp,
        index: usize,
        scratch: String,
    }
    macro_rules! record {
        ($($layout:tt)*) => {
            state_record!(crate::fixed::Field, Error, const SIZE, save, load; $($layout)*);
        };
    }
    record!(Panel { index, lamp } skip { scratch, #[cfg(any())] absent });

    #[test]
    fn fixed_layout_is_exhaustive_but_scratch_is_not_serialized() -> Result<()> {
        let mut candidate = Panel {
            lamp: Lamp::On,
            index: 24,
            scratch: "loaded".into(),
        };
        let mut bytes = [0; Panel::SIZE];
        let mut writer = Writer::new(&mut bytes);
        candidate.save(&mut writer)?;
        writer.finish()?;
        assert_eq!(bytes, [24, 3]);
        let mut reader = Reader::new(&[6, 11]);
        candidate.load(&mut reader)?;
        reader.finish()?;
        assert_eq!(candidate.index, 6);
        assert_eq!(candidate.lamp, Lamp::Off);
        assert_eq!(candidate.scratch, "loaded");

        let mut reader = Reader::new(&[0, 1, 0]);
        reader.bytes(1)?;
        let err = reader
            .section("panel", Panel::SIZE, |r| candidate.load(r))
            .unwrap_err();
        assert_eq!(err.to_string(), "panel: byte 2: invalid Lamp: 0");
        assert_eq!(candidate.lamp, Lamp::Off);
        candidate.index = 256;
        assert_eq!(
            candidate
                .save(&mut Writer::new(&mut bytes))
                .unwrap_err()
                .kind,
            Kind::Overflow
        );
        Ok(())
    }
}

mod loaded {
    use super::*;
    type Failure = Box<dyn std::error::Error>;
    type Result<T> = std::result::Result<T, Failure>;
    state_fields!(Field, Failure, fn size, put, read_field);

    impl Field for usize {
        fn size(&self) -> usize {
            4
        }
        fn put(&self, dst: &mut Writer<'_>) -> Result<()> {
            Ok(dst.write(&u32::try_from(*self)?)?)
        }
        fn read_field(&mut self, src: &mut Reader<'_>) -> Result<()> {
            *self = usize::try_from(src.read::<u32>()?)?;
            Ok(())
        }
    }
    impl Field for Vec<u8> {
        state_slice!(Field, Failure, fn size, put, read_field; u8);
    }
    impl<T: Field> Field for Box<[T]> {
        state_slice!(Field, Failure, fn size, put, read_field; T);
    }
    impl<T: Field, const N: usize> Field for Box<[T; N]> {
        state_slice!(Field, Failure, fn size, put, read_field; T);
    }

    #[test]
    fn runtime_arrays_sum_actual_widths_without_length_prefixes() -> Result<()> {
        let mut rows = [vec![], vec![0u8; 3], vec![0u8; 1]];
        let mut words: Box<[i16]> = vec![0; 2].into_boxed_slice();
        let bytes = [1, 2, 3, 4, 0xfe, 0xff, 0x34, 0x12];
        let mut reader = Reader::new(&bytes);
        rows.read_field(&mut reader)?;
        words.read_field(&mut reader)?;
        reader.finish()?;
        assert_eq!(rows, [vec![], vec![1, 2, 3], vec![4]]);
        assert_eq!(*words, [-2, 0x1234]);
        let mut output = vec![0; rows.size() + words.size()];
        let mut writer = Writer::new(&mut output);
        rows.put(&mut writer)?;
        words.put(&mut writer)?;
        writer.finish()?;
        assert_eq!(output, bytes);
        Ok(())
    }

    #[test]
    fn short_byte_blocks_are_not_partially_copied() {
        let mut block = Box::new([9u8; 3]);
        let mut reader = Reader::new(&[1, 2]);
        let err = block.read_field(&mut reader).unwrap_err();
        assert_eq!(err.to_string(), "byte 0: need 3 bytes, 2 left");
        assert_eq!(*block, [9; 3]);
        let mut output = [0; 2];
        assert!(block.put(&mut Writer::new(&mut output)).is_err());
        assert_eq!(output, [0; 2]);
    }

    enum Side {
        Left,
        Right,
    }
    state_tags!(Field, Failure, fn size, put, read_field;
        Side { Left = 7, Right = 99 } invalid "bad side".into());
    state_record!(Field, Failure, fn size, put, read_field;
        (Side, usize) { 1, 0 } skip { .. });

    struct Tape {
        data: Vec<u8>,
        head: (Side, usize),
    }
    state_record!(Field, Failure, fn size, put, read_field;
        Tape { head, data } check |t| t.head.1 < t.data.len() => "outside tape".into());

    #[test]
    fn runtime_width_uses_candidate_storage_and_checks_after_decode() -> Result<()> {
        let mut tape = Tape {
            data: vec![0; 2],
            head: (Side::Left, 0),
        };
        let allocation = tape.data.as_ptr();
        let bytes = [1, 0, 0, 0, 99, 255, 254];
        let mut reader = Reader::new(&bytes);
        tape.read_field(&mut reader)?;
        reader.finish()?;
        assert_eq!(tape.data.as_ptr(), allocation);
        assert_eq!(tape.data, [255, 254]);
        assert!(matches!(tape.head, (Side::Right, 1)));
        let mut output = vec![0; tape.size()];
        let mut writer = Writer::new(&mut output);
        tape.put(&mut writer)?;
        writer.finish()?;
        assert_eq!(output, bytes);
        tape.data.push(0);
        assert_eq!(tape.size(), 8);
        Ok(())
    }

    #[test]
    fn reject_bad_fields_and_loaded_length_mismatches_before_commit() {
        let load = |bytes: &[u8]| -> Result<()> {
            let mut tape = Tape {
                data: vec![0; 2],
                head: (Side::Left, 0),
            };
            let mut reader = Reader::new(bytes);
            tape.read_field(&mut reader)?;
            Ok(reader.finish()?)
        };
        for (bytes, expected) in [
            (&[2, 0, 0, 0, 7, 1, 2][..], "outside tape"),
            (&[1, 0, 0, 0, 8, 1, 2], "bad side"),
            (&[1, 0, 0, 0, 7, 1], "byte 5: need 2 bytes, 1 left"),
            (&[1, 0, 0, 0, 7, 1, 2, 3], "byte 7: 1 unused bytes"),
        ] {
            assert_eq!(load(bytes).unwrap_err().to_string(), expected);
        }
    }
}

use retroflux_state::{Error, Kind, Reader, Result, State, Writer, decode, encode};

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
enum Mode {
    Hold = 0,
    Loop = 1,
}

impl TryFrom<u8> for Mode {
    type Error = ();

    fn try_from(value: u8) -> std::result::Result<Self, ()> {
        match value {
            0 => Ok(Self::Hold),
            1 => Ok(Self::Loop),
            _ => Err(()),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Voice {
    mode: Mode,
    enabled: bool,
    levels: [i16; 2],
}

impl State for Voice {
    const SIZE: usize = u8::SIZE + bool::SIZE + <[i16; 2]>::SIZE;

    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&(self.mode as u8))?;
        w.write(&self.enabled)?;
        w.write(&self.levels)
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            mode: r.tag("mode")?,
            enabled: r.read()?,
            levels: r.read()?,
        })
    }
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    voice: Voice,
    step: u16,
}

const VERSION: u16 = 1;

impl State for Snapshot {
    const SIZE: usize = u16::SIZE + Voice::SIZE + u16::SIZE;

    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.version(VERSION)?;
        w.section("voice", Voice::SIZE, |w| w.write(&self.voice))?;
        w.write(&self.step)
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.version(VERSION)?;
        Ok(Self {
            voice: r.section("voice", Voice::SIZE, |r| r.read())?,
            step: r.read()?,
        })
    }
}

struct Sequencer {
    steps_in_loaded_track: u16,
    live: Snapshot,
}

impl Sequencer {
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let next: Snapshot = decode(bytes)?;
        if next.step >= self.steps_in_loaded_track {
            return Err(Error::new(
                Snapshot::SIZE - u16::SIZE,
                Kind::Invariant("step outside track"),
            ));
        }
        self.live = next;
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut machine = Sequencer {
        steps_in_loaded_track: 8,
        live: Snapshot {
            voice: Voice {
                mode: Mode::Loop,
                enabled: true,
                levels: [-12, 45],
            },
            step: 5,
        },
    };
    let mut bytes = [0; Snapshot::SIZE];
    encode(&machine.live, &mut bytes)?;
    machine.live.step = 0;
    machine.restore(&bytes)?;
    assert_eq!(machine.live.step, 5);

    machine.live.voice.enabled = false;
    bytes[Snapshot::SIZE - 2] = 8;
    assert!(matches!(
        machine.restore(&bytes).unwrap_err().kind,
        Kind::Invariant(_)
    ));
    assert!(!machine.live.voice.enabled);
    assert_eq!(machine.live.step, 5);
    Ok(())
}

#[test]
fn restore_validates_before_commit() -> Result<()> {
    main()
}

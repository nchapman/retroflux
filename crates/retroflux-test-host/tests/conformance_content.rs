#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::cell::Cell;
use std::io::Read;

use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, CoreOption, Emulator, FirmwareRequirement, FrameContext, Geometry,
    Load, LoadConfig, LoadContent, StateSupport, Step, Subsystem, SubsystemContent, SubsystemInput,
    SubsystemMemory, SubsystemSlot,
};
use retroflux_test_host::conformance::{Checks, Frame, Reset};

struct Image {
    ticks: u8,
    regions: [usize; 2],
    rejected: bool,
}

impl Emulator for Image {
    const INFO: CoreInfo = CoreInfo {
        name: "Image",
        version: "1",
        extensions: &["img"],
        supports_no_content: false,
    };
    const NEED_FULLPATH: bool = true;
    const OPTIONS: &'static [CoreOption] =
        &[CoreOption::new("speed", "Speed", "slow", &["slow", "fast"])];
    const FIRMWARE: &'static [FirmwareRequirement] =
        &[FirmwareRequirement::required("boot.bin", 1)];
    const SUBSYSTEMS: &'static [Subsystem] = &[Subsystem {
        id: 7,
        ident: "link",
        description: "Link",
        slots: &[
            SubsystemSlot {
                description: "Cart",
                extensions: &["bin"],
                required: true,
                need_fullpath: false,
                block_extract: false,
                memory: &[],
            },
            SubsystemSlot {
                description: "Disk",
                extensions: &["img"],
                required: true,
                need_fullpath: true,
                block_extract: false,
                memory: &[
                    SubsystemMemory {
                        id: 300,
                        extension: "sav",
                    },
                    SubsystemMemory {
                        id: 256,
                        extension: "rtc",
                    },
                ],
            },
        ],
    }];
    const STATE_BYTES: usize = 2;
    const STATE_SUPPORT: StateSupport = StateSupport::Deterministic;

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let LoadContent::Path(mut image) = content else {
            return Err("expected a file".into());
        };
        let options = config.options();
        assert_eq!(options, [("speed", "fast")]);
        assert_eq!(config.firmware("boot.bin"), Some(&[1][..]));
        assert!(image.source.ends_with("disk.img"));
        let mut header = [0];
        image.file.read_exact(&mut header)?;
        assert_eq!(header, [8]);
        Ok(Self {
            ticks: 0,
            regions: [0, 0],
            rejected: false,
        })
    }

    fn load_subsystem(
        id: u32,
        inputs: Vec<SubsystemContent<'_>>,
        config: LoadConfig<'_>,
    ) -> Result<Self, CoreError> {
        assert_eq!(id, 7);
        let mut slots = inputs.into_iter();
        let Some(SubsystemContent::Bytes([cart])) = slots.next() else {
            panic!("missing cart")
        };
        let Some(SubsystemContent::Path(image)) = slots.next() else {
            panic!("missing disk")
        };
        let mut machine = Self::load(LoadContent::Path(image), config)?;
        // Faulty carts vary the active region or its size across two loads.
        thread_local! { static ALTERNATE: Cell<bool> = const { Cell::new(false) }; }
        let alternate = ALTERNATE.with(|flag| flag.replace(!flag.get()));
        machine.regions = match (cart, alternate) {
            (4, _) => [2, 1],
            (0, false) => [1, 0],
            (0, true) => [0, 1],
            (1, _) => [1 + usize::from(alternate), 1],
            _ => panic!("unexpected cart"),
        };
        Ok(machine)
    }

    fn subsystem_memory_bytes(&self, id: u32) -> usize {
        match id {
            300 => self.regions[0],
            256 => self.regions[1],
            _ => panic!("unexpected region"),
        }
    }

    fn init_subsystem_memory(&self, _: u32, bytes: &mut [u8]) {
        bytes.fill(5);
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.ticks = 0;
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if self.regions != [0, 0] {
            let save = frame.subsystem_memory(300).unwrap();
            assert_eq!(save[0].get(), 5);
            save[1].set(save[1].get() + 1);
            let rtc = &frame.subsystem_memory(256).unwrap()[0];
            rtc.set(if self.rejected { 0 } else { rtc.get() + 2 });
        }
        self.ticks += 1;
        Ok(Step::Continue)
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&[42, self.ticks]);
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes[0] != 42 {
            self.rejected = bytes[0] == 1;
            return Err("invalid header".into());
        }
        self.ticks = bytes[1];
        Ok(())
    }
}

fn configured(load: Load<'_>) -> Load<'_> {
    load.options(&[("speed", "fast")])
        .firmware(&[("boot.bin", &[1])])
}

#[test]
fn file_loads_reopen_with_options_firmware_and_component_saves() -> Result<(), CoreError> {
    let dir = support::TestDir::new("conformance");
    let path = dir.0.join("disk.img");
    std::fs::write(&path, [8])?;
    let inputs = [
        SubsystemInput::Bytes(&[4]),
        SubsystemInput::Path(path.clone()),
    ];
    let route = [Frame::default(); 3];
    let path_checks = Checks::<Image>::new(configured(Load::path(&path)), &route).with_state();
    let link = Checks::<Image>::new(configured(Load::subsystem(7, &inputs)), &route).with_state();
    for checks in [&path_checks, &link] {
        checks.cold()?;
        checks.reset(1, Reset::KeepPersistence)?;
        checks.restore(1)?;
        checks.rejects_corruption(1, |bytes| bytes[0] = 0)?;
    }
    link.restore_with_newer_persistence(1, 3)?;
    link.rollback(1, &[Frame([1; retroflux_recording::FRAME_BYTES])])?;
    let error = link
        .rejects_corruption(1, |bytes| bytes[0] = 1)
        .unwrap_err()
        .to_string();
    assert!(error.contains("frame 2: subsystem memory 256"), "{error}");
    std::fs::remove_file(&path)?;
    assert!(path_checks.cold().is_err());
    assert!(link.cold().is_err());
    Ok(())
}

#[test]
fn subsystem_layout_checks_ids_and_lengths_before_playback() -> Result<(), CoreError> {
    let dir = support::TestDir::new("layout");
    let path = dir.0.join("disk.img");
    std::fs::write(&path, [8])?;
    for cart in [[0], [1]] {
        let inputs = [
            SubsystemInput::Bytes(&cart),
            SubsystemInput::Path(path.clone()),
        ];
        let error =
            Checks::<Image>::new(configured(Load::subsystem(7, &inputs)), &[Frame::default()])
                .with_state()
                .cold()
                .unwrap_err()
                .to_string();
        assert!(
            error.contains("cold frame 0: subsystem memory layout differs"),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn benchmark_reopens_the_configured_image_and_rejects_subsystems() -> Result<(), CoreError> {
    use retroflux_test_host::bench::{Inputs, replay_digest, run};

    let dir = support::TestDir::new("benchmark");
    let path = dir.0.join("disk.img");
    std::fs::write(&path, [8])?;
    let load = configured(Load::path(&path));
    let route = [Frame::default(); 3];
    let inputs = Inputs::Replay(&route);
    let report = run::<Image>("disk", load, inputs)?;
    assert_eq!(report.digest, replay_digest::<Image>("disk", load, &route)?);
    assert!(run::<Image>("disk", load.options(&[("speed", "invalid")]), inputs).is_err());
    assert!(replay_digest::<Image>("disk", Load::path(&path), &route).is_err());

    let slots = [SubsystemInput::Bytes(&[4]), SubsystemInput::Path(path)];
    let link = configured(Load::subsystem(7, &slots));
    for error in [
        run::<Image>("link", link, inputs).unwrap_err(),
        replay_digest::<Image>("link", link, &route).unwrap_err(),
    ] {
        assert!(error.to_string().contains("subsystem memory"), "{error}");
    }
    Ok(())
}

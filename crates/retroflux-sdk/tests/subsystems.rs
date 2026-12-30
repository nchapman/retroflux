#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::io::Read;

use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, CoreOption, Emulator, FirmwareRequirement, FrameContext, Geometry,
    Load, LoadConfig, LoadContent, NativeSession, Step, Subsystem, SubsystemContent,
    SubsystemInput::*, SubsystemMemory, SubsystemSlot,
};

const MAIN: SubsystemSlot = SubsystemSlot {
    description: "Primary",
    extensions: &["bin"],
    required: true,
    need_fullpath: false,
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
};
const LINK: Subsystem = Subsystem {
    description: "Link cable",
    ident: "link",
    id: 3,
    slots: &[
        MAIN,
        SubsystemSlot {
            description: "Secondary",
            required: false,
            need_fullpath: true,
            extensions: &["img"],
            memory: &[SubsystemMemory {
                id: 257,
                extension: "sav",
            }],
            ..MAIN
        },
    ],
};

struct Link([u8; 4]);
impl Emulator for Link {
    const INFO: CoreInfo = CoreInfo {
        name: "Link",
        version: "1",
        extensions: &[],
        supports_no_content: false,
    };
    const SUBSYSTEMS: &'static [Subsystem] = &[LINK];
    const STATE_SUPPORT: retroflux_sdk::StateSupport = retroflux_sdk::StateSupport::Deterministic;
    const STATE_BYTES: usize = 4;
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&self.0);
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.0.copy_from_slice(bytes);
        Ok(())
    }
    const OPTIONS: &'static [CoreOption] =
        &[CoreOption::new("speed", "Speed", "slow", &["slow", "fast"])];
    const FIRMWARE: &'static [FirmwareRequirement] =
        &[FirmwareRequirement::required("boot.bin", 1)];
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Err("ordinary load".into())
    }
    fn load_subsystem(
        id: u32,
        mut content: Vec<SubsystemContent<'_>>,
        config: LoadConfig<'_>,
    ) -> Result<Self, CoreError> {
        assert_eq!(id, 3);
        let [SubsystemContent::Bytes(main), other] = content.as_mut_slice() else {
            panic!("invalid slots")
        };
        let mut data = [
            main[0],
            0,
            config.firmware("boot.bin").unwrap()[0],
            u8::from(config.option("speed") == Some("fast")),
        ];
        if let SubsystemContent::Path(image) = other {
            assert!(image.source.is_absolute() && image.source.ends_with("second.IMG"));
            image.file.read_exact(&mut data[1..2])?;
        } else {
            assert!(matches!(other, SubsystemContent::Missing));
        }
        Ok(Self(data))
    }
    fn subsystem_memory_bytes(&self, id: u32) -> usize {
        match id {
            300 => 4,
            256 if self.0[0] == 255 => usize::MAX,
            256 | 257 => 1,
            _ => panic!("unexpected region"),
        }
    }
    fn init_subsystem_memory(&self, id: u32, bytes: &mut [u8]) {
        if id == 300 {
            bytes.copy_from_slice(&self.0);
        }
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 44100.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
}

type Session = NativeSession<Link>;
const BOOT: &[(&str, &[u8])] = &[("boot.bin", &[8])];

#[test]
fn configured_mixed_inputs_have_independent_ordered_storage() {
    let dir = support::TestDir::new("link");
    let path = dir.0.join("second.IMG");
    std::fs::write(&path, [7]).unwrap();
    let session = Session::load(
        Load::subsystem(3, &[Bytes(&[6]), Path(path)])
            .options(&[("speed", "fast")])
            .firmware(BOOT),
    )
    .unwrap();
    let regions: Vec<_> = session.subsystem_memory().collect();
    assert_eq!(
        regions.iter().map(|r| r.0).collect::<Vec<_>>(),
        [300, 256, 257]
    );
    assert!(
        regions[0]
            .1
            .iter()
            .map(std::cell::Cell::get)
            .eq([6, 7, 8, 1])
    );
    regions[1].1[0].set(42);
    assert_eq!(regions[2].1[0].get(), 0);
    assert_eq!(session.subsystem_memory().nth(1).unwrap().1[0].get(), 42);
    let solo = Session::load(Load::subsystem(3, &[Bytes(&[6]), Missing]).firmware(BOOT)).unwrap();
    assert!(solo.subsystem_memory().map(|r| r.0).eq([300, 256]));
    assert!(
        solo.subsystem_memory()
            .next()
            .unwrap()
            .1
            .iter()
            .map(std::cell::Cell::get)
            .eq([6, 0, 8, 0])
    );
}

#[test]
fn temporary_states_include_only_active_components_in_declaration_order() {
    use retroflux_sdk::StateContext;
    let mut session =
        Session::load(Load::subsystem(3, &[Bytes(&[6]), Missing]).firmware(BOOT)).unwrap();
    let mut bytes = vec![0; session.state_bytes_for(StateContext::Rollback)];
    session.subsystem_memory().nth(1).unwrap().1[0].set(9);
    session
        .serialize_for(StateContext::Rollback, &mut bytes)
        .unwrap();
    assert_eq!(bytes, [6, 0, 8, 0, 6, 0, 8, 0, 9]);
    session.subsystem_memory().nth(1).unwrap().1[0].set(42);
    session.unserialize(&bytes[..4]).unwrap();
    assert_eq!(session.subsystem_memory().nth(1).unwrap().1[0].get(), 42);
    session
        .unserialize_for(StateContext::Rollback, &bytes)
        .unwrap();
    assert_eq!(session.subsystem_memory().nth(1).unwrap().1[0].get(), 9);
}

#[test]
fn invalid_selections_files_and_region_sizes_fail_load() {
    let valid = [Bytes(&[1]), Missing];
    assert!(Session::load(Load::subsystem(4, &valid).firmware(BOOT)).is_err());
    assert!(Session::load(Load::subsystem(3, &valid)).is_err());
    assert!(
        Session::load(
            Load::subsystem(3, &valid)
                .options(&[("speed", "bad")])
                .firmware(BOOT)
        )
        .is_err()
    );
    for invalid in [
        vec![Missing, Missing],
        vec![Bytes(&[1])],
        vec![Bytes(&[1]), Bytes(&[2])],
        vec![Path("one.bin".into()), Missing],
        vec![Bytes(&[1]), Path("relative.img".into())],
        vec![Bytes(&[255]), Missing],
    ] {
        assert!(Session::load(Load::subsystem(3, &invalid).firmware(BOOT)).is_err());
    }
}

#[test]
fn ordinary_and_subsystem_extensions_use_the_same_rules() {
    for slots in [
        &[SubsystemSlot {
            extensions: &["", "bin"],
            ..MAIN
        }][..],
        &[SubsystemSlot {
            extensions: &["   "],
            ..MAIN
        }],
        &[SubsystemSlot {
            extensions: &["a\0b"],
            ..MAIN
        }],
        &[SubsystemSlot {
            extensions: &["rom|bin"],
            ..MAIN
        }],
    ] {
        assert!(
            CoreInfo {
                extensions: slots[0].extensions,
                ..Link::INFO
            }
            .validate()
            .is_err()
        );
        assert!(Subsystem::validate_all(&[Subsystem { slots, ..LINK }]).is_err());
    }
}

#[test]
fn declarations_reject_collisions_reserved_ids_and_invalid_strings() {
    assert!(Subsystem::validate_all(&[LINK, LINK]).is_err());
    for mode in [
        Subsystem {
            ident: "Bad",
            ..LINK
        },
        Subsystem {
            description: "bad\0label",
            ..LINK
        },
        Subsystem { slots: &[], ..LINK },
        Subsystem {
            slots: &[MAIN, MAIN],
            ..LINK
        },
        Subsystem {
            slots: &[SubsystemSlot {
                memory: &[SubsystemMemory {
                    id: 2,
                    extension: "sav",
                }],
                ..MAIN
            }],
            ..LINK
        },
        Subsystem {
            slots: &[SubsystemSlot {
                memory: &[SubsystemMemory {
                    id: 300,
                    extension: "../sav",
                }],
                ..MAIN
            }],
            ..LINK
        },
    ] {
        assert!(Subsystem::validate_all(&[mode]).is_err());
    }
}

#[test]
fn save_extensions_are_unique_per_slot_ignoring_case() {
    assert!(Subsystem::validate_all(&[LINK]).is_ok()); // Both slots use sav.
    let duplicate = Subsystem {
        slots: &[SubsystemSlot {
            memory: &[
                SubsystemMemory {
                    id: 300,
                    extension: "sav",
                },
                SubsystemMemory {
                    id: 301,
                    extension: "SaV",
                },
            ],
            ..MAIN
        }],
        ..LINK
    };
    let error = Subsystem::validate_all(&[duplicate])
        .unwrap_err()
        .to_string();
    for detail in [
        "subsystem 3",
        "link",
        "slot 0",
        "301",
        "SaV",
        "duplicate extension",
    ] {
        assert!(error.contains(detail), "missing {detail}: {error}");
    }
}

#[test]
fn save_extensions_fit_retroarchs_dot_and_terminator() {
    let valid = Subsystem {
        slots: &[SubsystemSlot {
            memory: &[
                SubsystemMemory {
                    id: 300,
                    extension: "1",
                },
                SubsystemMemory {
                    id: 301,
                    extension: "123456789012345678901234567890",
                },
            ],
            ..MAIN
        }],
        ..LINK
    };
    assert!(Subsystem::validate_all(&[valid]).is_ok());
    let truncated = Subsystem {
        slots: &[SubsystemSlot {
            memory: &[SubsystemMemory {
                id: 300,
                extension: "1234567890123456789012345678901",
            }],
            ..MAIN
        }],
        ..LINK
    };
    let error = Subsystem::validate_all(&[truncated])
        .unwrap_err()
        .to_string();
    assert!(error.contains("1–30"), "{error}");
}

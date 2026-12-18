use std::ffi::c_void;

use retroflux_core::{Device, Host};
use retroflux_libretro_sys::*;

use super::{callbacks, copy_text};

/// Core-provided label for one control. Device and control IDs are raw ABI values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDescriptor {
    pub port: u32,
    pub device: u32,
    pub index: u32,
    pub id: u32,
    pub description: String,
}

/// One controller choice for a port, retaining any device subclass bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerType {
    pub port: u32,
    pub id: u32,
    pub description: String,
}

#[derive(Default)]
pub(super) struct InputInfo {
    descriptors: Vec<InputDescriptor>,
    controllers: Vec<ControllerType>,
}

impl InputInfo {
    pub(super) fn descriptors(&self) -> &[InputDescriptor] {
        &self.descriptors
    }

    pub(super) fn controllers(&self) -> &[ControllerType] {
        &self.controllers
    }

    /// The caller guarantees the public header's pointer contract for this command.
    pub(super) unsafe fn command(
        &mut self,
        host: Option<&mut Host<'_>>,
        cmd: u32,
        data: *mut c_void,
    ) -> bool {
        if cmd == RETRO_ENVIRONMENT_GET_INPUT_BITMASKS {
            return true;
        }
        if data.is_null() {
            return false;
        }
        // SAFETY: Non-null data matches the command's output type or terminated
        // input array. Only replace a registration after copying the entire array.
        unsafe {
            match cmd {
                RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE => {
                    if !host.is_some_and(|h| h.av.supports_rumble()) {
                        return false;
                    }
                    data.cast::<retro_rumble_interface>()
                        .write(retro_rumble_interface {
                            set_rumble_state: Some(callbacks::set_rumble_state),
                        });
                }
                RETRO_ENVIRONMENT_GET_INPUT_DEVICE_CAPABILITIES => {
                    let Some(host) = host else { return false };
                    let mut mask = 0u64;
                    for device in host.input.supported_devices() {
                        let id = match device {
                            Device::Joypad => RETRO_DEVICE_JOYPAD,
                            Device::Analog => RETRO_DEVICE_ANALOG,
                            Device::Mouse => RETRO_DEVICE_MOUSE,
                            Device::Keyboard => RETRO_DEVICE_KEYBOARD,
                            Device::Pointer => RETRO_DEVICE_POINTER,
                            Device::LightGun => RETRO_DEVICE_LIGHTGUN,
                        };
                        mask |= 1 << id;
                    }
                    data.cast::<u64>().write(mask);
                }
                RETRO_ENVIRONMENT_GET_INPUT_MAX_USERS => {
                    let Some(users) = host.and_then(|h| h.input.max_users()) else {
                        return false;
                    };
                    data.cast::<u32>().write(users);
                }
                RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => {
                    let Some(entries) = descriptors(data.cast()) else {
                        return false;
                    };
                    self.descriptors = entries;
                }
                RETRO_ENVIRONMENT_SET_CONTROLLER_INFO => {
                    let Some(entries) = controllers(data.cast()) else {
                        return false;
                    };
                    self.controllers = entries;
                }
                _ => return false,
            }
        }
        true
    }
}

// Bound both sentinel scans and the total number of copied controller choices.
const MAX_ITEMS: usize = 4096;

unsafe fn descriptors(raw: *const retro_input_descriptor) -> Option<Vec<InputDescriptor>> {
    let mut entries = Vec::new();
    for i in 0..MAX_ITEMS {
        // SAFETY: The array is readable through the null description. Other
        // fields need not be initialized on that final entry.
        unsafe {
            let item = raw.add(i);
            if (*item).description.is_null() {
                return Some(entries);
            }
            entries.push(InputDescriptor {
                port: (*item).port,
                device: (*item).device,
                index: (*item).index,
                id: (*item).id,
                description: copy_text((*item).description, "input description").ok()?,
            });
        }
    }
    None
}

unsafe fn controllers(raw: *const retro_controller_info) -> Option<Vec<ControllerType>> {
    let mut entries = Vec::new();
    for port in 0..MAX_ITEMS {
        // SAFETY: The array ends in a zeroed port. Each non-null types pointer
        // supplies num_types entries with core-owned C strings during this call.
        unsafe {
            let info = raw.add(port).read();
            if info.types.is_null() {
                return (info.num_types == 0).then_some(entries);
            }
            if info.num_types as usize > MAX_ITEMS - entries.len() {
                return None;
            }
            for i in 0..info.num_types as usize {
                let choice = info.types.add(i).read();
                entries.push(ControllerType {
                    port: port as u32,
                    id: choice.id,
                    description: copy_text(choice.desc, "controller description").ok()?,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use retroflux_core::{
        AudioSink, AvInfo, AvSink, Control, InputSource, RumbleMotor, StereoSample, VideoFrame,
        VideoSink,
    };

    use super::*;
    use crate::loader::{Directories, callbacks, environment::Environment};

    struct Sink;
    impl VideoSink for Sink {
        fn submit_frame(&mut self, _: VideoFrame<'_>) {
            unreachable!()
        }
    }
    impl AudioSink for Sink {
        fn write_samples(&mut self, _: &[StereoSample]) -> usize {
            unreachable!()
        }
    }
    impl AvSink for Sink {
        fn configure(&mut self, _: AvInfo) -> bool {
            unreachable!()
        }
    }
    impl InputSource for Sink {
        fn supported_devices(&self) -> &[Device] {
            &[Device::Joypad, Device::Analog]
        }
        fn max_users(&self) -> Option<u32> {
            Some(3)
        }
        fn poll(&mut self) {
            unreachable!()
        }
        fn state(&self, port: u32, control: Control) -> i16 {
            i16::from(
                port == 2
                    && control.device == Device::Joypad
                    && control.index == 0
                    && matches!(control.id, 0 | 8 | 15),
            )
        }
    }

    #[derive(Default)]
    struct RumbleSink(Vec<(u32, RumbleMotor, u16)>);

    impl AvSink for RumbleSink {
        fn configure(&mut self, _: AvInfo) -> bool {
            unreachable!()
        }

        fn supports_rumble(&self) -> bool {
            true
        }

        fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
            self.0.push((port, motor, strength));
            port == 2
        }
    }

    #[test]
    fn rumble_is_optional_and_routes_to_the_current_host() {
        let mut env = Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            Default::default(),
        )
        .unwrap();
        let mut init = RumbleSink::default();
        let mut run = RumbleSink::default();
        let mut host = Host {
            video: &mut Sink,
            audio: &mut Sink,
            av: &mut Sink,
            input: &mut Sink,
        };
        let mut interface = retro_rumble_interface {
            set_rumble_state: None,
        };
        let mut negotiate = || {
            // SAFETY: The command receives a writable interface during invoke.
            unsafe {
                callbacks::environment(
                    RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE,
                    (&raw mut interface).cast(),
                )
            }
        };
        assert!(!callbacks::invoke(&mut env, Some(&mut host), false, &mut negotiate).unwrap());
        host.av = &mut init;
        env.flycast = true;
        assert!(!callbacks::invoke(&mut env, Some(&mut host), false, &mut negotiate).unwrap());
        env.flycast = false;
        assert!(callbacks::invoke(&mut env, Some(&mut host), false, negotiate).unwrap());
        let rumble = interface.set_rumble_state.unwrap();
        host.av = &mut run;
        callbacks::invoke(&mut env, Some(&mut host), true, || {
            // SAFETY: These synchronous calls take only ABI scalars.
            unsafe {
                assert!(rumble(2, RETRO_RUMBLE_STRONG, u16::MAX));
                assert!(rumble(2, RETRO_RUMBLE_WEAK, 0));
                assert!(!rumble(3, RETRO_RUMBLE_WEAK, 1234));
                assert!(!rumble(2, RETRO_RUMBLE_DUMMY, 1));
            }
        })
        .unwrap();
        callbacks::invoke(&mut env, None, false, || {
            // SAFETY: The retained callback remains callable during hostless cleanup.
            assert!(!unsafe { rumble(2, RETRO_RUMBLE_STRONG, 0) });
        })
        .unwrap();
        assert!(init.0.is_empty());
        assert_eq!(
            run.0,
            [
                (2, RumbleMotor::Strong, u16::MAX),
                (2, RumbleMotor::Weak, 0),
                (3, RumbleMotor::Weak, 1234),
            ]
        );
    }

    #[test]
    fn capabilities_and_mask_use_the_routed_source_without_polling() {
        let mut host = Host {
            video: &mut Sink,
            audio: &mut Sink,
            av: &mut Sink,
            input: &mut Sink,
        };
        let mut info = InputInfo::default();
        let mut mask = u64::MAX;
        let mut users = 0u32;
        // SAFETY: BITMASKS ignores its argument; the outputs are writable ABI scalars.
        unsafe {
            assert!(info.command(None, RETRO_ENVIRONMENT_GET_INPUT_BITMASKS, ptr::null_mut()));
            assert!(info.command(
                Some(&mut host),
                RETRO_ENVIRONMENT_GET_INPUT_DEVICE_CAPABILITIES,
                (&raw mut mask).cast()
            ));
            assert!(info.command(
                Some(&mut host),
                RETRO_ENVIRONMENT_GET_INPUT_MAX_USERS,
                (&raw mut users).cast()
            ));
        }
        assert_eq!(
            mask,
            (1 << RETRO_DEVICE_JOYPAD) | (1 << RETRO_DEVICE_ANALOG)
        );
        assert_eq!(users, 3);
        let mut env = Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            Default::default(),
        )
        .unwrap();
        callbacks::invoke(&mut env, Some(&mut host), true, || {
            // SAFETY: invoke installed a route for these synchronous scalar queries.
            unsafe {
                assert_eq!(
                    callbacks::input(2, RETRO_DEVICE_JOYPAD, 0, RETRO_DEVICE_ID_JOYPAD_MASK) as u16,
                    0x8101
                );
                assert_eq!(
                    callbacks::input(1, RETRO_DEVICE_JOYPAD, 0, RETRO_DEVICE_ID_JOYPAD_MASK),
                    0
                );
                assert_eq!(callbacks::input(2, RETRO_DEVICE_JOYPAD, 0, 8), 1);
            }
        })
        .unwrap();
    }

    #[test]
    fn descriptor_registration_owns_labels_and_replaces_previous_controls() {
        let mut info = InputInfo::default();
        let mut label = *b"Jump\0";
        let item = retro_input_descriptor {
            port: 2,
            device: RETRO_DEVICE_ANALOG,
            index: 1,
            id: 0,
            description: label.as_ptr().cast(),
        };
        let mut table = [
            item,
            retro_input_descriptor {
                description: ptr::null(),
                ..item
            },
        ];
        let cmd = RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS;
        // SAFETY: The table has a null description terminator and a valid C label.
        assert!(unsafe { info.command(None, cmd, table.as_mut_ptr().cast()) });
        label.fill(0);
        assert_eq!(
            info.descriptors(),
            &[InputDescriptor {
                port: 2,
                device: RETRO_DEVICE_ANALOG,
                index: 1,
                id: 0,
                description: "Jump".into()
            }]
        );
        // SAFETY: The last entry is itself a valid empty table.
        assert!(unsafe { info.command(None, cmd, (&raw mut table[1]).cast()) });
        assert!(info.descriptors().is_empty());
    }

    #[test]
    fn shared_controller_tables_keep_ports_and_subclasses_on_failed_replacement() {
        let mut info = InputInfo::default();
        let id = 0x101;
        let choice = retro_controller_description {
            desc: c"Pad".as_ptr(),
            id,
        };
        let port = retro_controller_info {
            types: &raw const choice,
            num_types: 1,
        };
        let end = retro_controller_info {
            types: ptr::null(),
            num_types: 0,
        };
        let mut table = [port, port, end];
        let cmd = RETRO_ENVIRONMENT_SET_CONTROLLER_INFO;
        // SAFETY: Both ports reference one readable choice, followed by a zeroed port.
        assert!(unsafe { info.command(None, cmd, table.as_mut_ptr().cast()) });
        let invalid = retro_controller_description {
            desc: ptr::null(),
            id,
        };
        table[1].types = &raw const invalid;
        // SAFETY: The table is still valid; the missing label should be rejected.
        assert!(!unsafe { info.command(None, cmd, table.as_mut_ptr().cast()) });
        assert_eq!(
            info.controllers(),
            &[0, 1].map(|port| ControllerType {
                port,
                id,
                description: "Pad".into()
            })
        );
    }
}

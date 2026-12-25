use std::ffi::c_void;

use retroflux_core::{Device, Host};
use retroflux_libretro_sys::*;

use super::{callbacks, copy_text, rumble::Mailbox};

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
    pub(super) rumble: Option<Mailbox>,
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

    pub(super) fn advertises_controller(&self, port: u32, device: u32) -> bool {
        self.controllers
            .iter()
            .any(|c| c.port == port && (device == RETRO_DEVICE_NONE || c.id == device))
    }

    // Some cores label standard buttons without registering selectable types.
    // Infer only this fixed layout, never arbitrary devices or extra ports.
    pub(super) fn describes_pad_pair(&self) -> bool {
        self.controllers.is_empty()
            && [0, 1].into_iter().all(|port| {
                self.descriptors.iter().any(|d| {
                    d.port == port
                        && d.device == RETRO_DEVICE_JOYPAD
                        && d.index == 0
                        && d.id < u16::BITS
                })
            })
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
                    let Some(host) = host.filter(|h| h.av.supports_rumble()) else {
                        return false;
                    };
                    self.rumble
                        .get_or_insert_with(|| Mailbox::new(host.input.max_users()));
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
                // Beetle PSX 0e58788 (input.c) counts its trailing {NULL, 0}.
                // Ignore only that terminator, not malformed or unnamed devices.
                if choice.desc.is_null() && choice.id == 0 && i + 1 == info.num_types as usize {
                    break;
                }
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

    fn negotiate() -> retro_set_rumble_state_t {
        let mut interface = retro_rumble_interface {
            set_rumble_state: None,
        };
        // SAFETY: The command receives a writable interface during invoke.
        let accepted = unsafe {
            callbacks::environment(
                RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE,
                (&raw mut interface).cast(),
            )
        };
        assert_eq!(accepted, interface.set_rumble_state.is_some());
        interface.set_rumble_state
    }

    #[test]
    fn rumble_is_optional_and_routes_to_the_current_host() {
        let new_session = || {
            Environment::new(
                Directories {
                    system: ".".into(),
                    save: ".".into(),
                },
                Default::default(),
            )
            .unwrap()
        };
        let mut env = new_session();
        let mut init = RumbleSink::default();
        let mut run = RumbleSink::default();
        let mut host = Host {
            video: &mut Sink,
            audio: &mut Sink,
            av: &mut Sink,
            input: &mut Sink,
        };
        assert!(
            callbacks::invoke(&mut env, Some(&mut host), false, negotiate)
                .unwrap()
                .is_none()
        );
        assert!(env.input.rumble.is_none());
        env = new_session();
        host.av = &mut init;
        let rumble = callbacks::invoke(&mut env, Some(&mut host), false, negotiate)
            .unwrap()
            .unwrap();
        host.av = &mut run;
        // Owner-thread calls are events, including identical writes and stops.
        for (strong, weak) in [(1, 1), (1, 1), (32000, 16000), (0, 0), (0, 0)] {
            callbacks::invoke(&mut env, Some(&mut host), true, || {
                // SAFETY: The negotiated callback takes only ABI scalars.
                unsafe {
                    assert!(rumble(2, RETRO_RUMBLE_STRONG, strong));
                    assert!(rumble(2, RETRO_RUMBLE_WEAK, weak));
                }
            })
            .unwrap();
        }
        // The worker can run even between exports. Queuing cannot confirm
        // device support, so it must not report success.
        std::thread::spawn(move || {
            // SAFETY: The negotiated callback takes scalars and the session is live.
            unsafe {
                for strength in 1..=1000 {
                    assert!(!rumble(2, RETRO_RUMBLE_STRONG, strength));
                }
                assert!(!rumble(2, RETRO_RUMBLE_WEAK, 17));
                assert!(!rumble(2, RETRO_RUMBLE_WEAK, 0));
                assert!(!rumble(1, RETRO_RUMBLE_STRONG, u16::MAX));
                assert!(!rumble(2, RETRO_RUMBLE_DUMMY, 3));
                assert!(!rumble(3, RETRO_RUMBLE_WEAK, 1));
                assert!(!rumble(u32::MAX, RETRO_RUMBLE_WEAK, 1));
            }
        })
        .join()
        .unwrap();
        // Repeated negotiation must not clear pending updates.
        callbacks::invoke(&mut env, Some(&mut host), false, negotiate)
            .unwrap()
            .unwrap();
        callbacks::invoke(&mut env, Some(&mut host), true, || {
            std::thread::spawn(move || {
                // SAFETY: The worker joins before this export returns.
                unsafe {
                    rumble(2, RETRO_RUMBLE_WEAK, 88);
                    rumble(1, RETRO_RUMBLE_STRONG, 0);
                }
            })
            .join()
            .unwrap();
            // A synchronous stop supersedes the worker's pending start.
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
        // A final worker write without a host must not reach the next session.
        std::thread::spawn(move || {
            // SAFETY: The callback is still live until deinit.
            unsafe { rumble(2, RETRO_RUMBLE_STRONG, 999) };
        })
        .join()
        .unwrap();
        drop(env);
        callbacks::invoke(&mut new_session(), Some(&mut host), false, negotiate)
            .unwrap()
            .unwrap();
        assert!(init.0.is_empty());
        assert_eq!(
            run.0,
            [
                (2, RumbleMotor::Strong, 1),
                (2, RumbleMotor::Weak, 1),
                (2, RumbleMotor::Strong, 1),
                (2, RumbleMotor::Weak, 1),
                (2, RumbleMotor::Strong, 32000),
                (2, RumbleMotor::Weak, 16000),
                (2, RumbleMotor::Strong, 0),
                (2, RumbleMotor::Weak, 0),
                (2, RumbleMotor::Strong, 0),
                (2, RumbleMotor::Weak, 0),
                (1, RumbleMotor::Strong, u16::MAX),
                (2, RumbleMotor::Strong, 1000),
                (2, RumbleMotor::Weak, 0),
                (2, RumbleMotor::Strong, u16::MAX),
                (2, RumbleMotor::Weak, 0),
                // Port 3 exceeds the negotiated three-user limit.
                (1, RumbleMotor::Strong, 0),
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
    fn pad_pair_requires_two_standard_buttons_and_no_controller_choices() {
        let button = |port| InputDescriptor {
            port,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: 15,
            description: "Button".into(),
        };
        let mut info = InputInfo::default();
        assert!(!info.describes_pad_pair());
        for port in [0, 1] {
            info.descriptors = vec![button(port)];
            assert!(!info.describes_pad_pair());
            for (device, index, id) in [
                (RETRO_DEVICE_ANALOG, 0, 0),
                (0x101, 0, 0),
                (RETRO_DEVICE_JOYPAD, 1, 0),
                (RETRO_DEVICE_JOYPAD, 0, 16),
                (RETRO_DEVICE_JOYPAD, 0, RETRO_DEVICE_ID_JOYPAD_MASK),
            ] {
                info.descriptors = vec![
                    button(port),
                    InputDescriptor {
                        device,
                        index,
                        id,
                        ..button(1 - port)
                    },
                ];
                assert!(!info.describes_pad_pair());
            }
        }
        info.descriptors = vec![button(0), button(1)];
        assert!(info.describes_pad_pair());
        info.controllers.push(ControllerType {
            port: 0,
            id: 0x101,
            description: "Special pad".into(),
        });
        assert!(!info.describes_pad_pair());
    }

    #[test]
    fn explicit_controller_requires_the_exact_choice_on_the_requested_port() {
        let mut info = InputInfo::default();
        assert!(!info.advertises_controller(0, RETRO_DEVICE_NONE));
        assert!(!info.advertises_controller(0, RETRO_DEVICE_JOYPAD));
        for (port, id) in [(0, RETRO_DEVICE_JOYPAD), (1, 0x101)] {
            info.controllers.push(ControllerType {
                port,
                id,
                description: "Pad".into(),
            });
            assert!(info.advertises_controller(port, id));
            assert!(info.advertises_controller(port, RETRO_DEVICE_NONE));
        }
        assert!(!info.advertises_controller(0, 0x101));
        assert!(!info.advertises_controller(1, RETRO_DEVICE_JOYPAD));
        assert!(!info.advertises_controller(1, 0x201));
        assert!(!info.advertises_controller(2, RETRO_DEVICE_NONE));
        assert!(!info.advertises_controller(u32::MAX, 0x101));
    }

    #[test]
    fn counted_trailing_sentinel_preserves_advertised_devices_only() {
        let pad = retro_controller_description {
            desc: c"DualShock".as_ptr(),
            id: 517,
        };
        let end = retro_controller_description {
            desc: ptr::null(),
            id: 0,
        };
        let read = |types: &[retro_controller_description]| {
            let port = retro_controller_info {
                types: types.as_ptr(),
                num_types: types.len() as u32,
            };
            let table = [
                port,
                port,
                retro_controller_info {
                    types: ptr::null(),
                    num_types: 0,
                },
            ];
            // SAFETY: Both ports share the counted slice and the table is terminated.
            unsafe { controllers(table.as_ptr()) }
        };
        let devices = read(&[pad, end]).unwrap();
        assert_eq!(
            devices,
            [0, 1].map(|port| ControllerType {
                port,
                id: 517,
                description: "DualShock".into()
            })
        );
        assert!(read(&[end, pad]).is_none());
        assert!(read(&[pad, retro_controller_description { id: 517, ..end }]).is_none());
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

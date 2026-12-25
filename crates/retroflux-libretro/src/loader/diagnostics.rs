use std::ffi::{c_char, c_uint, c_void};

use super::CoreLogLevel;
use retroflux_libretro_sys::*;

unsafe extern "C" {
    fn retroflux_log_warn(level: retro_log_level, fmt: *const c_char, ...);
    fn retroflux_log_verbose(level: retro_log_level, fmt: *const c_char, ...);
    fn retroflux_log(level: retro_log_level, fmt: *const c_char, ...);
    fn retroflux_message(level: retro_log_level, text: *const c_char);
}

/// The caller guarantees the public header's pointer contract for this command.
pub(super) unsafe fn command(level: CoreLogLevel, cmd: u32, data: *mut c_void) -> bool {
    if data.is_null() {
        return false;
    }
    // SAFETY: Each command supplies its named input or writable output. The C
    // console consumes the text synchronously as data, never as a format string.
    unsafe {
        match cmd {
            RETRO_ENVIRONMENT_GET_LOG_INTERFACE => {
                data.cast::<retro_log_callback>().write(retro_log_callback {
                    log: Some(match level {
                        CoreLogLevel::Debug => retroflux_log_verbose,
                        CoreLogLevel::Info => retroflux_log,
                        CoreLogLevel::Warn => retroflux_log_warn,
                    }),
                })
            }
            RETRO_ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION => data.cast::<c_uint>().write(1),
            RETRO_ENVIRONMENT_SET_MESSAGE => {
                let text = (*data.cast::<retro_message>()).msg;
                if !text.is_null() {
                    retroflux_message(RETRO_LOG_INFO, text);
                }
            }
            RETRO_ENVIRONMENT_SET_MESSAGE_EXT => {
                // The console is the only notification surface, including for OSD requests.
                let message = data.cast::<retro_message_ext>();
                if (*message).msg.is_null() {
                    return false;
                }
                retroflux_message((*message).level, (*message).msg);
            }
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::ptr;

    use super::*;

    #[test]
    fn console_diagnostics() {
        // C stderr bypasses the Rust test harness's output capture.
        const CHILD: &str = "RETROFLUX_CONSOLE_DIAGNOSTICS_CHILD";
        if std::env::var_os(CHILD).is_none() {
            for debug in [false, true] {
                let mut child = Command::new(std::env::current_exe().unwrap());
                child
                    .arg("console_diagnostics")
                    .env(CHILD, "1")
                    .env_remove("RETROFLUX_CORE_DEBUG");
                if debug {
                    child.env("RETROFLUX_CORE_DEBUG", "1");
                }
                let output = child.output().unwrap();
                assert!(output.status.success(), "{output:?}");
                let stderr = String::from_utf8(output.stderr).unwrap();
                let mut expected = Vec::new();
                if debug {
                    expected.push("[core DEBUG] frame=42 time=1.25 100%".to_owned());
                }
                expected.extend([
                    "[core INFO] ready".to_owned(),
                    "[core INFO] literal %s %n".to_owned(),
                    "[core WARN] low battery".to_owned(),
                    "[core WARN] log only".to_owned(),
                    "[core WARN] loading 50%".to_owned(),
                    format!("[core ERROR] {}", "0".repeat(4095)),
                ]);
                assert_eq!(stderr.lines().collect::<Vec<_>>(), expected);
            }
            return;
        }

        let mut callback = retro_log_callback { log: None };
        let mut version: c_uint = 0;
        let mut legacy = retro_message {
            msg: c"literal %s %n".as_ptr(),
            frames: 60,
        };
        let mut extended = retro_message_ext {
            msg: c"low battery".as_ptr(),
            duration: 1000,
            priority: 1,
            level: RETRO_LOG_WARN,
            target: RETRO_MESSAGE_TARGET_OSD,
            type_: RETRO_MESSAGE_TYPE_NOTIFICATION,
            progress: -1,
        };
        // SAFETY: Live command-specific storage and static strings; variadic
        // arguments match the promoted C types required by each format.
        unsafe {
            assert!(!command(
                CoreLogLevel::default(),
                RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
                ptr::null_mut()
            ));
            assert!(command(
                CoreLogLevel::default(),
                RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
                (&raw mut callback).cast()
            ));
            let log = callback.log.unwrap();
            log(
                RETRO_LOG_DEBUG,
                c"%s=%d time=%.2f 100%%\n".as_ptr(),
                c"frame".as_ptr(),
                42,
                1.25,
            );
            log(RETRO_LOG_INFO, c"ready".as_ptr());
            assert!(command(
                CoreLogLevel::default(),
                RETRO_ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION,
                (&raw mut version).cast()
            ));
            assert_eq!(version, 1);
            assert!(command(
                CoreLogLevel::default(),
                RETRO_ENVIRONMENT_SET_MESSAGE,
                (&raw mut legacy).cast()
            ));
            legacy.msg = ptr::null();
            assert!(command(
                CoreLogLevel::default(),
                RETRO_ENVIRONMENT_SET_MESSAGE,
                (&raw mut legacy).cast()
            ));
            let send = |message: &mut retro_message_ext| {
                command(
                    CoreLogLevel::default(),
                    RETRO_ENVIRONMENT_SET_MESSAGE_EXT,
                    ptr::from_mut(message).cast(),
                )
            };
            assert!(send(&mut extended));
            extended.target = RETRO_MESSAGE_TARGET_LOG;
            extended.msg = c"log only".as_ptr();
            assert!(send(&mut extended));
            extended.target = RETRO_MESSAGE_TARGET_ALL;
            extended.type_ = RETRO_MESSAGE_TYPE_PROGRESS;
            extended.progress = 50;
            extended.msg = c"loading 50%".as_ptr();
            assert!(send(&mut extended));
            extended.msg = ptr::null();
            assert!(!send(&mut extended));
            log(RETRO_LOG_ERROR, c"%05000d".as_ptr(), 0);
        }
    }
}

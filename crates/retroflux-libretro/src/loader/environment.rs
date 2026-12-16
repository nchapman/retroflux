use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::path::PathBuf;
use std::ptr;

use retroflux_core::{AvInfo, AvSink, Geometry, Host, PixelFormat};
use retroflux_libretro_sys::*;

use super::Directories;
use crate::CoreError;

/// All storage handed to the core lives through retro_deinit. Moving a CString
/// (including by rehashing the table) does not move its character buffer.
pub(super) struct Environment {
    system: CString,
    save: CString,
    definitions: HashMap<CString, CString>,
    responses: HashSet<CString>,
    pub(super) no_game: bool,
    pub(super) shutdown: bool,
    pub(super) can_dupe: bool,
    pub(super) format: PixelFormat,
    pub(super) av: Option<retro_system_av_info>,
}

fn directory(path: PathBuf) -> Result<CString, CoreError> {
    let absolute = std::fs::create_dir_all(&path)
        .and_then(|()| path.canonicalize())
        .map_err(|source| CoreError::Directory { path, source })?;
    let text = absolute
        .to_str()
        .ok_or(CoreError::InvalidEncoding("directory path"))?;
    CString::new(text).map_err(|_| CoreError::InvalidEncoding("directory path"))
}

impl Environment {
    pub(super) fn new(dirs: Directories) -> Result<Self, CoreError> {
        Ok(Self {
            system: directory(dirs.system)?,
            save: directory(dirs.save)?,
            definitions: HashMap::new(),
            responses: HashSet::new(),
            no_game: false,
            shutdown: false,
            can_dupe: false,
            format: PixelFormat::Xrgb1555,
            av: None,
        })
    }

    pub(super) fn configure(&mut self, sink: &mut dyn AvSink, av: retro_system_av_info) -> bool {
        let g = av.geometry;
        let t = av.timing;
        if g.base_width == 0
            || g.base_height == 0
            || g.base_width > g.max_width
            || g.base_height > g.max_height
            || !g.aspect_ratio.is_finite()
            || !t.fps.is_finite()
            || t.fps <= 0.0
            || !t.sample_rate.is_finite()
            || t.sample_rate <= 0.0
        {
            return false;
        }
        let accepted = sink.configure(AvInfo {
            geometry: Geometry {
                width: g.base_width,
                height: g.base_height,
                aspect_ratio: (g.aspect_ratio > 0.0).then_some(g.aspect_ratio),
            },
            frames_per_second: t.fps,
            sample_rate_hz: t.sample_rate,
        });
        if accepted {
            self.av = Some(av);
        }
        accepted
    }

    /// The caller guarantees the public header's pointer contract for this command.
    pub(super) unsafe fn command(
        &mut self,
        host: Option<&mut Host<'_>>,
        running: bool,
        cmd: u32,
        data: *mut c_void,
    ) -> bool {
        if cmd == RETRO_ENVIRONMENT_SHUTDOWN {
            self.shutdown = true;
            return true;
        }
        if data.is_null() {
            return matches!(
                cmd,
                RETRO_ENVIRONMENT_GET_VARIABLE | RETRO_ENVIRONMENT_SET_VARIABLES
            );
        }

        // SAFETY: Each branch uses the non-null pointer only as the named command's
        // specified input or output type. No reference to core storage escapes.
        unsafe {
            match cmd {
                RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY => data
                    .cast::<*const std::ffi::c_char>()
                    .write(self.system.as_ptr()),
                RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY => data
                    .cast::<*const std::ffi::c_char>()
                    .write(self.save.as_ptr()),
                RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => self.no_game = data.cast::<bool>().read(),
                RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL => {} // Advisory only.
                RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                    self.can_dupe = host.is_some_and(|h| h.video.supports_repeat());
                    data.cast::<bool>().write(self.can_dupe);
                }
                RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => {
                    self.format = match data.cast::<retro_pixel_format>().read() {
                        RETRO_PIXEL_FORMAT_0RGB1555 => PixelFormat::Xrgb1555,
                        RETRO_PIXEL_FORMAT_RGB565 => PixelFormat::Rgb565,
                        RETRO_PIXEL_FORMAT_XRGB8888 => PixelFormat::Xrgb8888,
                        _ => return false,
                    };
                }
                RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO if running => {
                    return host.is_some_and(|h| {
                        self.configure(h.av, data.cast::<retro_system_av_info>().read())
                    });
                }
                RETRO_ENVIRONMENT_SET_GEOMETRY if running => {
                    let Some(mut av) = self.av else { return false };
                    // The maximum fields are ignored by this command and may be unset.
                    let g = data.cast::<retro_game_geometry>();
                    av.geometry.base_width = (*g).base_width;
                    av.geometry.base_height = (*g).base_height;
                    av.geometry.aspect_ratio = (*g).aspect_ratio;
                    return host.is_some_and(|h| self.configure(h.av, av));
                }
                RETRO_ENVIRONMENT_SET_VARIABLES => return self.set_variables(data.cast()),
                RETRO_ENVIRONMENT_GET_VARIABLE => {
                    let query = data.cast::<retro_variable>();
                    let key = (*query).key;
                    (*query).value = if key.is_null() {
                        ptr::null()
                    } else {
                        self.default_value(CStr::from_ptr(key))
                    };
                }
                RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE => data.cast::<bool>().write(false),
                _ => return false,
            }
        }
        true
    }

    unsafe fn set_variables(&mut self, mut item: *const retro_variable) -> bool {
        let mut next = HashMap::new();
        loop {
            // SAFETY: SET_VARIABLES supplies a sentinel-terminated array of C strings.
            unsafe {
                let retro_variable { key, value } = item.read();
                if key.is_null() {
                    if !value.is_null() {
                        return false;
                    }
                    self.definitions = next;
                    return true;
                }
                if value.is_null() {
                    return false;
                }
                next.insert(
                    CStr::from_ptr(key).to_owned(),
                    CStr::from_ptr(value).to_owned(),
                );
                item = item.add(1);
            }
        }
    }

    fn default_value(&mut self, key: &CStr) -> *const std::ffi::c_char {
        let Some(definition) = self.definitions.get(key) else {
            return ptr::null();
        };
        let Some(values) = definition.as_bytes().splitn(2, |&b| b == b';').nth(1) else {
            return ptr::null();
        };
        let first = values
            .strip_prefix(b" ")
            .unwrap_or(values)
            .split(|&b| b == b'|')
            .next()
            .unwrap();
        // Intern responses separately: replacing definitions must not invalidate an
        // earlier GET_VARIABLE result still in use by the core.
        let value = CString::new(first).expect("part of a C string");
        if let Some(existing) = self.responses.get(&value) {
            return existing.as_ptr();
        }
        let pointer = value.as_ptr();
        self.responses.insert(value);
        pointer
    }
}

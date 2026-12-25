//! Handwritten subset of the pinned public libretro.h. See ../smoke.c for the
//! independent C caller, including the exports that have no diagnostic behavior.
use std::ffi::{c_char, c_void};

pub type Environment = extern "C" fn(u32, *mut c_void) -> bool;
pub type Video = extern "C" fn(*const c_void, u32, u32, usize);
pub type Sample = extern "C" fn(i16, i16);
pub type Batch = extern "C" fn(*const i16, usize) -> usize;
pub type Poll = extern "C" fn();
pub type Input = extern "C" fn(u32, u32, u32, u32) -> i16;

pub const RETRO_MEMORY_SAVE_RAM: u32 = 0;

pub const GET_CAN_DUPE: u32 = 3;
pub const SHUTDOWN: u32 = 7;
pub const SET_PERFORMANCE_LEVEL: u32 = 8;
pub const GET_SYSTEM_DIRECTORY: u32 = 9;
pub const SET_PIXEL_FORMAT: u32 = 10;
pub const SET_INPUT_DESCRIPTORS: u32 = 11;
pub const GET_VARIABLE: u32 = 15;
pub const SET_VARIABLES: u32 = 16;
pub const GET_VARIABLE_UPDATE: u32 = 17;
pub const SET_SUPPORT_NO_GAME: u32 = 18;
pub const SET_FRAME_TIME_CALLBACK: u32 = 21;
pub const GET_LOG_INTERFACE: u32 = 27;
pub const GET_SAVE_DIRECTORY: u32 = 31;
pub const SET_SYSTEM_AV_INFO: u32 = 32;
pub const SET_CONTROLLER_INFO: u32 = 35;
pub const SET_GEOMETRY: u32 = 37;
pub const GET_LANGUAGE: u32 = 39;
pub const SET_SERIALIZATION_QUIRKS: u32 = 44;
const EXPERIMENTAL: u32 = 0x10000;
pub const SET_SUPPORT_ACHIEVEMENTS: u32 = 42 | EXPERIMENTAL;
pub const GET_AUDIO_VIDEO_ENABLE: u32 = 47 | EXPERIMENTAL;
pub const GET_INPUT_BITMASKS: u32 = 51 | EXPERIMENTAL;
pub const SET_CORE_OPTIONS: u32 = 53;
pub const GET_INPUT_MAX_USERS: u32 = 61;
pub const SET_AUDIO_BUFFER_STATUS_CALLBACK: u32 = 62;
pub const SET_CORE_OPTIONS_V2: u32 = 67;
pub const SET_VARIABLE: u32 = 70;
pub const GET_THROTTLE_STATE: u32 = 71 | EXPERIMENTAL;
pub const GET_TARGET_SAMPLE_RATE: u32 = 81 | EXPERIMENTAL;
pub const GET_EXECUTION_PHASE: u32 = 106 | EXPERIMENTAL;
pub const CORE_VARIABLE_SIZE: u64 = 1 << 2;
pub const FRONT_VARIABLE_SIZE: u64 = 1 << 3;
pub const SINGLE_SESSION: u64 = 1 << 4;

#[repr(C)]
pub struct ThrottleState {
    pub mode: u32,
    pub rate: f32,
}

#[repr(C)]
pub struct ControllerDescription {
    pub desc: *const c_char,
    pub id: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct ControllerInfo {
    pub types: *const ControllerDescription,
    pub num_types: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct InputDescriptor {
    pub port: u32,
    pub device: u32,
    pub index: u32,
    pub id: u32,
    pub description: *const c_char,
}

#[repr(C)]
pub struct FrameTimeCallback {
    pub callback: Option<extern "C" fn(i64)>,
    pub reference: i64,
}

#[repr(C)]
pub struct AudioBufferStatusCallback {
    pub callback: Option<extern "C" fn(bool, u32, bool)>,
}

#[repr(C)]
pub struct LogCallback {
    pub log: Option<unsafe extern "C" fn(u32, *const c_char, ...)>,
}

#[repr(C)]
pub struct SystemInfo {
    pub name: *const c_char,
    pub version: *const c_char,
    pub extensions: *const c_char,
    pub need_fullpath: bool,
    pub block_extract: bool,
}

#[repr(C)]
pub struct GameInfo {
    pub path: *const c_char,
    pub data: *const c_void,
    pub size: usize,
    pub meta: *const c_char,
}

#[repr(C)]
pub struct Variable {
    pub key: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OptionValue {
    pub value: *const c_char,
    pub label: *const c_char,
}

pub type OptionValues = [OptionValue; 128];

#[repr(C)]
pub struct OptionDefinition {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub info: *const c_char,
    pub values: OptionValues,
    pub default_value: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OptionCategory {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub info: *const c_char,
}

#[repr(C)]
pub struct OptionDefinitionV2 {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub desc_categorized: *const c_char,
    pub info: *const c_char,
    pub info_categorized: *const c_char,
    pub category_key: *const c_char,
    pub values: OptionValues,
    pub default_value: *const c_char,
}

#[repr(C)]
pub struct OptionsV2 {
    pub categories: *mut OptionCategory,
    pub definitions: *mut OptionDefinitionV2,
}

#[repr(C)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub aspect: f32,
}

#[repr(C)]
pub struct Timing {
    pub fps: f64,
    pub sample_rate: f64,
}

#[repr(C)]
pub struct AvInfo {
    pub geometry: Geometry,
    pub timing: Timing,
}

#[unsafe(no_mangle)]
extern "C" fn retro_api_version() -> u32 {
    1
}
#[unsafe(no_mangle)]
extern "C" fn retro_cheat_reset() {}
#[unsafe(no_mangle)]
extern "C" fn retro_cheat_set(_: u32, _: bool, _: *const c_char) {}
#[unsafe(no_mangle)]
extern "C" fn retro_load_game_special(_: u32, _: *const GameInfo, _: usize) -> bool {
    false
}
#[unsafe(no_mangle)]
extern "C" fn retro_get_region() -> u32 {
    0
}

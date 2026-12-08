//! Intel XeSS Super Resolution C ABI (XeSS 3 SDK headers: `xess.h`, `xess_d3d12.h`;
//! verified against `libxess.dll` `2.0.2.68`). Loaded dynamically at runtime.

#![allow(dead_code)]

use std::ffi::{c_char, c_void};

pub type Context = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
    pub reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub x: u32,
    pub y: u32,
}

impl Size {
    pub fn of(size: [u32; 2]) -> Self {
        Size { x: size[0], y: size[1] }
    }

    pub fn pair(self) -> [u32; 2] {
        [self.x, self.y]
    }
}

// `xess_quality_settings_t`
pub const QUALITY_ULTRA_PERFORMANCE: u32 = 100;
pub const QUALITY_PERFORMANCE: u32 = 101;
pub const QUALITY_BALANCED: u32 = 102;
pub const QUALITY_QUALITY: u32 = 103;
pub const QUALITY_ULTRA_QUALITY: u32 = 104;
pub const QUALITY_ULTRA_QUALITY_PLUS: u32 = 105;
pub const QUALITY_AA: u32 = 106;

pub const QUALITIES: [u32; 7] = [
    QUALITY_AA,
    QUALITY_ULTRA_QUALITY_PLUS,
    QUALITY_ULTRA_QUALITY,
    QUALITY_QUALITY,
    QUALITY_BALANCED,
    QUALITY_PERFORMANCE,
    QUALITY_ULTRA_PERFORMANCE,
];

pub fn quality_name(quality: u32) -> &'static str {
    match quality {
        QUALITY_ULTRA_PERFORMANCE => "ultra performance",
        QUALITY_PERFORMANCE => "performance",
        QUALITY_BALANCED => "balanced",
        QUALITY_QUALITY => "quality",
        QUALITY_ULTRA_QUALITY => "ultra quality",
        QUALITY_ULTRA_QUALITY_PLUS => "ultra quality plus",
        QUALITY_AA => "native AA",
        _ => "?",
    }
}

// `xess_init_flags_t`
pub const INIT_NONE: u32 = 0;
pub const INIT_HIGH_RES_MV: u32 = 1 << 0;
pub const INIT_INVERTED_DEPTH: u32 = 1 << 1;
pub const INIT_EXPOSURE_SCALE_TEXTURE: u32 = 1 << 2;
pub const INIT_RESPONSIVE_PIXEL_MASK: u32 = 1 << 3;
pub const INIT_USE_NDC_VELOCITY: u32 = 1 << 4;
pub const INIT_EXTERNAL_DESCRIPTOR_HEAP: u32 = 1 << 5;
pub const INIT_LDR_INPUT_COLOR: u32 = 1 << 6;
pub const INIT_JITTERED_MV: u32 = 1 << 7;
pub const INIT_ENABLE_AUTOEXPOSURE: u32 = 1 << 8;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Properties {
    pub required_descriptor_count: u32,
    pub temp_buffer_heap_size: u64,
    pub temp_texture_heap_size: u64,
}

// `xess_result_t`
pub const WARNING_NONEXISTING_FOLDER: i32 = 1;
pub const WARNING_OLD_DRIVER: i32 = 2;
pub const SUCCESS: i32 = 0;
pub const ERROR_UNSUPPORTED_DEVICE: i32 = -1;
pub const ERROR_UNSUPPORTED_DRIVER: i32 = -2;
pub const ERROR_UNINITIALIZED: i32 = -3;
pub const ERROR_INVALID_ARGUMENT: i32 = -4;
pub const ERROR_DEVICE_OUT_OF_MEMORY: i32 = -5;
pub const ERROR_DEVICE: i32 = -6;
pub const ERROR_NOT_IMPLEMENTED: i32 = -7;
pub const ERROR_INVALID_CONTEXT: i32 = -8;
pub const ERROR_OPERATION_IN_PROGRESS: i32 = -9;
pub const ERROR_UNSUPPORTED: i32 = -10;
pub const ERROR_CANT_LOAD_LIBRARY: i32 = -11;
pub const ERROR_WRONG_CALL_ORDER: i32 = -12;
pub const ERROR_UNKNOWN: i32 = -1000;

pub fn result_name(code: i32) -> &'static str {
    match code {
        WARNING_NONEXISTING_FOLDER => "warning: no such folder",
        WARNING_OLD_DRIVER => "warning: old driver",
        SUCCESS => "success",
        ERROR_UNSUPPORTED_DEVICE => "unsupported device (SM 6.4 required)",
        ERROR_UNSUPPORTED_DRIVER => "unsupported driver",
        ERROR_UNINITIALIZED => "uninitialized",
        ERROR_INVALID_ARGUMENT => "invalid argument",
        ERROR_DEVICE_OUT_OF_MEMORY => "out of GPU memory",
        ERROR_DEVICE => "device error",
        ERROR_NOT_IMPLEMENTED => "not implemented",
        ERROR_INVALID_CONTEXT => "invalid context",
        ERROR_OPERATION_IN_PROGRESS => "operation in progress",
        ERROR_UNSUPPORTED => "unsupported in this configuration",
        ERROR_CANT_LOAD_LIBRARY => "cannot load library",
        ERROR_WRONG_CALL_ORDER => "wrong call order",
        ERROR_UNKNOWN => "unknown error",
        _ => "?",
    }
}

pub fn ok(code: i32) -> bool {
    code >= 0
}

pub const LOG_DEBUG: i32 = 0;
pub const LOG_INFO: i32 = 1;
pub const LOG_WARNING: i32 = 2;
pub const LOG_ERROR: i32 = 3;

pub type LogCallback = unsafe extern "C" fn(message: *const c_char, level: i32);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ExecuteParams {
    pub color: *mut c_void,
    pub velocity: *mut c_void,
    pub depth: *mut c_void,
    pub exposure_scale: *mut c_void,
    pub responsive_mask: *mut c_void,
    pub output: *mut c_void,
    pub jitter_x: f32,
    pub jitter_y: f32,
    pub exposure: f32,
    pub reset_history: u32,
    pub input_width: u32,
    pub input_height: u32,
    pub color_base: Size,
    pub motion_base: Size,
    pub depth_base: Size,
    pub responsive_base: Size,
    pub reserved0: Size,
    pub output_base: Size,
    pub descriptor_heap: *mut c_void,
    pub descriptor_heap_offset: u32,
}

impl Default for ExecuteParams {
    fn default() -> Self {
        ExecuteParams {
            color: std::ptr::null_mut(),
            velocity: std::ptr::null_mut(),
            depth: std::ptr::null_mut(),
            exposure_scale: std::ptr::null_mut(),
            responsive_mask: std::ptr::null_mut(),
            output: std::ptr::null_mut(),
            jitter_x: 0.0,
            jitter_y: 0.0,
            exposure: 1.0,
            reset_history: 0,
            input_width: 0,
            input_height: 0,
            color_base: Size::default(),
            motion_base: Size::default(),
            depth_base: Size::default(),
            responsive_base: Size::default(),
            reserved0: Size::default(),
            output_base: Size::default(),
            descriptor_heap: std::ptr::null_mut(),
            descriptor_heap_offset: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct InitParams {
    pub output: Size,
    pub quality: u32,
    pub flags: u32,
    pub creation_node_mask: u32,
    pub visible_node_mask: u32,
    pub temp_buffer_heap: *mut c_void,
    pub buffer_heap_offset: u64,
    pub temp_texture_heap: *mut c_void,
    pub texture_heap_offset: u64,
    pub pipeline_library: *mut c_void,
}

impl InitParams {
    pub fn new(output: [u32; 2], quality: u32, flags: u32) -> Self {
        InitParams {
            output: Size::of(output),
            quality,
            flags,
            creation_node_mask: 1,
            visible_node_mask: 1,
            temp_buffer_heap: std::ptr::null_mut(),
            buffer_heap_offset: 0,
            temp_texture_heap: std::ptr::null_mut(),
            texture_heap_offset: 0,
            pipeline_library: std::ptr::null_mut(),
        }
    }
}

const _: () = assert!(size_of::<Version>() == 8);
const _: () = assert!(size_of::<Size>() == 8);
const _: () = assert!(size_of::<Properties>() == 24);
const _: () = assert!(size_of::<ExecuteParams>() == 136);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, jitter_x) == 48);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, input_width) == 64);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, color_base) == 72);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, descriptor_heap) == 120);
const _: () = assert!(size_of::<InitParams>() == 64);
const _: () = assert!(std::mem::offset_of!(InitParams, temp_buffer_heap) == 24);
const _: () = assert!(std::mem::offset_of!(InitParams, pipeline_library) == 56);

pub type GetVersion = unsafe extern "C" fn(*mut Version) -> i32;
pub type GetIntelXeFxVersion = unsafe extern "C" fn(Context, *mut Version) -> i32;
pub type GetOptimalInputResolution =
    unsafe extern "C" fn(Context, *const Size, u32, *mut Size, *mut Size, *mut Size) -> i32;
pub type DestroyContext = unsafe extern "C" fn(Context) -> i32;
pub type SetVelocityScale = unsafe extern "C" fn(Context, f32, f32) -> i32;
pub type SetExposureMultiplier = unsafe extern "C" fn(Context, f32) -> i32;
pub type SetLoggingCallback = unsafe extern "C" fn(Context, i32, LogCallback) -> i32;
pub type IsOptimalDriver = unsafe extern "C" fn(Context) -> i32;
pub type D3d12CreateContext = unsafe extern "C" fn(device: *mut c_void, *mut Context) -> i32;
pub type D3d12Init = unsafe extern "C" fn(Context, *const InitParams) -> i32;
pub type D3d12Execute = unsafe extern "C" fn(Context, list: *mut c_void, *const ExecuteParams) -> i32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xess_abi_qualities_and_results() {
        assert_eq!(QUALITIES.len(), 7);
        assert!(QUALITIES.iter().all(|&q| quality_name(q) != "?"));
        assert_eq!(QUALITIES[0], QUALITY_AA);
        assert_eq!(QUALITIES[6], QUALITY_ULTRA_PERFORMANCE);
        assert!(ok(SUCCESS) && ok(WARNING_OLD_DRIVER));
        assert!(!ok(ERROR_UNSUPPORTED_DEVICE) && !ok(ERROR_UNKNOWN));
    }
}

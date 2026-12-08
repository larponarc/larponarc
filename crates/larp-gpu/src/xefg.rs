//! Intel XeSS Frame Generation (`LARP_XESS_FG=2..4`, default OFF) and XeLL
//! Low Latency (`libxess_fg.dll` + `libxell.dll`, XeSS 3 SDK ABI).
//!
//! Ported from `iceboerg00/larp-amd` (`e1a7de8` + `d4dbf22`, originally from
//! `MrEikka/jaxe`, GPL-3.0) and adapted for Intel Arc B580 / C7 invariants:
//! - Default OFF (`LARP_XESS_FG=0` or unset): zero DLLs loaded, plain DXGI swap chain.
//! - Searches `crate::xess::search_dirs()` (`LARP_XESS_PATH`, `<exe_dir>\xess\`, `<exe_dir>\`).
//! - Single swap-chain owner: when XeFG presents, `dlssfg`, `slfg`, and `fsrfg`
//!   stay off; Anti-Lag 2 pauses (`antilag.rs`) so XeLL is the sole latency reducer.
//! - C7 safety: tags run on `host.rs`'s present copy list (never split by
//!   `LARP_LIST_CUT`), tagged input textures are held on the host list and retired
//!   behind GPU completion, and `before_resize()` disables FG before `ResizeBuffers`.

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

use crate::host::HostList;

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
    assert!(size_of::<Version>() == 8);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(
        Handle,
        HWND,
        *const DXGI_SWAP_CHAIN_DESC1,
        *const c_void,
        *mut c_void,
        *mut c_void,
        *const InitParams,
    ) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();
static XELL_VERSION: OnceLock<String> = OnceLock::new();

fn parse_multiplier(raw: Option<&str>) -> u32 {
    raw.and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse::<u32>().ok())
        .filter(|n| (2..=4).contains(n))
        .unwrap_or(0)
}

/// The multiplier asked for (`LARP_XESS_FG`: 2 to 4; default/anything else: 0 = off).
fn asked() -> u32 {
    static ASKED: OnceLock<u32> = OnceLock::new();
    *ASKED.get_or_init(|| parse_multiplier(std::env::var("LARP_XESS_FG").ok().as_deref()))
}

/// XeSS frame generation is asked for in this run (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0
}

/// Intel's swap chain presents in this run (made at the swap chain's creation).
pub(crate) fn presents() -> bool {
    held().is_some()
}

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

/// For the overlay: XeSS FG's version and the multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    let each = SHOWN_EACH.load(Relaxed);
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn load_from_dir(dir: &Path) -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    };
    let open = |name: &str| -> Result<*mut c_void, String> {
        let path = dir.join(name);
        if !path.is_file() {
            return Err(format!("no {}", path.display()));
        }
        let w = wide(&path);
        // SAFETY: NUL-terminated absolute path.
        let module = unsafe { LoadLibraryExW(w.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            Err(format!("{} did not load ({})", path.display(), std::io::Error::last_os_error()))
        } else {
            Ok(module)
        }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    let find = |m: *mut c_void, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a NUL-terminated export name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }
            .map(|f| f as usize)
            .ok_or_else(|| format!("missing export {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export signature matches the field type.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut fg_ver = Version::default();
    let get_fg_ver: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: stack output struct.
    if unsafe { get_fg_ver(&mut fg_ver) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", fg_ver.major, fg_ver.minor, fg_ver.patch));
    }
    if let Ok(addr) = find(xell, c"xellGetVersion") {
        let mut xell_ver = Version::default();
        // SAFETY: standard XeLL export signature `xellGetVersion(xell_version_t*) -> i32`.
        let get_xell_ver: unsafe extern "C" fn(*mut Version) -> i32 = unsafe { std::mem::transmute(addr) };
        // SAFETY: stack output struct.
        if unsafe { get_xell_ver(&mut xell_ver) } == SUCCESS {
            let _ = XELL_VERSION.set(format!("{}.{}.{}", xell_ver.major, xell_ver.minor, xell_ver.patch));
        }
    }
    tracing::info!(
        dir = %dir.display(),
        xefg = VERSION.get().map_or("?", String::as_str),
        xell = XELL_VERSION.get().map_or("?", String::as_str),
        "XeSS-FG + XeLL: libraries loaded"
    );
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
    })
}

fn load() -> Result<Api, String> {
    let mut errors = Vec::new();
    for dir in crate::xess::search_dirs() {
        match load_from_dir(&dir) {
            Ok(api) => return Ok(api),
            Err(e) => errors.push(e),
        }
    }
    Err(if errors.is_empty() {
        "no search directory for libxess_fg.dll / libxell.dll".to_owned()
    } else {
        errors.join("; ")
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a NUL-terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    meter: Meter,
}

/// Periodic 5 s summary of presents through Intel's swap chain.
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one when `LARP_XESS_FG=2..4`.
/// Returns `None` when off or unsupported so the caller creates the standard swap chain.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !on() {
        return None;
    }
    let api = api()?;
    let mut xell = null_mut();
    // SAFETY: the host device and output handle pointer.
    let xell_code = unsafe { (api.xell_create)(device.as_raw(), &mut xell) };
    if xell_code != SUCCESS || xell.is_null() {
        tracing::warn!(code = xell_code, "XeSS frame generation: XeLL context could not be made; presenting without it");
        return None;
    }
    // SAFETY: live XeLL context. Enable low-latency mode (`bLowLatencyMode`, bit 0)
    // as required by XeSS FG SDK ("Frame generation will be disabled if XeLL is not
    // initialized and enabled").
    let sleep_code = unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    tracing::info!(
        version = XELL_VERSION.get().map_or("?", String::as_str),
        sleep_mode_result = sleep_code,
        low_latency = true,
        "XeLL: initialized and low-latency mode enabled"
    );

    let mut fg = null_mut();
    // SAFETY: live D3D12 device and output handle pointer.
    let fg_code = unsafe { (api.create)(device.as_raw(), &mut fg) };
    if fg_code != SUCCESS || fg.is_null() {
        tracing::warn!(code = fg_code, "XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        max_interpolated_frames: u32::MAX,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    let mut chain = null_mut();
    // SAFETY: live handles; desc, factory, and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        (api.set_latency)(fg, xell);
        let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params);
        if code == SUCCESS {
            (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain)
        } else {
            code
        }
    };
    if code != SUCCESS || chain.is_null() {
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    let mut props = Properties::default();
    // SAFETY: live context and stack output struct.
    unsafe { (api.properties)(fg, &mut props) };
    let interpolated = (asked() - 1).min(props.max_supported_interpolations.max(1));
    // SAFETY: live context.
    unsafe { (api.set_interpolated)(fg, interpolated) };
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        xell_version = XELL_VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = props.max_supported_interpolations + 1,
        multiplier = interpolated + 1,
        ui_mode = "backbuffer_hudless",
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(Running {
        fg,
        xell,
        id: 0,
        flags,
        enabled: false,
        tagged: false,
        slept: None,
        meter: Meter::new(),
    });
    SHOWN_EACH.store(0, Relaxed);
    // SAFETY: SDK hands out an IDXGISwapChain4 with a reference for us.
    unsafe { IDXGISwapChain4::from_raw(chain) }.cast().ok()
}

/// Pauses XeFG cleanly before `ResizeBuffers` (after the GPU queue has settled)
/// so internal frame history resets on the first frame at the new size.
pub(crate) fn before_resize() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    r.tagged = false;
    set_enabled(api, r, false);
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Tags the frame about to be presented on `copy` (the present copy list, never
/// split by `LARP_LIST_CUT`): depth, motion vectors, pre-UI `hudless` plane, and
/// camera constants. Keeps tagged resources alive until GPU completion.
pub(crate) fn tag(
    copy: &HostList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let id = r.id;
    sleep(api, r);
    // SAFETY: a live XeLL context; markers for this frame id.
    unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    }
    r.tagged = false;
    let Some(input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return;
    };
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                made = r.flags,
                frame = want,
                "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)"
            );
        }
        set_enabled(api, r, false);
        crate::host::retire(Box::new((input.depth, input.vectors)));
        return;
    }
    let tag_res = |kind: u32, res: &ID3D12Resource, res_size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size: res_size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let (view, projection) = input.camera.map_or((IDENTITY, IDENTITY), |(v, p)| (flat(v), flat(p)));
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !r.enabled),
        frame_render_time: 0.0,
    };
    let raw = copy.list.as_raw();
    // SAFETY: live context and open present copy list; resources are kept on `copy`
    // and retired behind GPU completion below.
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag_res(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag_res(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag_res(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    // Keep tagged input copies alive until this present list has finished on the GPU,
    // even if a resize replaces `dlssfg::INPUT_COPIES` on the next frame.
    copy.keep(&input.depth);
    copy.keep(&input.vectors);
    crate::host::retire(Box::new((input.depth, input.vectors)));
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        return;
    }
    r.tagged = true;
    set_enabled(api, r, true);
}

/// XeLL's wait before the frame of `r.id`, once per id.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if r.enabled != on {
        // SAFETY: live context.
        unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Right before the present call: hand the frame id and XeLL markers to the swap chain.
pub(crate) fn before_present() {
    let running = held();
    let Some(r) = running.as_ref() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live contexts.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        (api.set_present_id)(r.fg, r.id);
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
    }
}

/// Right after the present call: record present status and advance XeLL to the next frame id.
pub(crate) fn after_present() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and stack output struct.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        (api.last_status)(r.fg, &mut status);
    }
    r.id = r.id.wrapping_add(1);
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    sleep(api, r);
    if r.enabled && status.frame_gen_result < 0 {
        tracing::warn!(
            result = status.frame_gen_result,
            "XeSS frame generation: generating failed; paused for this frame"
        );
        set_enabled(api, r, false);
        return;
    }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xefg_multiplier_defaults_off_and_accepts_2_to_4() {
        assert_eq!(parse_multiplier(None), 0);
        assert_eq!(parse_multiplier(Some("")), 0);
        assert_eq!(parse_multiplier(Some("0")), 0);
        assert_eq!(parse_multiplier(Some("1")), 0);
        assert_eq!(parse_multiplier(Some("2")), 2);
        assert_eq!(parse_multiplier(Some("2x")), 2);
        assert_eq!(parse_multiplier(Some("3X")), 3);
        assert_eq!(parse_multiplier(Some("4")), 4);
        assert_eq!(parse_multiplier(Some("5")), 0);
        assert_eq!(parse_multiplier(Some("off")), 0);
    }
}

//! Intel XeSS Super Resolution (XeSS-SR) integrated into CNF's upscaler path
//! (`crate::dlss`) alongside DLSS, FSR, and DittoSR.
//!
//! Dynamically loads `libxess.dll` (XeSS 2.x / XeSS 3 SDK ABI) from
//! `LARP_XESS_PATH`, `<exe_dir>\xess\`, or `<exe_dir>\`. On Intel Arc GPUs
//! (`0x8086`), XeSS automatically uses the hardware XMX matrix engine.

pub(crate) mod abi;

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device, ID3D12GraphicsCommandList, ID3D12QueryHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::object::This;

const LIBRARY: &str = "libxess.dll";

const FFX_OK: u32 = 0;
const FFX_ERROR: u32 = 1;

// `FfxApiCreateContextUpscaleFlags` (matching `dlss.rs`).
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

struct Library(#[allow(dead_code)] *mut c_void);
// SAFETY: module handle kept loaded for the process lifetime.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

struct Functions {
    _library: Library,
    version_text: String,
    negate_jitter: bool,
    get_optimal: abi::GetOptimalInputResolution,
    get_xefx_version: abi::GetIntelXeFxVersion,
    destroy: abi::DestroyContext,
    set_velocity_scale: abi::SetVelocityScale,
    set_exposure_multiplier: abi::SetExposureMultiplier,
    set_logging: abi::SetLoggingCallback,
    is_optimal_driver: abi::IsOptimalDriver,
    create: abi::D3d12CreateContext,
    init: abi::D3d12Init,
    execute: abi::D3d12Execute,
}

// SAFETY: loaded function pointers serialized by `XESS_LOCK`.
unsafe impl Send for Functions {}
unsafe impl Sync for Functions {}

static LIB: OnceLock<Functions> = OnceLock::new();
static XESS_LOCK: Mutex<()> = Mutex::new(());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

// GPU timestamp tracking around `xessD3D12Execute` (`xess_ms`).
static GPU_EMA_US: AtomicU64 = AtomicU64::new(0);
static GPU_SAMPLES: AtomicU64 = AtomicU64::new(0);
static GPU_LOG_SUM_US: AtomicU64 = AtomicU64::new(0);
static GPU_LOG_COUNT: AtomicU64 = AtomicU64::new(0);

const TIMER_SLOTS: u32 = 32;

struct GpuTimer {
    heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    mapped: *mut u64,
    freq: u64,
    free: Mutex<Vec<u32>>,
}

// SAFETY: `heap`/`readback` are thread-safe D3D12 objects; each slot in `mapped`
// is exclusively owned by the single `StampGuard` popped from `free`.
unsafe impl Send for GpuTimer {}
unsafe impl Sync for GpuTimer {}

struct StampGuard {
    timer: Arc<GpuTimer>,
    slot: u32,
    resolved: bool,
}

impl GpuTimer {
    fn create(device: &ID3D12Device, freq: u64) -> Option<Arc<Self>> {
        if freq == 0 {
            return None;
        }
        let count = TIMER_SLOTS * 2;
        let mut heap: Option<ID3D12QueryHeap> = None;
        let mut readback: Option<ID3D12Resource> = None;
        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(count) * 8,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut mapped = std::ptr::null_mut();
        // SAFETY: standard D3D12 timestamp query heap + persistently mapped readback buffer.
        unsafe {
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: count,
                        NodeMask: 0,
                    },
                    &mut heap,
                )
                .ok()?;
            device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )
                .ok()?;
            readback.as_ref()?.Map(0, None, Some(&mut mapped)).ok()?;
        }
        crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap_props, readback.as_ref()?);
        let free = (0..TIMER_SLOTS).rev().collect();
        Some(Arc::new(GpuTimer {
            heap: heap?,
            readback: readback?,
            mapped: mapped.cast(),
            freq,
            free: Mutex::new(free),
        }))
    }

    fn begin(self: &Arc<Self>, list: &ID3D12GraphicsCommandList) -> Option<StampGuard> {
        let slot = self.free.lock().unwrap_or_else(|e| e.into_inner()).pop()?;
        let base = (slot * 2) as usize;
        // SAFETY: `slot` is exclusively owned; zeroing guards against discarded lists.
        unsafe {
            std::ptr::write_volatile(self.mapped.add(base), 0);
            std::ptr::write_volatile(self.mapped.add(base + 1), 0);
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot * 2);
        }
        Some(StampGuard {
            timer: Arc::clone(self),
            slot,
            resolved: false,
        })
    }
}

impl StampGuard {
    fn finish(&mut self, list: &ID3D12GraphicsCommandList) {
        let base = self.slot * 2;
        // SAFETY: open command list matching `begin`; slot exclusively owned until Drop.
        unsafe {
            list.EndQuery(&self.timer.heap, D3D12_QUERY_TYPE_TIMESTAMP, base + 1);
            list.ResolveQueryData(
                &self.timer.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                base,
                2,
                &self.timer.readback,
                u64::from(base) * 8,
            );
        }
        self.resolved = true;
    }
}

impl Drop for StampGuard {
    fn drop(&mut self) {
        if self.resolved {
            let base = (self.slot * 2) as usize;
            // SAFETY: held on `HostList::hold` until list reset after GPU completion.
            let (t0, t1) = unsafe {
                (
                    std::ptr::read_volatile(self.timer.mapped.add(base)),
                    std::ptr::read_volatile(self.timer.mapped.add(base + 1)),
                )
            };
            if let Some(us) = gpu_us_from_ticks(t0, t1, self.timer.freq) {
                record_gpu_us(us);
            }
        }
        self.timer.free.lock().unwrap_or_else(|e| e.into_inner()).push(self.slot);
    }
}

fn gpu_timer(host: &crate::host::Host) -> Option<Arc<GpuTimer>> {
    static TIMER: OnceLock<Option<Arc<GpuTimer>>> = OnceLock::new();
    TIMER
        .get_or_init(|| {
            let freq = host.graphics_timestamp_frequency()?;
            GpuTimer::create(&host.device, freq)
        })
        .clone()
}

fn gpu_us_from_ticks(t0: u64, t1: u64, freq: u64) -> Option<u64> {
    if freq == 0 || t1 <= t0 {
        return None;
    }
    let us = ((u128::from(t1 - t0) * 1_000_000) / u128::from(freq)) as u64;
    (us < 5_000_000).then_some(us)
}

fn record_gpu_us(us: u64) {
    let prev = GPU_EMA_US.load(Relaxed);
    let ema = if prev == 0 { us } else { (prev * 7 + us) / 8 };
    GPU_EMA_US.store(ema, Relaxed);
    GPU_SAMPLES.fetch_add(1, Relaxed);
    GPU_LOG_SUM_US.fetch_add(us, Relaxed);
    GPU_LOG_COUNT.fetch_add(1, Relaxed);
}

/// Smoothed GPU execution time of `xessD3D12Execute` in milliseconds for the F9 overlay.
pub(crate) fn overlay_gpu_ms() -> Option<f32> {
    (GPU_SAMPLES.load(Relaxed) > 0).then(|| GPU_EMA_US.load(Relaxed) as f32 / 1000.0)
}

/// Average GPU execution time (ms) and sample count since the previous telemetry log line.
pub(crate) fn take_log_stats() -> Option<(f64, u64)> {
    let count = GPU_LOG_COUNT.swap(0, Relaxed);
    let sum_us = GPU_LOG_SUM_US.swap(0, Relaxed);
    (count > 0).then(|| (sum_us as f64 / 1000.0 / count as f64, count))
}

/// Whether XeSS is expected to run on hardware Intel XMX matrix engines.
///
/// Note: `xessGetIntelXeFXVersion` queries Intel's legacy/iGPU XeFX library
/// (commonly `0.0.0` on XeSS 2.x with discrete Arc GPUs where XMX kernels are
/// embedded directly in `libxess.dll`), so `xefx == 0.0.0` does NOT imply DP4a.
fn detect_xmx_path(is_intel: bool, opt_code: i32, xefx_code: i32, xefx: abi::Version) -> bool {
    let xefx_nonzero = abi::ok(xefx_code) && (xefx.major > 0 || xefx.minor > 0 || xefx.patch > 0);
    xefx_nonzero || (is_intel && opt_code == abi::SUCCESS)
}

/// Candidate folders holding Intel's XeSS DLLs (`LARP_XESS_PATH`,
/// `<exe_dir>\xess`, `<exe_dir>`). Shared with `crate::xefg`.
pub(crate) fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(path) = std::env::var("LARP_XESS_PATH") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sub = dir.join("xess");
        if !dirs.contains(&sub) {
            dirs.push(sub);
        }
        let here = dir.to_path_buf();
        if !dirs.contains(&here) {
            dirs.push(here);
        }
    }
    dirs
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn load_from(path: &Path) -> Result<Functions, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    };
    if !path.is_file() {
        return Err(format!("no {}", path.display()));
    }
    let file = wide(path);
    // SAFETY: NUL-terminated absolute path.
    let module = unsafe { LoadLibraryExW(file.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() {
        return Err(format!("{} did not load ({})", path.display(), std::io::Error::last_os_error()));
    }
    let library = Library(module);
    let find = |name: &CStr| -> Result<*const c_void, String> {
        // SAFETY: loaded module and NUL-terminated export name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{LIBRARY} missing export {}", name.to_string_lossy()))
    };
    macro_rules! get {
        ($name:literal, $t:ty) => {
            // SAFETY: export signature matches `abi`.
            unsafe { std::mem::transmute::<*const c_void, $t>(find($name)?) }
        };
    }
    let get_version = get!(c"xessGetVersion", abi::GetVersion);
    let mut version = abi::Version::default();
    // SAFETY: output struct pointer.
    let code = unsafe { get_version(&mut version) };
    if !abi::ok(code) {
        return Err(format!("xessGetVersion: {} ({code})", abi::result_name(code)));
    }
    if version.major < 2 {
        return Err(format!(
            "{LIBRARY} is {}.{}.{}; XeSS 2.0+ required",
            version.major, version.minor, version.patch
        ));
    }
    let version_text = format!("{}.{}.{}", version.major, version.minor, version.patch);
    let negate_jitter = std::env::var("LARP_XESS_JITTER").as_deref() == Ok("negate");
    Ok(Functions {
        _library: library,
        version_text,
        negate_jitter,
        get_optimal: get!(c"xessGetOptimalInputResolution", abi::GetOptimalInputResolution),
        get_xefx_version: get!(c"xessGetIntelXeFXVersion", abi::GetIntelXeFxVersion),
        destroy: get!(c"xessDestroyContext", abi::DestroyContext),
        set_velocity_scale: get!(c"xessSetVelocityScale", abi::SetVelocityScale),
        set_exposure_multiplier: get!(c"xessSetExposureMultiplier", abi::SetExposureMultiplier),
        set_logging: get!(c"xessSetLoggingCallback", abi::SetLoggingCallback),
        is_optimal_driver: get!(c"xessIsOptimalDriver", abi::IsOptimalDriver),
        create: get!(c"xessD3D12CreateContext", abi::D3d12CreateContext),
        init: get!(c"xessD3D12Init", abi::D3d12Init),
        execute: get!(c"xessD3D12Execute", abi::D3d12Execute),
    })
}

/// Loads `libxess.dll` on startup so `crate::dlss` knows whether XeSS-SR is available.
pub fn prepare() -> Result<String, String> {
    if let Some(lib) = LIB.get() {
        return Ok(format!("libxess.dll {}", lib.version_text));
    }
    let mut errors = Vec::new();
    for dir in search_dirs() {
        let candidate = dir.join(LIBRARY);
        match load_from(&candidate) {
            Ok(lib) => {
                let summary = format!(
                    "{} (XeSS {}{})",
                    candidate.display(),
                    lib.version_text,
                    if lib.negate_jitter { ", jitter negated" } else { "" }
                );
                let _ = LIB.set(lib);
                tracing::info!(summary = %summary, "XeSS-SR: library ready");
                return Ok(summary);
            }
            Err(e) => errors.push(e),
        }
    }
    Err(if errors.is_empty() {
        "no search directory for libxess.dll".to_owned()
    } else {
        errors.join("; ")
    })
}

pub(crate) fn ready() -> bool {
    LIB.get().is_some()
}

pub(crate) fn version() -> Option<String> {
    LIB.get().map(|l| l.version_text.clone())
}

unsafe extern "C" fn xess_log(message: *const c_char, level: i32) {
    if message.is_null() {
        return;
    }
    // SAFETY: NUL-terminated string from Intel XeSS runtime.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    match level {
        abi::LOG_ERROR => tracing::error!(target: "xess", "{text}"),
        abi::LOG_WARNING => tracing::warn!(target: "xess", "{text}"),
        abi::LOG_INFO => tracing::info!(target: "xess", "{text}"),
        _ => tracing::debug!(target: "xess", "{text}"),
    }
}

/// Maps FidelityFX context flags + exposure texture availability to XeSS init flags.
pub(crate) fn init_flags(ffx_flags: u32, has_exposure_tex: bool) -> u32 {
    let mut flags = abi::INIT_NONE;
    if ffx_flags & FFX_DISPLAY_RESOLUTION_MV != 0 {
        flags |= abi::INIT_HIGH_RES_MV;
    }
    if ffx_flags & FFX_DEPTH_INVERTED != 0 {
        flags |= abi::INIT_INVERTED_DEPTH;
    }
    if ffx_flags & FFX_MV_JITTERED != 0 {
        flags |= abi::INIT_JITTERED_MV;
    }
    if ffx_flags & FFX_HDR == 0 {
        flags |= abi::INIT_LDR_INPUT_COLOR;
    } else if ffx_flags & FFX_AUTO_EXPOSURE != 0 || !has_exposure_tex {
        flags |= abi::INIT_ENABLE_AUTOEXPOSURE;
    } else {
        flags |= abi::INIT_EXPOSURE_SCALE_TEXTURE;
    }
    flags
}

/// Optimal/min/max input resolution per XeSS quality setting.
type QualitySizes = Option<[[u32; 2]; 3]>;

fn pick_quality(
    render: [u32; 2],
    output: [u32; 2],
    sizes: &[(u32, QualitySizes)],
    current: Option<u32>,
) -> u32 {
    let holds = |s: &[[u32; 2]; 3]| (0..2).all(|i| s[1][i] <= render[i] && render[i] <= s[2][i]);
    if let Some(c) = current
        && sizes.iter().any(|(q, s)| *q == c && s.as_ref().is_some_and(holds))
    {
        return c;
    }
    let area = |s: [u32; 2]| u64::from(s[0]) * u64::from(s[1]);
    if let Some((q, _)) = sizes
        .iter()
        .filter_map(|(q, s)| s.filter(|s| holds(s)).map(|s| (*q, s)))
        .min_by_key(|(_, s)| area(s[0]).abs_diff(area(render)))
    {
        return q;
    }
    // Fallback by ratio if render size sits slightly outside reported bounds.
    let ratio = render[0] as f32 / output[0].max(1) as f32;
    match ratio {
        r if r >= 0.95 => abi::QUALITY_AA,
        r if r >= 0.72 => abi::QUALITY_ULTRA_QUALITY_PLUS,
        r if r >= 0.63 => abi::QUALITY_ULTRA_QUALITY,
        r if r >= 0.56 => abi::QUALITY_QUALITY,
        r if r >= 0.48 => abi::QUALITY_BALANCED,
        r if r >= 0.40 => abi::QUALITY_PERFORMANCE,
        _ => abi::QUALITY_ULTRA_PERFORMANCE,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Config {
    output: [u32; 2],
    quality: u32,
    flags: u32,
}

/// One initialized XeSS D3D12 context. Held via `Arc` inside `HostList::hold`
/// so a replaced context is only destroyed after all GPU lists using it finish.
struct LiveContext {
    handle: abi::Context,
    id: u64,
    config: Config,
    sizes: Vec<(u32, QualitySizes)>,
    velocity_scale: Mutex<Option<[f32; 2]>>,
    exposure_mult: Mutex<Option<f32>>,
    last_dispatch: AtomicU64,
}

// SAFETY: XeSS context handle serialized under `XESS_LOCK`; destroyed on final Arc drop.
unsafe impl Send for LiveContext {}
unsafe impl Sync for LiveContext {}

impl Drop for LiveContext {
    fn drop(&mut self) {
        let Some(lib) = LIB.get() else { return };
        let _lock = XESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: live context; all GPU submissions holding an Arc have completed.
        let code = unsafe { (lib.destroy)(self.handle) };
        tracing::info!(id = self.id, result = abi::result_name(code), "XeSS-SR: context destroyed");
    }
}

impl LiveContext {
    fn create_and_init(
        lib: &Functions,
        device: &ID3D12Device,
        render: [u32; 2],
        output: [u32; 2],
        flags: u32,
        previous_sizes: Option<Vec<(u32, QualitySizes)>>,
    ) -> Result<Self, String> {
        let mut handle: abi::Context = std::ptr::null_mut();
        // SAFETY: live D3D12 device borrowed for context creation.
        let code = unsafe { (lib.create)(device.as_raw(), &mut handle) };
        if !abi::ok(code) || handle.is_null() {
            return Err(format!("xessD3D12CreateContext: {} ({code})", abi::result_name(code)));
        }
        // Capture INFO messages during init (backend/model selection) once, then
        // return to WARNING in release builds to avoid per-frame spam.
        let runtime_log_level = if cfg!(feature = "diagnostics") { abi::LOG_DEBUG } else { abi::LOG_WARNING };
        let init_log_level = if cfg!(feature = "diagnostics") { abi::LOG_DEBUG } else { abi::LOG_INFO };
        // SAFETY: live context and static callback.
        unsafe {
            (lib.set_logging)(handle, init_log_level, xess_log);
        }

        let sizes = previous_sizes.unwrap_or_else(|| query_sizes(lib, handle, output));
        let quality = pick_quality(render, output, &sizes, None);
        let config = Config { output, quality, flags };

        let began = std::time::Instant::now();
        let params = abi::InitParams::new(output, quality, flags);
        // SAFETY: live context and valid init params.
        let init_code = unsafe { (lib.init)(handle, &params) };
        if !abi::ok(init_code) {
            // SAFETY: destroy uninitialized handle on failure.
            unsafe { (lib.destroy)(handle) };
            return Err(format!("xessD3D12Init: {} ({init_code})", abi::result_name(init_code)));
        }
        // SAFETY: lower log verbosity after one-time init.
        unsafe {
            (lib.set_logging)(handle, runtime_log_level, xess_log);
        }

        let mut xefx = abi::Version::default();
        // SAFETY: live context and output version struct.
        let xefx_code = unsafe { (lib.get_xefx_version)(handle, &mut xefx) };
        // SAFETY: live context.
        let opt_code = unsafe { (lib.is_optimal_driver)(handle) };
        let is_intel = crate::host::is_intel();
        let xmx_path = detect_xmx_path(is_intel, opt_code, xefx_code, xefx);
        let id = NEXT_ID.fetch_add(1, Relaxed);
        tracing::info!(
            context = id,
            version = %lib.version_text,
            xefx = format_args!("{}.{}.{} ({})", xefx.major, xefx.minor, xefx.patch, abi::result_name(xefx_code)),
            intel_adapter = is_intel,
            xmx_path,
            optimal_driver = abi::result_name(opt_code),
            quality = abi::quality_name(quality),
            render = format_args!("{}x{}", render[0], render[1]),
            output = format_args!("{}x{}", output[0], output[1]),
            flags = format_args!("{flags:#x}"),
            init_ms = began.elapsed().as_millis() as u64,
            "XeSS-SR: initialized"
        );
        Ok(LiveContext {
            handle,
            id,
            config,
            sizes,
            velocity_scale: Mutex::new(None),
            exposure_mult: Mutex::new(None),
            last_dispatch: AtomicU64::new(0),
        })
    }

    fn accepts(&self, render: [u32; 2], output: [u32; 2], flags: u32) -> bool {
        if self.config.output != output || self.config.flags != flags {
            return false;
        }
        let wanted_quality = pick_quality(render, output, &self.sizes, Some(self.config.quality));
        wanted_quality == self.config.quality
    }
}

fn query_sizes(lib: &Functions, handle: abi::Context, output: [u32; 2]) -> Vec<(u32, QualitySizes)> {
    let out = abi::Size::of(output);
    abi::QUALITIES
        .iter()
        .map(|&q| {
            let (mut opt, mut min, mut max) = (abi::Size::default(), abi::Size::default(), abi::Size::default());
            // SAFETY: live context and stack outputs.
            let code = unsafe { (lib.get_optimal)(handle, &out, q, &mut opt, &mut min, &mut max) };
            let got = abi::ok(code).then_some([opt.pair(), min.pair(), max.pair()]);
            (q, got)
        })
        .collect()
}

/// Per-FidelityFX-context XeSS state held inside `crate::dlss::Context`.
pub(crate) struct Context {
    live: Mutex<Option<Arc<LiveContext>>>,
    refused: Mutex<Option<([u32; 2], [u32; 2], u32)>>,
    dispatches: AtomicU64,
}

impl Context {
    pub(crate) fn new() -> Self {
        Context {
            live: Mutex::new(None),
            refused: Mutex::new(None),
            dispatches: AtomicU64::new(0),
        }
    }
}

/// Dispatch inputs forwarded from `crate::dlss::dispatch`.
pub(crate) struct Inputs {
    pub color: This,
    pub depth: This,
    pub vectors: This,
    pub exposure: This,
    pub out: This,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub jitter: [f32; 2],
    pub scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub planes: [f32; 2],
    pub fov: f32,
}

/// Executes XeSS-SR on `title_list`'s current `HostList`, restoring list state
/// afterward and feeding sharpening + frame generation (`dlssfg::dispatched`).
pub(crate) fn dispatch(ctx: &Context, ffx_flags: u32, title_list: This, inp: Inputs) -> u32 {
    let Some(lib) = LIB.get() else {
        return FFX_ERROR;
    };
    let Some(host) = crate::host::host() else {
        return FFX_ERROR;
    };
    let dispatch_num = ctx.dispatches.fetch_add(1, Relaxed).wrapping_add(1);
    let mut code = FFX_ERROR;
    let mut ran = false;

    crate::list::with_state(title_list, |list, state| {
        ran = true;
        let found = (
            crate::dlss::input_resource(list, inp.color),
            crate::dlss::input_resource(list, inp.depth),
            crate::dlss::input_resource(list, inp.vectors),
            crate::dlss::output_resource(list, inp.out),
        );
        let (Some(color), Some(depth), Some(vectors), Some(out)) = found else {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    colour = found.0.is_some(),
                    depth = found.1.is_some(),
                    motion_vectors = found.2.is_some(),
                    output = found.3.is_some(),
                    "XeSS-SR: dispatch skipped; missing host texture copy (said once)"
                );
            }
            return;
        };
        let exposure_res: Option<&ID3D12Resource> = crate::dlss::input_resource(list, inp.exposure);
        let flags = init_flags(ffx_flags, exposure_res.is_some());

        let (live, old) = {
            let mut slot = ctx.live.lock().unwrap_or_else(|e| e.into_inner());
            let mut refused = ctx.refused.lock().unwrap_or_else(|e| e.into_inner());
            let key = (inp.render, inp.upscale, flags);
            if slot.as_ref().is_some_and(|c| c.accepts(inp.render, inp.upscale, flags)) {
                (slot.clone(), None)
            } else if *refused == Some(key) {
                (None, None)
            } else {
                let prev_sizes = slot
                    .as_ref()
                    .filter(|c| c.config.output == inp.upscale)
                    .map(|c| c.sizes.clone());
                let made = {
                    let _lock = XESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    LiveContext::create_and_init(lib, &host.device, inp.render, inp.upscale, flags, prev_sizes)
                };
                match made {
                    Ok(c) => {
                        *refused = None;
                        let arc = Arc::new(c);
                        let old = slot.replace(arc.clone());
                        (Some(arc), old)
                    }
                    Err(why) => {
                        *refused = Some(key);
                        FAILED.fetch_add(1, Relaxed);
                        tracing::warn!(%why, "XeSS-SR: init failed");
                        (None, None)
                    }
                }
            }
        };
        // Any replaced context is retired behind active GPU work rather than dropped immediately.
        if let Some(old_ctx) = old {
            crate::host::retire(Box::new(old_ctx));
        }
        let Some(live) = live else {
            return;
        };

        crate::cardzones::own(list, "layer: upscaler (XeSS)");
        let jitter = if lib.negate_jitter {
            [-inp.jitter[0], -inp.jitter[1]]
        } else {
            inp.jitter
        };
        let mv_scale = [
            if inp.scale[0] == 0.0 { 1.0 } else { inp.scale[0] },
            if inp.scale[1] == 0.0 { 1.0 } else { inp.scale[1] },
        ];
        let hdr = ffx_flags & FFX_HDR != 0;
        let exp_mult = if hdr && inp.pre_exposure.is_finite() && inp.pre_exposure > 0.0 {
            1.0 / inp.pre_exposure
        } else {
            1.0
        };
        let prev_dispatch = live.last_dispatch.swap(dispatch_num, Relaxed);
        let reset = inp.reset || prev_dispatch == 0 || prev_dispatch.wrapping_add(1) != dispatch_num;

        let mut stamp = gpu_timer(host).and_then(|t| t.begin(&list.list));
        let exec_code = {
            let _lock = XESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            {
                let mut vs = live.velocity_scale.lock().unwrap_or_else(|e| e.into_inner());
                if *vs != Some(mv_scale) {
                    // SAFETY: live context.
                    let rc = unsafe { (lib.set_velocity_scale)(live.handle, mv_scale[0], mv_scale[1]) };
                    if abi::ok(rc) {
                        *vs = Some(mv_scale);
                    }
                }
            }
            {
                let mut em = live.exposure_mult.lock().unwrap_or_else(|e| e.into_inner());
                if *em != Some(exp_mult) {
                    // SAFETY: live context.
                    let rc = unsafe { (lib.set_exposure_multiplier)(live.handle, exp_mult) };
                    if abi::ok(rc) {
                        *em = Some(exp_mult);
                    }
                }
            }
            let use_exp_tex = (flags & abi::INIT_EXPOSURE_SCALE_TEXTURE) != 0;
            let params = abi::ExecuteParams {
                color: color.as_raw(),
                velocity: vectors.as_raw(),
                depth: depth.as_raw(),
                exposure_scale: if use_exp_tex {
                    exposure_res.map_or(std::ptr::null_mut(), ID3D12Resource::as_raw)
                } else {
                    std::ptr::null_mut()
                },
                responsive_mask: std::ptr::null_mut(),
                output: out.as_raw(),
                jitter_x: jitter[0],
                jitter_y: jitter[1],
                exposure: 1.0,
                reset_history: u32::from(reset),
                input_width: inp.render[0],
                input_height: inp.render[1],
                ..Default::default()
            };
            // SAFETY: open host command list, live XeSS context, borrowed valid textures.
            unsafe { (lib.execute)(live.handle, list.list.as_raw(), &params) }
        };
        if abi::ok(exec_code) {
            if let Some(s) = stamp.as_mut() {
                s.finish(&list.list);
            }
            if let Some(s) = stamp.take() {
                list.hold(Box::new(s));
            }
        }

        // XeSS modified D3D12 command list heaps/root signature/PSO.
        state.after_foreign(list);
        // Keep XeSS context alive until this command list completes on the GPU.
        let (ctx_id, ctx_quality, ctx_flags) = (live.id, live.config.quality, live.config.flags);
        list.hold(Box::new(live));

        if abi::ok(exec_code) {
            let count = EVALUATED.fetch_add(1, Relaxed) + 1;
            if count == 1 {
                tracing::info!(
                    context = ctx_id,
                    render = format_args!("{}x{}", inp.render[0], inp.render[1]),
                    output = format_args!("{}x{}", inp.upscale[0], inp.upscale[1]),
                    quality = abi::quality_name(ctx_quality),
                    flags = format_args!("{ctx_flags:#x}"),
                    hdr,
                    depth_inverted = ffx_flags & FFX_DEPTH_INVERTED != 0,
                    auto_exposure = ctx_flags & abi::INIT_ENABLE_AUTOEXPOSURE != 0,
                    exposure_texture = ctx_flags & abi::INIT_EXPOSURE_SCALE_TEXTURE != 0,
                    velocity_scale = ?mv_scale,
                    pre_exposure = inp.pre_exposure,
                    exposure_multiplier = exp_mult,
                    ?jitter,
                    "XeSS-SR: first dispatch executed"
                );
            }
            code = FFX_OK;
            crate::sharpen::record(list, state, out.as_raw(), hdr);
            crate::dlssfg::dispatched(
                list,
                title_list,
                &crate::dlssfg::Dispatched {
                    depth: inp.depth,
                    vectors: inp.vectors,
                    render: inp.render,
                    upscale: inp.upscale,
                    vectors_scale: inp.scale,
                    jitter,
                    reset,
                    planes: inp.planes,
                    fov: inp.fov,
                    depth_inverted: ffx_flags & FFX_DEPTH_INVERTED != 0,
                    vectors_jittered: ffx_flags & FFX_MV_JITTERED != 0,
                    vectors_at_output: ffx_flags & FFX_DISPLAY_RESOLUTION_MV != 0,
                },
            );
        } else {
            FAILED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::error!(
                    result = abi::result_name(exec_code),
                    code = exec_code,
                    "XeSS-SR: xessD3D12Execute failed (said once)"
                );
            }
        }
    });

    if !ran {
        SKIPPED.fetch_add(1, Relaxed);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xess_init_flags_cover_hdr_ldr_and_exposure() {
        // HDR without exposure texture forces auto-exposure.
        let f = init_flags(FFX_HDR | FFX_DEPTH_INVERTED, false);
        assert_ne!(f & abi::INIT_INVERTED_DEPTH, 0);
        assert_ne!(f & abi::INIT_ENABLE_AUTOEXPOSURE, 0);
        assert_eq!(f & abi::INIT_EXPOSURE_SCALE_TEXTURE, 0);
        assert_eq!(f & abi::INIT_LDR_INPUT_COLOR, 0);

        // HDR with exposure texture and no FFX auto-exposure uses exposure scale texture.
        let f2 = init_flags(FFX_HDR | FFX_DEPTH_INVERTED, true);
        assert_ne!(f2 & abi::INIT_EXPOSURE_SCALE_TEXTURE, 0);
        assert_eq!(f2 & abi::INIT_ENABLE_AUTOEXPOSURE, 0);

        // LDR disables exposure flags and sets LDR input flag.
        let f3 = init_flags(FFX_DEPTH_INVERTED | FFX_AUTO_EXPOSURE, true);
        assert_ne!(f3 & abi::INIT_LDR_INPUT_COLOR, 0);
        assert_eq!(f3 & abi::INIT_ENABLE_AUTOEXPOSURE, 0);
        assert_eq!(f3 & abi::INIT_EXPOSURE_SCALE_TEXTURE, 0);
    }

    #[test]
    fn xmx_path_recognizes_intel_optimal_driver_when_xefx_is_zero() {
        let zero = abi::Version::default();
        assert!(detect_xmx_path(true, abi::SUCCESS, abi::SUCCESS, zero));
        assert!(!detect_xmx_path(true, abi::WARNING_OLD_DRIVER, abi::SUCCESS, zero));
        assert!(!detect_xmx_path(false, abi::SUCCESS, abi::SUCCESS, zero));
        let xefx1 = abi::Version { major: 1, minor: 0, patch: 0, reserved: 0 };
        assert!(detect_xmx_path(false, abi::WARNING_OLD_DRIVER, abi::SUCCESS, xefx1));
    }

    #[test]
    fn gpu_us_from_ticks_validates_bounds_and_scales_microseconds() {
        assert_eq!(gpu_us_from_ticks(1000, 3500, 1_000_000), Some(2500));
        assert_eq!(gpu_us_from_ticks(3500, 3500, 1_000_000), None);
        assert_eq!(gpu_us_from_ticks(5000, 3500, 1_000_000), None);
        assert_eq!(gpu_us_from_ticks(0, 1000, 0), None);
        assert_eq!(gpu_us_from_ticks(0, 10_000_000, 1_000_000), None);
    }
}

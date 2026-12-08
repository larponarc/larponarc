//! Lightweight, lock-free runtime telemetry shared across `larp-loader` and
//! `larp-gpu` (reported in the periodic perf log and F9 perf overlay).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Emulated console `#UD` instruction classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum UdClass {
    Clzero = 0,
    ClzeroLoop = 1,
    Extrq = 2,
    Insertq = 3,
    Clwb = 4,
    Other = 5,
}

pub const UD_CLASS_COUNT: usize = 6;

static UD_COUNTS: [AtomicU64; UD_CLASS_COUNT] = [const { AtomicU64::new(0) }; UD_CLASS_COUNT];
static LIST_CUTS: AtomicU64 = AtomicU64::new(0);
static PSO_WAIT_US: AtomicU64 = AtomicU64::new(0);
static FENCE_WAIT_US: AtomicU64 = AtomicU64::new(0);

/// Latest per-second breakdown published by `larp-gpu::host`'s meter for the
/// F9 perf overlay (stored as `f32::to_bits`, NaN until the first second).
static OV_UD_PER_S: AtomicU32 = AtomicU32::new(u32::MAX);
static OV_CUTS_PER_FRAME: AtomicU32 = AtomicU32::new(u32::MAX);
static OV_PSO_WAIT_MS: AtomicU32 = AtomicU32::new(u32::MAX);
static OV_FENCE_WAIT_MS: AtomicU32 = AtomicU32::new(u32::MAX);
static OV_GUEST_MS: AtomicU32 = AtomicU32::new(u32::MAX);

/// Monotonic snapshot of raw counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub ud: [u64; UD_CLASS_COUNT],
    pub list_cuts: u64,
    pub pso_wait_us: u64,
    pub fence_wait_us: u64,
}

impl Counters {
    pub fn ud_total(self) -> u64 {
        self.ud.iter().sum()
    }

    pub fn saturating_sub(self, earlier: Self) -> Self {
        Self {
            ud: std::array::from_fn(|i| self.ud[i].saturating_sub(earlier.ud[i])),
            list_cuts: self.list_cuts.saturating_sub(earlier.list_cuts),
            pso_wait_us: self.pso_wait_us.saturating_sub(earlier.pso_wait_us),
            fence_wait_us: self.fence_wait_us.saturating_sub(earlier.fence_wait_us),
        }
    }
}

/// Per-second telemetry figures for the F9 overlay.
#[derive(Clone, Copy, Debug)]
pub struct OverlaySnapshot {
    pub ud_per_s: f32,
    pub ud_total: u64,
    pub cuts_per_frame: f32,
    pub pso_wait_ms: f32,
    pub fence_wait_ms: f32,
    pub guest_ms: f32,
}

#[inline]
pub fn record_ud(class: UdClass) {
    UD_COUNTS[class as usize].fetch_add(1, Ordering::Relaxed);
}

#[inline]
pub fn record_list_cut() {
    LIST_CUTS.fetch_add(1, Ordering::Relaxed);
}

#[inline]
pub fn record_pso_wait_us(us: u64) {
    PSO_WAIT_US.fetch_add(us, Ordering::Relaxed);
}

#[inline]
pub fn record_fence_wait_us(us: u64) {
    FENCE_WAIT_US.fetch_add(us, Ordering::Relaxed);
}

pub fn snapshot() -> Counters {
    Counters {
        ud: std::array::from_fn(|i| UD_COUNTS[i].load(Ordering::Relaxed)),
        list_cuts: LIST_CUTS.load(Ordering::Relaxed),
        pso_wait_us: PSO_WAIT_US.load(Ordering::Relaxed),
        fence_wait_us: FENCE_WAIT_US.load(Ordering::Relaxed),
    }
}

pub fn publish_second(
    ud_per_s: f64,
    cuts_per_frame: f64,
    pso_wait_ms: f64,
    fence_wait_ms: f64,
    guest_ms: f64,
) {
    OV_UD_PER_S.store((ud_per_s as f32).to_bits(), Ordering::Relaxed);
    OV_CUTS_PER_FRAME.store((cuts_per_frame as f32).to_bits(), Ordering::Relaxed);
    OV_PSO_WAIT_MS.store((pso_wait_ms as f32).to_bits(), Ordering::Relaxed);
    OV_FENCE_WAIT_MS.store((fence_wait_ms as f32).to_bits(), Ordering::Relaxed);
    OV_GUEST_MS.store((guest_ms as f32).to_bits(), Ordering::Relaxed);
}

pub fn overlay() -> Option<OverlaySnapshot> {
    let ud_per_s = f32::from_bits(OV_UD_PER_S.load(Ordering::Relaxed));
    if ud_per_s.is_nan() {
        return None;
    }
    Some(OverlaySnapshot {
        ud_per_s,
        ud_total: snapshot().ud_total(),
        cuts_per_frame: f32::from_bits(OV_CUTS_PER_FRAME.load(Ordering::Relaxed)),
        pso_wait_ms: f32::from_bits(OV_PSO_WAIT_MS.load(Ordering::Relaxed)),
        fence_wait_ms: f32::from_bits(OV_FENCE_WAIT_MS.load(Ordering::Relaxed)),
        guest_ms: f32::from_bits(OV_GUEST_MS.load(Ordering::Relaxed)),
    })
}

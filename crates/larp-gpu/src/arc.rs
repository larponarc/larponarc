//! Intel Arc command-memory protections, adapted from Darner's reports of
//! Arc cards losing the device after command memory was released. They are
//! on only when the host adapter is an Intel Arc card (or `LARP_ARC=1`);
//! other cards behave as before.
//!
//! - `LARP_ARC=1|0`: force the protections on or off.
//! - `LARP_COMMAND_MEMORY=keep|release`: never release dropped command lists.
//! - `LARP_LIST_CUT=<units>`: units per host list (default 256 on Arc, off
//!   elsewhere; 0 turns it off). A draw, dispatch or indirect record is 4
//!   units, a state, barrier or copy call 1.
//! - `LARP_LIST_CUT_MESH=<units>`: units of a mesh dispatch (default 16).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

static ARC: AtomicBool = AtomicBool::new(false);
static B_SERIES: AtomicBool = AtomicBool::new(false);

/// Whether an Arc card's name is a B-series (Battlemage) one: "B580", "Pro B50".
/// The integrated "140V"-style Xe2 names are not.
fn is_b_series(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["arc(tm) b", "arc b", "arc(tm) pro b", "arc pro b"]
        .iter()
        .any(|p| name.split(p).nth(1).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit())))
}

fn switch(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|v| v.trim() != "0")
}

/// Whether a mesh pipeline is replaced by a rest pipeline after its draw.
pub(crate) fn mesh_rest() -> bool {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    ASKED.get_or_init(|| switch("LARP_MESH_REST")).unwrap_or_else(|| ARC.load(Relaxed))
}

/// Whether mesh draws with a depth target and no colour target (shadow
/// tiles) are left out: Arc cards other than the B-series.
pub(crate) fn skips_depth_mesh() -> bool {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    ASKED
        .get_or_init(|| switch("LARP_DEPTH_MESH_SKIP"))
        .unwrap_or_else(|| ARC.load(Relaxed) && !B_SERIES.load(Relaxed))
}

/// Whether typed buffer views are widened: an Arc card takes a typed view's
/// element count as its length in bytes for raw accesses through it.
pub(crate) fn wide_typed_views() -> bool {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    ASKED.get_or_init(|| switch("LARP_WIDE_TYPED_VIEWS")).unwrap_or_else(|| ARC.load(Relaxed))
}

/// The elements a typed view is made with: as many as it has bytes, or as
/// the buffer of `width` bytes has left, and never fewer than `count`.
pub(crate) fn wide_typed(bytes: u64, first: u64, count: u32, width: u64) -> u32 {
    if bytes < 2 {
        return count;
    }
    let left = (width / bytes).saturating_sub(first);
    let wide = (u64::from(count) * bytes).min(left).min(u64::from(u32::MAX));
    wide.max(u64::from(count)) as u32
}

/// Whether the adapter is an Intel Arc card.
fn is_arc(vendor: u32, name: &str) -> bool {
    vendor == 0x8086 && name.to_ascii_lowercase().contains("arc")
}

/// Whether the protections are on, from `LARP_ARC` or the card.
fn enabled(asked: Option<&str>, vendor: u32, name: &str) -> bool {
    match asked {
        Some("1") => true,
        Some("0") => false,
        _ => is_arc(vendor, name),
    }
}

/// Called once the host device is made, before any list is recorded.
pub(crate) fn detect(vendor: u32, name: &str) {
    let on = enabled(std::env::var("LARP_ARC").ok().as_deref(), vendor, name);
    ARC.store(on, Relaxed);
    B_SERIES.store(is_b_series(name), Relaxed);
    if on {
        tracing::info!(
            adapter = name,
            keep_command_memory = keeps_command_memory(),
            list_cut = ?list_cut(),
            "host device: Intel Arc protections on (LARP_ARC=0 turns them off)"
        );
    }
}

/// Whether dropped command lists stay alive.
pub(crate) fn keeps_command_memory() -> bool {
    static ASKED: OnceLock<Option<String>> = OnceLock::new();
    match ASKED.get_or_init(|| std::env::var("LARP_COMMAND_MEMORY").ok()).as_deref() {
        Some("keep") => true,
        Some("release") => false,
        _ => ARC.load(Relaxed),
    }
}

/// Counts a host list kept alive, saying so at each doubling.
pub(crate) fn note_kept() {
    static KEPT: AtomicU64 = AtomicU64::new(0);
    let n = KEPT.fetch_add(1, Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::info!(n, "Intel Arc: dropped host lists whose command lists are kept alive");
    }
}

fn number(name: &str) -> Option<u32> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// The host list limit and the units of a mesh dispatch, or `None` for no cut.
pub(crate) fn list_cut() -> Option<(u32, u32)> {
    static ASKED: OnceLock<(Option<u32>, Option<u32>)> = OnceLock::new();
    let (cut, mesh) = *ASKED.get_or_init(|| (number("LARP_LIST_CUT"), number("LARP_LIST_CUT_MESH")));
    limits(cut, mesh, ARC.load(Relaxed))
}

fn limits(cut: Option<u32>, mesh: Option<u32>, arc: bool) -> Option<(u32, u32)> {
    let cut = cut.unwrap_or(if arc { 256 } else { 0 });
    (cut != 0).then(|| (cut, mesh.unwrap_or(16).clamp(4, 256)))
}

/// The units of a draw or dispatch (`records` 1) or of an indirect
/// execution of up to `records`; a mesh one weighs `mesh_units` for its first.
pub(crate) fn weight(mesh: bool, records: u32, mesh_units: u32) -> u32 {
    let records = records.max(1);
    if mesh {
        mesh_units.saturating_add((records - 1).saturating_mul(4))
    } else {
        records.saturating_mul(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_intel_arc_cards_are_on_by_default() {
        assert!(enabled(None, 0x8086, "Intel(R) Arc(TM) B580 Graphics"));
        assert!(!enabled(None, 0x8086, "Intel(R) UHD Graphics 770"));
        assert!(!enabled(None, 0x10de, "NVIDIA GeForce RTX 4070"));
        assert!(!enabled(None, 0x1002, "AMD Radeon RX 9070"));
        assert!(!enabled(Some("0"), 0x8086, "Intel(R) Arc(TM) A770 Graphics"));
    }

    #[test]
    fn b_series_names_and_widened_views() {
        assert!(is_b_series("Intel(R) Arc(TM) B580 Graphics"));
        assert!(is_b_series("Intel(R) Arc(TM) Pro B50 Graphics"));
        assert!(!is_b_series("Intel(R) Arc(TM) A770 Graphics"));
        assert!(!is_b_series("Intel(R) Arc(TM) 140V GPU"));
        assert_eq!(wide_typed(4, 0, 256, 4096), 1024);
        assert_eq!(wide_typed(4, 0, 256, 1024), 256);
        assert_eq!(wide_typed(1, 0, 256, 4096), 256);
    }

    #[test]
    fn limits_and_weights() {
        assert_eq!(limits(None, None, false), None);
        assert_eq!(limits(None, None, true), Some((256, 16)));
        assert_eq!(limits(Some(0), None, true), None);
        assert_eq!(limits(Some(8), Some(1), false), Some((8, 4)));
        assert_eq!(weight(false, 1, 16), 4);
        assert_eq!(weight(true, 1, 16), 16);
        assert_eq!(weight(false, 10, 16), 40);
        assert_eq!(weight(true, 3, 16), 24);
    }
}

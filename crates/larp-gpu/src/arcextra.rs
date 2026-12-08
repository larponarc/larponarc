//! Two Intel Arc fixes adapted from Darner (Oguzhan's B580 build).
//!
//! - `LARP_WIDE_TYPED_VIEWS` (on for Intel): raw accesses through a typed
//!   buffer view reach only as many bytes as it has elements, which washed
//!   the picture out to white. The views are made longer.
//! - `LARP_DEPTH_MESH_SKIP` (on for Arc cards other than the B-series):
//!   mesh draws with no colour target are not issued; costs some shadows.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static INTEL: AtomicBool = AtomicBool::new(false);
static OLDER_ARC: AtomicBool = AtomicBool::new(false);

/// An Arc card that is not a "B580"-style B-series one.
fn older_arc(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let b_series = ["arc(tm) b", "arc b", "arc(tm) pro b", "arc pro b"]
        .iter()
        .any(|p| name.split(p).nth(1).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit())));
    name.contains("arc") && !b_series
}

/// Called for an Intel host adapter, before any view or list is made.
pub(crate) fn detect(name: &str) {
    INTEL.store(true, Relaxed);
    OLDER_ARC.store(older_arc(name), Relaxed);
}

fn switch(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|v| v.trim() != "0")
}

pub(crate) fn wide_typed_views() -> bool {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    ASKED.get_or_init(|| switch("LARP_WIDE_TYPED_VIEWS")).unwrap_or_else(|| INTEL.load(Relaxed))
}

pub(crate) fn skips_depth_mesh() -> bool {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    ASKED.get_or_init(|| switch("LARP_DEPTH_MESH_SKIP")).unwrap_or_else(|| OLDER_ARC.load(Relaxed))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_arc_names_and_widened_views() {
        assert!(older_arc("Intel(R) Arc(TM) A770 Graphics"));
        assert!(!older_arc("Intel(R) Arc(TM) B580 Graphics"));
        assert!(!older_arc("Intel(R) UHD Graphics 770"));
        assert_eq!(wide_typed(4, 0, 256, 4096), 1024);
        assert_eq!(wide_typed(4, 0, 256, 1024), 256);
    }
}

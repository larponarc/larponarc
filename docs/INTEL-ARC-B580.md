# CNF-Larp for Intel Arc B580 (Battlemage) — Technical Guide & Changelog (`v4.1`)

> **Release Tag:** `v2026.12.07-b580-v4.1`
> **Base:** `gamingwithhomie/larp` (`v1.2.3-amd.1` @ `652b248`, excluding `#1450` WDDM residency crash on Xe2)
> **Target Hardware:** Intel Arc B580 12 GB (Xe2 / Battlemage, PCI vendor `0x8086`) on Windows 11, driver `32.0.101.9175`
> **License:** GNU GPLv3 (`LICENSE`) — complete corresponding source code included.
> **Disclaimer:** Contains **no game files, no assets, no saves, no personal configs, and no precompiled game shader blobs**.

---

## What Changed Since `v2026.12.07-b580` (`C1`–`C7`)

### 1. Visual & Shader Fixes (`v3` + `v4`)
- **Fixed `8×8` night / interior shadow checkerboard (`LARP_LDS_WAVE_FENCE`, default ON on Intel `0x8086`):**
  - Root cause: unsplit compute waves (`!split_lds`, including `group <= 32` such as `4×8` shadow mask passes) relied on lockstep intra-wave LDS ordering without `s_barrier`. Intel IGC reorders LDS accesses across SIMD16 halves of a Wave32, leaving random `8×8` lit/dark tiles in night and interior scenes.
  - Fix: emit `dx.op.barrier` mode `8` (TGSM memory fence, no threadgroup sync wait) before `Fields::Ds` accesses (excluding `ds_swizzle*` and `*permute*`) in unsplit compute waves, ported from Darner `d5c0c45` / `40e1af8`.
  - Includes emergency per-hash kill-switch `Rule::NoLdsFence` (`by_hash.rs`), cache-key isolation in `larp-shader` (`SWITCHES`), `shader_cache.rs`, and `pipeline/blobs.rs`, and unit test `an_unsplit_wave_fences_its_lds_accesses`.
- **Fixed Intel Xe2 `v_perm_b32` constant-selector miscompile:**
  - Intel IGC miscompiled the 4-way `bswap` shift/OR idiom for selector `0x0405_0607` (`0x04F34204 != 0x04F34281`).
  - On Intel (`host_is_intel()`), constant-selector `v_perm_b32` now lowers via explicit per-byte shift/mask/OR without INT64 (`perm_b32_constant_and_dynamic_selectors_match_rdna2` passes on live Arc B580 hardware + WARP).
- **RT local shadows above Low & `v_interp_p2_f16` fixes:**
  - Plain-visibility shadow atlas fix (`0511c89`, `affluentlizard`) and `v_interp_p2_f16` omod/clamp/high-half fix (`a8ff197`, `Gimzzy`).
- **Exposure histogram UAV barrier (`#1156` Patch 3):**
  - Full UAV-to-compute barrier before exposure histogram/meter dispatches (`214cae4f6e1ef745`, `e622b718b6d9b057`).

### 2. Intel XeSS Super Resolution (XMX) & Frame Generation (`v2` + `v3a`)
- **Intel XeSS-SR `2.0.2` (`bin/xess/libxess.dll`):**
  - Automatically selected on Intel Arc GPUs when `libxess.dll` is present, running on the **hardware XMX path** (`xmx_path=true`, `~1.10 ms` GPU time at `2560×1440` Quality/Balanced).
  - Live D3D12 GPU timestamp measurement (`xess_ms`) reported in the F9 performance overlay and 5-second telemetry log.
- **Intel XeSS Frame Generation `1.3.1` + XeLL `1.3.2` (opt-in, default OFF):**
  - Enable with `LARP_XESS_FG=2` (or `3`/`4`). Uses single swap-chain ownership and cleanly disables conflicting DLSS-FG/FSR-FG/Anti-Lag paths.

### 3. Performance & Stability (`v2` + `v3` + `v4.1` — `v1.2.4` batch + `PR #2606`)
- **`mimalloc` v3 global allocator (`#2100`):** eliminates Windows system-heap lock contention across recording and shader-translation threads.
- **Skip untouched empty command lists (`#1230`):** avoids submitting empty title lists to `ExecuteCommandLists` (fully compatible with `LARP_LIST_CUT=256` and `LARP_COMMAND_MEMORY=keep`).
- **Fixed-function state deduplication (`#1557`):** eliminates redundant D3D12 fixed-function calls and per-draw depth-bounds `QueryInterface`.
- **Fast-path `execute_own` & backbuffer barrier elision (`#1448`)** and **shared heap copy slabs (`#1717` `ownedslab.rs`)**.
- **Macro-tile cache-line coalesced texture detile/tile (`#1716`)** and **draw `stage_lists` scratch-vector reuse (`PR #2606`)**.
- **`clzero` state-reset loop patch (`#2230`):** eliminates ~100% of `clzero` `#UD` VEH exceptions on Intel CPUs.
- **Range-allocator recursive lock (`#709`):** wraps the title's slot-ensure routine (`0xbc0380` / `0xad52db`) to prevent worker free-list corruption hangs/crashes (`#395`). Verified live on title binary (`heads adjacent: true`).
- **Additional crash fixes:** `copystat` realloc race (`#2537`), `clwb_loop` `wrapping_mul` (`#2288`), opt-in `LARP_NO_HOLD=1` fast on-demand startup, and `#UD`/list-cut/PSO-wait/guest-ms telemetry.
- *(Note: upstream `#1450` WDDM `SetResidencyPriority` is intentionally excluded because it triggers a heap corruption crash `0xC0000374` inside `igd12um64xe2.dll 101.9175`; `#2007` pipeline refactor was also deferred pending upstream compile-time feedback.)*

### 4. Audio & Default Settings (`v3a`)
- **English UI default (`en`):** display language defaults to English instead of system locale unless explicitly configured in F10 / `settings.ini` or set to `auto`.
- **DelusionFix 1.6.0 XMA / DSP audio improvements:** Windows MMCSS `Pro Audio` priority (`LARP_AUDIO_PRIORITY=1`), 50 ms tail hold (`LARP_XMA_HOLD_MS=50`), split-frame carry (`LARP_XMA_CARRY=1`), atomic `Context::set_field`, x86 FTZ/DAZ denormal flush (`LARP_DENORMALS=flush`), and per-stream DSP mutex.
- **Stock default package settings:** the release launcher does **not** force custom resolution, framegen, weather, or personal `settings.ini` overrides — configure resolution, upscaler quality, and graphics options freely via **F10**.

---

## Automatic Intel Arc Defaults (Vendor `0x8086`)

All Intel workarounds activate automatically when `VendorId == 0x8086` (other GPU vendors are unaffected):

| Variable | Intel Default | Override | Purpose |
|---|---|---|---|
| `LARP_NO_LIVE_QUADS` | `all` | `0` | Prevents `0x887A0020` driver internal errors in pixel shaders (`C1`). |
| `LARP_LDS_WAVE_FENCE` | `1` | `0` | Emits TGSM fence (`barrier(8)`) in unsplit compute waves — fixes `8×8` night/interior checkerboard (`v4`). |
| `LARP_ALLOCATOR_PER_LIST` | `1` | `0` | Per-list pooled `ID3D12CommandAllocator` against 64 KiB chunk-boundary faults (`C7`). |
| `LARP_LIST_CUT` / `_MESH` | `256` / `8` | `0` | Splits long command lists to prevent `0x8000...f000` GPU page faults (`C7`). |
| `LARP_COMMAND_MEMORY` | `keep` | `release` | Retains recorded command lists/allocators in pools on Intel Arc (`C7`). |
| `LARP_MESH_REST` | `bind` | `draw` / `off` | Unbinds mesh PSOs via minimal rest pipeline before non-mesh work/barriers (`C5`+`C7`). |
| `LARP_UPSCALER` | `xess` *(if DLL present)* | `fsr` / `off` | Uses Intel XeSS-SR `2.0.2` (XMX hardware path). |
| `LARP_PIPELINE_WAIT_MS` | *(unset; `8` in `.bat`)* | `0` | 120-frame non-blocking budget for graphics PSO compiles (`C6`). |

### Optional User Switches (Off by Default)
- `LARP_NO_HOLD=1` — skips the initial ~80k graphics pipeline preload (reaches 3D in ~1–2 min instead of ~25–30 min, at the cost of on-demand compile stutters during early play). Provided in `launch\run-b580-fast-start.bat`.
- `LARP_XESS_FG=2` — enables Intel XeSS Frame Generation `2x` (`2`..`4`) + XeLL low latency.
- `LARP_CONSOLE_INSN=1` — opt-in in-place patching of remaining `monitorx`/`mwaitx` console instructions.
- `LARP_WEATHER=classic` — opt-in classic weather restoration (rain/storms/fog).
- **Optional RT FPS preset (in F10 or `data\7952987A\settings.ini`):** if you want higher GPU FPS in heavy city/interior scenes while keeping RT lighting clean, try:
  ```ini
  rt_local_shadows = low
  bvh_quality = low
  shadow_soft_shadows = low
  rt_directional_shadows = medium
  ```

---

## Known Issues (Arc B580, Driver `32.0.101.9175`)
1. **Partial local-light shadows:** Some local light sources can still cast incomplete/partial shadows (for example, casting only a character's head shadow or part of a vehicle's shadow).
2. **Dense city & interior GPU load:** With full stock Hardware RT enabled, Arc B580 is GPU-bound in dense city scenes and heavy interiors (e.g., ~7 FPS inside the strip club; ~10–15+ FPS outdoors/general gameplay depending on resolution and XeSS mode). Lowering RT settings (`low/low/low/medium` above) or XeSS mode (`Balanced`/`Performance`) significantly reduces GPU time.
3. **First launch shader compilation:** Because `v4`/`v4.1` updates DXIL translation (`LARP_LDS_WAVE_FENCE` + `perm_b32`), caches from `v2026.12.07-b580` (`C7`) must recompile once into the portable `.\cache\` folder (subsequent `v4.1` starts load cached blobs directly).
4. **Pre-existing B580 hardware unit test:** `larp-shader::emit::buffer_tests::gpu::d16_data_of_integer_views_picked_from_the_heap_keeps_its_bits` still fails on B580 hardware (passes on WARP; unrelated to these patches). All other `74/74` `larp-shader` tests (including `perm_b32` and `an_unsplit_wave_fences_its_lds_accesses`) and `259/259` `larp-gpu` tests pass.

---

## Verification Summary (`v4.1`)
- **Test Rig:** Intel Core i5-13400F · Intel Arc B580 12 GB (driver `32.0.101.9175`, ReBAR ON) · 32 GB DDR4-2933 · Windows 11 26H2 (`26300.9974`).
- **Unit tests (`--release --offline`):** `larp-shader` **74/74** (incl. `perm_b32` & `an_unsplit_wave_fences_its_lds_accesses`), `larp-shader --test sources` **1/1**, `larp-gpu` **259/259**, `larp-game` **61/61**, `larp-formats` **49/49**, `larp-loader` **11/11**.
- **Runtime smoke & manual play (`v4` / `v4.1`):** `0× 0x887A0006`, `0× 0x887A0020`, `panics=0`, `87/87` replacement DXILs usable (`refused=0`), `8×8` checkerboard eliminated in prison/night interiors, XeSS-SR `xmx_path=true` (`1.10 ms`), XMA `Pro Audio (MMCSS)`, `#709` range allocator verified (`heads adjacent: true`).

---

## Credits & License
- **Upstream:** [`gamingwithhomie/larp`](https://github.com/gamingwithhomie/larp) (`v1.2.3-amd.1` & `v1.2.4` commits), GNU GPLv3.
- **Intel Arc B580 command-memory & LDS wave-fence research:** Oğuzhan (Darner B580 `rel4`–`rel10`, commit `d5c0c45` / `40e1af8`) and the Intel Arc modding community (`kisekinopureya`, `Eren Yeager`, et al.).
- **Additional community fixes:** `iceboerg00/larp-amd` (XeSS-FG/XeLL), `cuddlyblanket/larp-frontier` / DelusionFix 1.6.0 (audio/weather/console insns), `affluentlizard` (RT local shadows), `Gimzzy` (`v_interp_p2_f16`), `RicerBoy/DropItLikeItsHot` (RT preset research).
- **Intel XeSS SDK:** redistributed with `bin/xess/intel-xess-license.txt`.

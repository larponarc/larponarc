# LarpCity 1.2.4: Intel Arc stability build

Based on `larp-1.2.4-amd`. **Not yet compiled on Windows or run on any GPU.**
The crash fix is a hypothesis until it is tested on an Arc card.

## Build
Push this folder (including `.github`) to a GitHub repository. In Actions, open
"Windows x64 release package" and download `LarpCity-1.2.4-arc-windows-x64`.
`build-logs` holds the build and test output. A red run with a package means
tests failed.

## Run
1. Extract the zip.
2. NVIDIA DLSS / AMD FSR runtime DLLs are not in the source: copy `bin\dlss` and
   `bin\fsr` from your existing LarpCity package.
3. Run `1-Select-Game-Folder.bat`, then a `3-`, `4-` or `5-Play` launcher.

## New settings (on by default only on Intel Arc)
| Variable | Default on Arc | Meaning |
|---|---|---|
| `LARP_ARC` | auto | `1` / `0` forces the protections on / off |
| `LARP_COMMAND_MEMORY` | `keep` | `release` restores normal release |
| `LARP_LIST_CUT` | `256` | units per host list (4 a draw/dispatch/indirect record, 1 a state/barrier/copy call), `0` = off |
| `LARP_LIST_CUT_MESH` | `16` | units of one mesh dispatch |
| `LARP_MESH_REST` | on | `0` leaves mesh pipelines bound |
| `LARP_WIDE_TYPED_VIEWS` | on | `0` stops widening typed views (white-screen fix) |
| `LARP_DEPTH_MESH_SKIP` | on for non-B-series | skips shadow-tile mesh draws; costs some shadows. Integrated Xe2 (e.g. 140V) counts as non-B |

Keeping command lists uses more memory over a long session. If the game runs
out, try `LARP_COMMAND_MEMORY=release`.

## Darner mechanisms
| Item | Status |
|---|---|
| Keep command memory | Added. Larp already pools allocators for good; dropped command lists are now kept too, and the idle pool is 4x larger. |
| Cost-weighted list cut, thresholds | Added, on Larp's existing split path. Splits happen only after a draw or dispatch. |
| Queue waits, split and cut at memory waits, deadlock avoidance | Already present in Larp (`queue.rs`, `list.rs`); unchanged. |
| Mesh rest | Added, simplified: after every mesh draw. Higher bind cost than Darner's. This also replaces the guard. |
| Mesh run, `sig` rest, `LIST_CUT_MESH_KEPT` | Not ported: performance refinements of mesh rest. |
| Depth mesh skip | Added (Arc other than B-series). |
| Intel shader changes (`LDS_WAVE_FENCE` shadow-tile fix, legacy multiply, wave pairs, fence scopes) | Not ported: shader translator changes. Expect possible wrong 8x8 shadow tiles. |
| Raw twin views and other typed-view extras | Not ported. |
| Typed buffer `NumElements` white screen | Added: typed views are widened on Arc. |
| Shader line 226 flashbang | Not applied. No such fix or shader could be identified. |
| Shader compile / pipeline / allocation speedups | Not changed: nothing measured to justify them. |
| XeSS SR, XeSS FG, XeLL | Not added, as requested. |

Other vendors keep the previous behavior; DLSS, FSR and frame generation code
is untouched. The D3D12 Agility SDK is not bundled (Windows' own D3D12 is used).
If the original package has `bin\D3D12`, copy it over too.

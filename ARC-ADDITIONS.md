# Additions on top of cnf-larp-arc-b580 v4.1

Not compiled or run after these changes. Base notes: `docs/INTEL-ARC-B580.md`.

| Change | Switch |
|---|---|
| Typed buffer views widened on Intel (white screen) | `LARP_WIDE_TYPED_VIEWS=0` off |
| Depth-only mesh draws skipped on non-B-series Arc | `LARP_DEPTH_MESH_SKIP=0` off |
| Mesh dispatch costs 16 list-cut units (was 8) | `LARP_LIST_CUT_MESH=8` restores |
| Indirect execution costs 4 units per record (was 4 in all) | none |
| GitHub Actions Windows build: `.github/workflows/arc-release.yml` | |

Not added: Oguzhan's mesh `sig` rest, mesh run, and the line 226 flashbang fix
(file unknown). The package ships no XeSS DLLs, so XeSS stays inactive.

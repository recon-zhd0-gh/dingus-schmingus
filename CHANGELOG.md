# Changelog

All notable changes to `dingus-schmingus` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [2.0.0-alpha.3] - 2026-12-07

### Added
- **Unattended Opening-Cutscene Skip (`03284dcf4`):** Automated benchmark mode (`larp-core/src/bench.rs`, `larp-hle/src/modules/gameinput.rs`) now maintains a persistent virtual slot-0 Xbox gamepad and pulses `Left Shift` + `Gamepad A` holds during startup (`26..58 s`) to reliably skip the opening cutscene without triggering controller-disconnect dialogs (`0.0 %` `<5 ms` menu frames across 30+ consecutive runs).
- **Hard 10.5 GiB Host RAM Ceiling & Shed Ladder (`62b9d89c4`, #57):** Deterministic multi-stage host memory reclamation keeping sustained 5-minute gameplay under `10.0 GB` RAM.
- **Opt-In Title-Only Memory Accounting (`597f9c2bf`, #72):** `LARP_TITLE_MEMORY=title` tracks title allocations separately (`gamingwithhomie/larp#1491`).

### Performance & Memory
- **VRAM Footprint Below 11.0 GB (`-1.7 GB` vs `alpha.1`):**
  - Tiered WDDM residency priorities (`3d2cba410`, #75 / `larp#1450`) to prevent VRAM eviction stalls.
  - Earlier mip-cache and upload memory return (`17c6f8453`, #43 / `larp#1256`).
  - Small GPU-owned host copies placed in shared heaps (`a0374f95c`, #94 / `larp#1717`).
  - Placeholder join without redundant splits in `xmem` (`def1a9881`, #95 / `larp#2392`).
  - Notify `mips::landed(false)` when dropping unrun DirectStorage mip reads (`93d67cef1`, #86 / `larp#2231`).
- **Frame Pacing, Copy-Queue & CPU/GPU Overhead (`+17 %` 1%-Low FPS, `-79 %` >50 ms Stutters):**
  - Coalesced contiguous copy-queue regions, stack-first `outside()`, and lock-free heapfeed metadata (`1b0a9fcef`, #77 / `larp#1602`).
  - Immediate copy-fence signaling after submission uploads to overlap with command prep (`dd43b705c`, #78 / `larp#1161`).
  - Limited root-constant updates to the changed word range (`485c670f9`, #76 / `larp#1065`).
  - Stamped prefix cursor in `slotfree` eliminating `O(N^2)` queue rescans (`15ed1e361`, #58 / `larp#1576`).
  - Zero-allocation clean-guard scan, binary-searched ahead runs, and single-block VEH fast path in `watch.rs` (`21c39d6ce`, #62 / `larp#1587`).
  - Lock-free empty checks, `O(log N)` private-data cleanup, `SetName` fast path, and `NAMED` leak fix in `object.rs` (`9a0bf255f`, #70 / `larp#1765`).
  - Ray-tracing `RwLock` structure reads + cached immutable GPU VAs (`75c07a394`, #44 / `larp#1202`), hoisted `3x4` transform loads (`41356cb04`, #54 / `larp#1278`), and sorted-cursor instance table scans (`a3e317a65`, #85 / `larp#2167`).
  - Macro-tile cache-line coalesced texture detile/tile and static swizzle LUTs (`5e98e312e`, #96 / `larp#1716`); 3D thick mip-chain tiling optimization (`c75fb50ff`, #64 / `larp#1436`).
  - Single-pass mapped-view alias lookup (`da16607ab`, #80 / `larp#1926`), hoisted depth-twin plane state (`057a4aa81`, #47 / `larp#1041`), idle `query::drawn` mutex skip (`f45d6014b`, #46 / `larp#1200`), last-writer copy-span retention (`5a83ced88`, #55 / `larp#1070`), pager resting-block reuse (`1a0ac5ff3`, #63 / `larp#1683`), debug-only heap-span byte counting (`df393f8ba`, #73 / `larp#1481`), and `quad_mask` wait-budget skip (`ca7925a23`, #50 / `larp#1277`).

### Fixed
- **Rendering Fidelity:** Fixed approximate Wave32 reflection, probe, and shadow passes plus `Shade` widening (`939130c04`, #65); included DLSS model directory in Streamline plugin search paths (`2bf145f95`, #49 / `larp#1250`); kept quad pipeline keys separate after interrupted appends (`44e0873a3`, #89 / `larp#2074`); treated passed-over rectangle fallbacks as skipped rather than refused (`daf2e8762`, #81 / `larp#2066`).
- **Stability & Concurrency:** Eliminated `XAsyncGetStatus(wait=true)` TOCTOU race (`a1d7ed69f`, #93 / `larp#2287`) and `pending_with`/`GetResult` UAF races (`42f632ee2`, #71 / `larp#1742`); fixed DirectStorage HoL staging blocking with fairness bound (`1057050d0`, #61 / `larp#1549`); validated detour target protection before mutation (`84bdb7c30`, #92 / `larp#2302`); saturated sparse-buffer range arithmetic (`00a0426b5`, #88 / `larp#2197`); dropped per-heap caches on descriptor-heap destruction (`81d724cc7`, #69 / `larp#1836`); prevented debug telemetry from triggering early D3D12 init (`dc4558137`, #82 / `larp#2013`); preserved unreadable save blobs during legacy `xgamesave` migration (`bb9ba1d40`, #74 / `larp#1760`).

### Benchmarks (Verified on RTX 5070 Ti, 4K 67 % / DLSS Quality, HW RT ON, No-FG, Fat-LTO `dist`, Warm Cache)
| Profile | Avg FPS | 1%-Low FPS | p99 Frametime | >50 ms Stutters | Process VRAM | Process RAM |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Profil A — 30-Cap (`orbit`, 2 min)** | **29.9 FPS** | **28.4 FPS** (+17.1 % vs `alpha.1`) | **35.20 ms** (-14.7 %) | **2** (-78.9 %) | **10.94 GB** (-1.72 GB) | 11.71 GB |
| **Profil B — Uncapped (`orbit`, 2 min)** | **36.2 FPS** *(40.0 peak `release`)* | **28.5 FPS** (+14.7 % vs `alpha.2`) | **35.08 ms** (-13.0 %) | **4** (-61.9 %) | **10.96 GB** (-1.74 GB) | **10.67 GB** |
| **5-Min Sustained Soak (`walk`, Uncapped)** | **42.0 FPS** *(19.95 ms median)* | **29.2 FPS** | **34.19 ms** | 0 crashes / 0 OOM | **11.02 GB** | **9.68 GB** |

## [2.0.0-alpha.2] - 2026-12-06

### Added
- **Phase 2.5 — GPU/CPU Frame-Prep, Display & Opt-in Concurrency Primitives:**
  - Cached stencil-twin copyable footprints in `Twin` (`gamingwithhomie/larp@77e481062`), eliminating redundant per-frame D3D12 footprint queries.
  - Compared swapchain dimensions against monitors in physical pixels (`gamingwithhomie/larp@c33539a5c`), fixing DPI/VRR borderless checks; trimmed perf kill-switches (`5e788217e`) and validated CLI memory budget args (`02fa2b5d0`).
  - Batched `list::fillclose` and cached `HostTexture::format` / lock-free resource lookups (`Androtim/MiniVI@cb935e10c`).
  - Added clean-room opt-in hot concurrency primitives (`LARP_RECOMP_SYNC=1`, off by default after A/B benchmarks; adapted from `ReTerryDavis/ReVIctory@22c60db0c`) with full prologue verification and unit tests.

### Performance (A/B Verified on RTX 5070 Ti, Uncapped + `orbit` Route)
- **0.1%-Low FPS:** `9.75 → 11.65 FPS` (**+19.5 %**)
- **1%-Low FPS:** `24.45 → 24.85 FPS` *(peak `26.1 FPS`)*
- **p99 Frametime:** `40.85 → 40.30 ms` · **Stutters >50 ms:** `11.5 → 10.5` (**-8.7 %**)
- **Process RAM:** `10.61 → 10.27 GB` (**-340 MB**)

## [2.0.0-alpha.1] - 2026-12-06

### Changed
- **v2 Foundation (GPL-3.0-or-later):** Rebased the compatibility layer onto the upstream `gamingwithhomie/larp` (`19aaf0c2c`) architecture (D3D12 Memory Allocator, lock-free `RangeSet`, AVX2 shadow diffing, staged-view reaper, DirectStorage scratch reuse, DRED diagnostics, `larp-tracy` profiling, HLSL replacement pipeline) while preserving full `v1-foxhound-archive` (`867e9516e`) history.
- **External BCPack table loading:** Removed the committed binary `bcpack-tables.bin`; `larp-formats` and `dstorage` now load external tables via `LARP_BCPACK_TABLES`, `VICTORY_BCPACK_TABLES`, beside the executable, or `%LOCALAPPDATA%\dingus\bcpack-tables.bin`.

### Added
- **Zero-binary Clean-Room enforcement:** Added `xtask` (`cargo xtask policy`, `cargo xtask install-hooks`, `.githooks/pre-commit`) with `EXCEPTIONS = []` and `docs/asset-policy.md`.
- **2-Stage Unattended Benchmark & Telemetry (`larp-core/src/bench.rs`, `larp-gpu/src/bench.rs`, `gameinput.rs`):**
  - Clean separation between startup menu Enter pulses (`5..55 s`) and measurement skip window (`65 s`, `LARP_BENCH_SKIP_SEC`).
  - Deterministic clean-room input routes (`LARP_BENCH_ROUTE=idle|orbit|walk`).
  - Uncapped/custom frame clock override (`LARP_FRAME_INTERVAL_MS=0` in `larp-gpu/src/frame.rs`).
  - Rich frame-time metrics (`p95`, `p99`, `p99.9`, `0.1% low`, worst frame, `>50 ms` / `>100 ms` stutter counts) in `bench_stats.txt` plus per-frame `frametimes.csv` export.
- **`[profile.dist]`** (`lto = "fat"`, `codegen-units = 1`) for published builds.
- **Phase 2 Wave 1 — Stability, VRAM & RAM Footprint:**
  - Bypassed in-game TAA when an external upscaler (DLSS/FSR) is active (`gamingwithhomie/larp@b76c36ced`) and enabled previously-drawn graphics PSO residency with a 4 GiB Windows commit guard (`0ef11a7f9`).
  - Nullified element-based buffer views ending past 4 GiB on devices without `ID3D12Device15` (`iceboerg00/larp-amd@05e41403b`), preventing D3D12 Device Removal crashes on Windows.
  - Added D3D12MA dynamic spare-block shedding with 256 MiB hysteresis and 12 GB alias-pool sharing (`Androtim/MiniVI@d7114b987`).
  - Added bounded host RAM reclamation across command allocators (`MAX_FREE_ALLOCATORS = 32`), idle staging arenas, shadow snapshot pools, `CARDED` weak-ref pruning, aux lists, `poolheap::reclaim_stale`, `rt::prune_live`, and `watch::trim_found` (`Androtim/MiniVI@0e87696b9`, `59d598bde`, `8e223f790`).
  - Added HW RT scratch UAV barriers and immutable BLAS sharing (`Androtim/MiniVI@59d598bde`).
- **Phase 2 Wave 2 — CPU Offload & 1%-Low Stutter Reduction:**
  - Offloaded APU Opus decoding and DSP reverb/convolution to dedicated worker threads with DSP gain fix (`Androtim/MiniVI@311246387`).
  - Added duplicate/subsumed global barrier pruning (`barriers::dedup_kept`, `Androtim/MiniVI@cb935e10c`), unstamped `slotfree` queue cursor, and `xasync::PoolState` + shared `Timer` (`Androtim/MiniVI@8e223f790`).
  - Upgraded lazy benchmark mode to pre-queue compute pipelines and previously-drawn graphics PSOs in parallel during load screens without blocking menu input.
- **CI & Mirror workflows:** Added `cargo xtask policy` and `cargo clippy -- -D warnings` gates to CI and configured opt-in Codeberg mirroring for `recon-zhd0-gh/dingus-schmingus`.

## [0.8.3] - 2026-12-05 (`v1-foxhound-archive`)
- Archived v1 line (`v1-foxhound-archive` / `v1-legacy`) with 23 merged PRs from `MiniVI`, `ReVIctory`, `VIctory-xmem`, `VIctory-Hydra`, and original GPU/VRAM fixes (#5, #8).

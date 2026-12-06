# Changelog

All notable changes to `dingus-schmingus` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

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

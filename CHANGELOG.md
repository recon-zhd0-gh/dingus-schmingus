# Changelog

All notable changes to `dingus-schmingus` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [2.0.0-alpha.1] - Unreleased (`v2-foundation`)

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
- **CI & Mirror workflows:** Added `cargo xtask policy` and `cargo clippy -- -D warnings` gates to CI and configured opt-in Codeberg mirroring for `recon-zhd0-gh/dingus-schmingus`.

## [0.8.3] - 2026-12-05 (`v1-foxhound-archive`)
- Archived v1 line (`v1-foxhound-archive` / `v1-legacy`) with 23 merged PRs from `MiniVI`, `ReVIctory`, `VIctory-xmem`, `VIctory-Hydra`, and original GPU/VRAM fixes (#5, #8).

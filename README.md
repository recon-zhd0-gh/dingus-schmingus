![dingus-schmingus logo](docs/logo.svg)

# dingus-schmingus (v2)

[![CI](https://github.com/recon-zhd0-gh/dingus-schmingus/actions/workflows/ci.yml/badge.svg)](https://github.com/recon-zhd0-gh/dingus-schmingus/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/recon-zhd0-gh/dingus-schmingus?include_prereleases&label=release)](https://github.com/recon-zhd0-gh/dingus-schmingus/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Clean-Room Policy](https://img.shields.io/badge/clean--room-enforced%20via%20xtask-brightgreen.svg)](docs/asset-policy.md)

**A strictly clean-room Xbox Series (GDK / Scarlett) to Windows 11 Direct3D 12 compatibility layer in Rust — focused on NVIDIA RTX (Warp32), low-stutter 1% lows, reproducible benchmarking, and zero-binary repository hygiene.**

`dingus-schmingus` runs the console x64 executable natively on your PC CPU and provides clean-room host implementations of the console platform around it:

- **PE32+ Loader & System HLE (`larp-pe`, `larp-loader`, `larp-hle`)** — maps the executable, resolves `kernelx`, `xgameruntime`, `xmem`, `dstorage` (DirectStorage), audio (`XMA`/`Opus`), and `gameinput` (XInput, DualSense/DS4 HID, keyboard & mouse).
- **Direct3D 12 Backend (`larp-gpu`)** — implements `d3d12_xs` on host Direct3D 12 with D3D12 Memory Allocator (D3D12MA), lock-free `RangeSet` heap tracking, AVX2 shadow diffing, staged-view reaping, DRED crash diagnostics, and optional runtime-loaded NVIDIA DLSS / Reflex (Streamline) and AMD FSR (FidelityFX).
- **RDNA 2 → DXIL Shader Translation (`larp-shader`)** — translates console Wave64 RDNA 2 shaders to DXIL (SM 6.6) with Warp32 lowering and DXC-compiled HLSL replacements.
- **2-Stage Unattended Benchmark & Telemetry (`larp-core::bench`, `larp-gpu::bench`)** — built-in deterministic movement/camera routes (`idle`, `orbit`, `walk`), uncapped frame-pacing (`LARP_FRAME_INTERVAL_MS=0`), full percentile/stutter statistics (`p95`, `p99`, `p99.9`, `1% low`, `0.1% low`, `>50 ms` / `>100 ms`), and per-frame `frametimes.csv` export.

> [!IMPORTANT]
> **Strictly Clean-Room / Zero Committed Binaries:** This repository holds **no game files, no keys, no `bcpack-tables.bin`, no executables, and no binary artifacts**. Automated `cargo xtask policy` checks enforce this on every commit and CI run ([docs/asset-policy.md](docs/asset-policy.md)). You must supply your own lawfully obtained files and external BCPack table file.

---

## Documentation Hub

| Document | Contents |
| :--- | :--- |
| **[docs/asset-policy.md](docs/asset-policy.md)** | Zero-binary Clean-Room rules enforced by `cargo xtask policy` |
| **[CHANGELOG.md](CHANGELOG.md)** | v2 foundation changes and archived v1 history |
| **[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)** | Full GPL-3.0 / MIT upstream credits & attribution |
| **[CONTRIBUTING.md](CONTRIBUTING.md)** | Development workflow, coding standards, and PR checklist |
| **[SECURITY.md](SECURITY.md)** | Security reporting and supply-chain verification |

---

## Status

| Subsystem | Status | Notes |
| :--- | :---: | :--- |
| **PE32+ Loader & `kernelx` / `xgameruntime` / `xmem`** | ✅ | Native x64 execution, TLS, console instruction emulation |
| **`d3d12_xs` Backend & D3D12MA Residency** | ✅ | Lock-free `RangeSet`, AVX2 shadow diffing, staged-view reaper, DRED |
| **RDNA 2 → DXIL Translator & Replacement Pipeline** | ✅ | SM 6.6 DXIL lowering + DXC-compiled HLSL replacements |
| **DirectStorage (`dstorage`) & BCPack Decoder** | ✅ | External table loading via `LARP_BCPACK_TABLES` (zero binary in repo) |
| **2-Stage Unattended Benchmark & `frametimes.csv`** | ✅ | `LARP_BENCH=nort\|rt`, `LARP_BENCH_ROUTE=orbit\|walk`, `LARP_FRAME_INTERVAL_MS=0` |
| **Automated Clean-Room & Unit Tests (`cargo test`)** | ✅ | 400+ unit tests, zero game files required; enforced in Windows CI |
| **Stability, RAM/VRAM Budget & Async Audio Offload** | ✅ | 4 GiB byteviews guard, D3D12MA dynamic spare shedding, 12 GB alias budget, bounded host RAM, async APU/DSP workers |
| **Render Fidelity & 1%-Low Stutter Reduction** | ✅ | Title TAA honored under external upscalers (no automatic bypass), drawn-PSO residency with commit guard, `barriers::dedup_kept`, HW RT immutable BLAS sharing |
| **Tagged Release Packages (Fat-LTO + SHA-256)** | ✅ | Automated `[profile.dist]` (`lto = "fat"`, `codegen-units = 1`) releases with `SHA256SUMS.txt` |

---

## Verified 2-Stage Benchmarks (`v2.0.0-alpha.2`, `dist` Fat-LTO)

Measured on Windows 11 x64 with **NVIDIA GeForce RTX 5070 Ti (16 GB)**, 4K output (`1440p → 4K` 67 % DLSS Quality, Hardware Ray Tracing enabled, Frame Generation **OFF**), deterministic `orbit` camera/movement route (`LARP_BENCH_ROUTE=orbit`), warm pipeline cache, 0 contaminated runs:

| Profile | Avg FPS (Spread) | 1%-Low | 0.1%-Low | Median ms | p99 ms | Stutters >50 ms | Proc RAM |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Reference 30-Cap (`portwatch`)** | **29.45** (±1.70 %) | **24.25** | **6.40** | 33.33 ms | 41.27 ms | 9.5 | **11.07 GB** |
| **Uncapped (`LARP_FRAME_INTERVAL_MS=0`)** | **39.20–39.80** (±1.53 %) *(peak 40.3)* | **24.85** *(peak 26.1)* | **11.65** | **24.08–24.84 ms** | **40.30 ms** | **10.5** | **10.27 GB** |

> Compared to the unoptimized v2 foundation baseline (`822c0617a`): **+51.1 % 1%-low FPS**, **-51.3 % >50 ms stutters**, **-33.8 % p99 frametime** in the reference profile, and **+77.9 % 0.1%-low FPS** (`6.55 → 11.65`) with **10.27 GB process RAM** uncapped. On 12 GB GPUs, the 12 GB alias-pool budget (`SHARE_UNDER = 12 GiB`) and dynamic D3D12MA spare shedding (`SPARES_TIGHT = 2`) automatically reclaim ~600–1,170 MiB of duplicate VRAM.

---

## Building from Source

### Prerequisites (Windows 11 x64)
- Rust toolchain (`rust-toolchain.toml`, Edition 2024)
- Visual Studio 2022/2026 C++ Build Tools (for `d3d12ma`)
- Windows 10/11 SDK with `dxc.exe` (for compiling `shaders/replace/*.hlsl`)

### Build & Verify

```powershell
git clone https://github.com/recon-zhd0-gh/dingus-schmingus
cd dingus-schmingus

# Enforce clean-room policy & run full unit test suite (no game files required)
cargo xtask policy
cargo test --workspace --locked
cargo clippy -p xtask -p larp-core -p larp-formats --all-targets --locked -- -D warnings

# Build release, diagnostics, or published fat-LTO dist binary
cargo build --release --locked -p larp
cargo build --profile diag --locked -p larp --features diagnostics
cargo build --profile dist --locked -p larp
```

### External Runtime Requirements (Outside Repository)
- **BCPack tables:** Place your `bcpack-tables.bin` outside the repo and point `LARP_BCPACK_TABLES` (or `VICTORY_BCPACK_TABLES`) to it, or store it at `%LOCALAPPDATA%\dingus\bcpack-tables.bin`.
- **Optional Upscalers:** Supply NVIDIA Streamline (`LARP_STREAMLINE_DIR`) or AMD FidelityFX (`LARP_FIDELITYFX_DIR`) from their official upstream releases.

---

## Unattended 2-Stage Benchmarking

```powershell
# Example: 2-minute uncapped benchmark with deterministic camera/strafe route + CSV export
$env:LARP_BENCH = "nort"
$env:LARP_BENCH_MINUTES = "2"
$env:LARP_BENCH_ROUTE = "orbit"          # idle | orbit | walk
$env:LARP_FRAME_INTERVAL_MS = "0"        # 0 = uncapped, omit for title default (30 FPS)
$env:LARP_BENCH_DIR = "$env:TEMP\dingus-bench"
target\release\larp.exe run <path-to-title-exe> --execute
```

Outputs written outside the repository into `LARP_BENCH_DIR`:
- `bench_stats.txt` — `average`, `median_ms`, `p95_ms`, `p99_ms`, `p999_ms`, `worst_ms`, `low_1pct`, `low_01pct`, `stutters_50ms`, `stutters_100ms`, `vram_gb`, `ram_gb`, `route`, `frame_interval_ms`
- `frametimes.csv` — per-frame intervals (`frame,frametime_ms`) over the post-warmup measured window
- `screenshot.png` — final backbuffer readback for visual regression inspection

---

## License & Credits

Licensed under **GPL-3.0-or-later** ([LICENSE](LICENSE)). Built on the shoulders of `gamingwithhomie/larp`, `VIctory`, `MiniVI`, `ReVIctory`, `VIctory-xmem`, `larp-amd`, and their contributors — see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for full attribution. Not affiliated with or endorsed by Microsoft/Xbox, NVIDIA, AMD, or any game publisher.

# Asset & Clean-Room Policy

**Rule #1: This repository contains only text source files written for this project — zero binary artifacts, zero game files, zero keys, and zero extracted data.**

## Static Enforcement (`cargo xtask policy`)

Every pull request, CI run, and local commit (via `cargo xtask install-hooks`) runs `cargo xtask policy` (`xtask/src/policy.rs`), which enforces an allowlist over all tracked and non-ignored files:

- **Zero binary exceptions (`EXCEPTIONS = []`):** Any file containing NUL bytes or binary magic signatures (`MZ`, `DXBC`, `DDS `, `RIFF`, `PK`, `7z`, `PDB`, etc.) is refused.
- **BCPack tables are strictly external (`bcpack-tables*` refused by name):** The BCPack rANS/dictionary table file is never committed. Provide it externally via `LARP_BCPACK_TABLES`, `VICTORY_BCPACK_TABLES`, beside the executable, or in `%LOCALAPPDATA%\dingus\bcpack-tables.bin`.
- **Size and anti-smuggling limits:** Regular source files are capped at 768 KiB; open-source GPL-3.0 HLSL replacement shaders under `shaders/replace/` are capped at 4 MiB and checked for binary content and encoded-blob smuggling.
- **Runtime enforcement (`larp_core::ensure_outside_repo`):** Caches, logs, captures, and benchmark outputs (`bench_stats.txt`, `frametimes.csv`, `screenshot.png`) refuse any destination inside a workspace containing `.larp-root` or `.victory-root`.

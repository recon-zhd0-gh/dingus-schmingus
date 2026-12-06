# Third-Party Notices & Attribution

`dingus-schmingus` is licensed under the **GNU General Public License v3.0 or later (GPL-3.0-or-later)**.
It builds upon the open-source Xbox Series (GDK) → Windows Direct3D 12 compatibility ecosystem and credits its upstream foundations:

- **[gamingwithhomie/larp](https://github.com/gamingwithhomie/larp)** (GPL-3.0-or-later): primary v2 codebase (`19aaf0c2c`), plus ported fixes `b76c36ced` (bypass title TAA when external upscaler is active), `0ef11a7f9` (previously-drawn graphics PSO residency with commit guard), `77e481062` (cached stencil-twin copyable footprints), `c33539a5c` (physical-pixel swapchain comparison), `5e788217e`, `a0ea5f09c`, `02fa2b5d0`, `fbd0f96b0`, `0549c1b5c`, `655fba0ff`, `b274006b5`, and `f41cf4514`.
- **[iceboerg00/larp-amd](https://github.com/iceboerg00/larp-amd)** (GPL-3.0-or-later): ported `05e41403b` (null element-based buffer views ending past 4 GiB when `ID3D12Device15` is unavailable) and AMD/RDNA rendering/memory reference work.
- **[Androtim/MiniVI](https://github.com/Androtim/MiniVI)** (GPL-3.0-or-later): ported `d7114b987` (D3D12MA dynamic spare-block shedding & 12 GB alias-pool budget), `0e87696b9` (bounded host RAM reclamation for command allocators, staging arenas, shadow snapshots, and aux lists), `311246387` (async APU Opus decode & DSP convolution worker offload), `59d598bde` (HW RT scratch UAV barriers, immutable BLAS sharing, `rt::prune_live`, `poolheap::reclaim_stale`), `8e223f790` (`slotfree` unstamped cursor, `xasync::PoolState` + shared `Timer`, `watch::trim_found`), and `cb935e10c` (`barriers::dedup_kept`, batched `list::fillclose`, cached `HostTexture::format`).
- **[ReTerryDavis/ReVIctory](https://github.com/ReTerryDavis/ReVIctory)** (GPL-3.0-or-later): clean-room adaptation of hot concurrency primitives (`22c60db0c` — TTAS `CriticalSectionLock`/`Unlock`, Vyukov MPMC priority queue push/pop, read-before-`LOCK OR` `MarkStreamingBit`/`Raw`).
- **[VIctory](https://github.com/Marvisak/VIctory)** and its contributors (GPL-3.0-or-later): original loader, HLE services, D3D12 backend, and RDNA 2 → DXIL shader translator.
- **[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem)**, **[VGLALALA/ReVictory-RDNA3](https://github.com/VGLALALA/ReVictory-RDNA3)**, and **[ToLIManl/VIctory-Hydra](https://github.com/ToLIManl/VIctory-Hydra)** (GPL-3.0-or-later): ported fixes, shader/memory improvements, and architectural references.
- **D3D12 Memory Allocator (AMD)** (`crates/larp-gpu/d3d12ma/`, MIT License).
- **Microsoft silicon-rans** (MIT License): rANS probability model format used by the BCPack decoder (table binary is never committed and must be supplied externally).
- **Tracy** (`crates/larp-tracy`, BSD-3-Clause): optional profiling integration.
- **iced-x86** (MIT), **zlib-rs** (Zlib), **opus-pure** (BSD-3-Clause), and Rust crates listed in `Cargo.lock`.
- **NVIDIA Streamline / DLSS / Reflex** and **AMD FidelityFX / FSR**: proprietary SDKs not distributed here; optionally loaded at run time from user-supplied folders.

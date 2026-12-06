# Third-Party Notices & Attribution

`dingus-schmingus` is licensed under the **GNU General Public License v3.0 or later (GPL-3.0-or-later)**.
It builds upon the open-source Xbox Series (GDK) → Windows Direct3D 12 compatibility ecosystem and credits its upstream foundations:

- **[gamingwithhomie/larp](https://github.com/gamingwithhomie/larp)** (GPL-3.0-or-later): primary v2 codebase, D3D12MA texture heap integration, lock-free `RangeSet`, AVX2 shadow diffing, HLSL replacement pipeline, and core runtime improvements.
- **[iceboerg00/larp-amd](https://github.com/iceboerg00/larp-amd)** (GPL-3.0-or-later): AMD/RDNA and rendering/memory reference work.
- **[VIctory](https://github.com/Marvisak/VIctory)** and its contributors (GPL-3.0-or-later): original loader, HLE services, D3D12 backend, and RDNA 2 → DXIL shader translator.
- **[Androtim/MiniVI](https://github.com/Androtim/MiniVI)**, **[ReTerryDavis/ReVIctory](https://github.com/ReTerryDavis/ReVIctory)**, **[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem)**, **[VGLALALA/ReVictory-RDNA3](https://github.com/VGLALALA/ReVictory-RDNA3)**, and **[ToLIManl/VIctory-Hydra](https://github.com/ToLIManl/VIctory-Hydra)** (GPL-3.0-or-later): ported fixes, shader/memory improvements, and architectural references.
- **D3D12 Memory Allocator (AMD)** (`crates/larp-gpu/d3d12ma/`, MIT License).
- **Microsoft silicon-rans** (MIT License): rANS probability model format used by the BCPack decoder (table binary is never committed and must be supplied externally).
- **Tracy** (`crates/larp-tracy`, BSD-3-Clause): optional profiling integration.
- **iced-x86** (MIT), **zlib-rs** (Zlib), **opus-pure** (BSD-3-Clause), and Rust crates listed in `Cargo.lock`.
- **NVIDIA Streamline / DLSS / Reflex** and **AMD FidelityFX / FSR**: proprietary SDKs not distributed here; optionally loaded at run time from user-supplied folders.

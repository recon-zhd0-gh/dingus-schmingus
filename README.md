![Project logo](docs/logo.svg)

# dingus-schmingus

**A clean-room compatibility layer that runs Xbox Series (GDK) games on Windows 11 through Direct3D 12.**

dingus-schmingus does not emulate the console's processor. The game's x64 code runs on your PC's processor, and the
layer stands in for the console platform around it:

- **Loader** — maps the executable and its DLLs, binds their imports to the layer's own implementations, and runs
  the few instructions of the console's processor (Zen 2) that a PC's processor may lack.
- **Graphics** — implements the console's Direct3D 12 variant on the PC's Direct3D 12, and translates the console
  GPU's native shader code (RDNA 2 instructions) into DXIL. Console memory the GPU reads is mirrored into host
  resources. Optional: NVIDIA DLSS and frame generation through Streamline, AMD FSR through FidelityFX — loaded
  from SDK folders you supply.
- **Memory and system** — the console's memory APIs (physical pages, mappings, placeholders), files and storage
  (including DirectStorage requests), threads and timing, users, saves, packages.
- **Audio and input** — the console's audio decoding and output, and its gamepad API on XInput, HID pads or
  keyboard and mouse.

It is developed for NVIDIA RTX cards first — their 32-lane waves ("Warp32") are the hardest fit for the console's
64-lane waves, and the path everything is tuned on. AMD Radeon runs; the defaults are chosen for NVIDIA. Intel Arc
is untested.

## What is different here

- **Clean-room, and enforced.** This repository holds only small text files written for this project. No game
  files, code, shaders, textures, audio, screenshots or footage — and no title-specific data. An automated policy
  check (`cargo xtask policy`, run by the pre-commit hook and in CI) refuses binaries, game-data signatures and
  smuggled data inside text files. What the layer needs to know about one program lives in a **title profile**
  kept outside the repository ([docs/asset-policy.md](docs/asset-policy.md)).
- **Measured, not promised.** Every performance number in the documentation is a measurement with hardware, date
  and commit behind it (see *Measured performance*). The layer carries its own unattended in-game benchmark.
- **Tested automatically.** `cargo test --workspace` needs no game file — tests that would need one skip
  themselves. CI builds, lints and tests every push and pull request on Windows.

## What it is not

- Not an emulator. Not affiliated with or endorsed by Microsoft/Xbox, NVIDIA, AMD or any game's developer or
  publisher; names and trademarks belong to their owners.
- It contains no game files, keys or decryption, and no tools or instructions to obtain, decrypt or extract a
  copy. It is meant only for software you own and may run. Requests for game files, or posts that link to them,
  are deleted.
- Provided as is, without warranty of any kind (see [LICENSE](LICENSE)). Nothing here is legal advice.

## Status

Developed and tested against one program so far, on NVIDIA RTX cards first. Much of the platform is implemented
only as far as that program uses it; other programs are not expected to run without further work. Known faults
and the current measurement state: [docs/status.md](docs/status.md).

There are no prebuilt binaries yet — build from source (below). When releases start, they will be tagged versions
with a changelog entry and SHA-256 checksums for every file; nothing distributed elsewhere is an official
download.

## Measured performance

Unattended in-game runs of the tested program with the layer's own benchmark mode (`VICTORY_BENCH=nort`: the
program's scene sequence driven without input, ray tracing off, caches warm):

| Date | Commit | Run | Avg FPS | 1% low | Process VRAM | GPU memory peak |
|---|---|---|---|---|---|---|
| 2026-12-03 | `4d427e13e` | 3 min | 25.6 | 15.6 | 12.70 GB | 14,123 MiB |
| 2026-12-04 | `9aeb22f8c` | 2 min | 23.4 | 9.4 | 12.73 GB | 15,296 MiB |

Method: NVIDIA GeForce RTX 5070 Ti (16 GB, driver 621.40), AMD Ryzen 7 9800X3D, 96 GB RAM, Windows 11 Pro
(build 26300), 3840x2160 output, the program's files on an SSD. Frame statistics are the layer's own per-frame
timing written to `bench_stats.txt`; GPU memory was sampled every 2 s during the run.

**Run-to-run variance is large.** The same commit measured 25.6 and 26.6 avg FPS on 2026-12-03, with 1% lows of
15.6 and 7.3; the 2026-12-04 run of a newer commit is below both. Every baseline run we keep is recorded, and we
publish them all, not only the best. On a 16 GB card these scenes run close to the memory limit (peak 15.3 of
16.3 GiB); memory behaviour is open work (see the issue tracker).

## What you need

| | |
|---|---|
| Windows | **Windows 11**, or **Windows 10** 22H2 with Microsoft's newer Direct3D 12 runtime (the launcher offers to fetch it: see *Troubleshooting*). Linux with Proton or Wine: untested by us; testers run it through vkd3d-proton |
| Graphics card | Direct3D 12 with Shader Model 6.6 and mesh shaders. **NVIDIA GeForce RTX**: developed and tested on; DLSS needs an RTX card, DLSS frame generation RTX 40 or later. **AMD Radeon**: runs; expect more faults; FSR takes DLSS's place. **Intel Arc**: untested |
| Driver | a current one. For DLSS, Streamline checks the driver and the log says what it needs (hardware-accelerated GPU scheduling on for frame generation) |
| RAM | **32 GB recommended, 16 GB minimum** (the launcher then picks the lighter Series S profile). RAM and page file together at least **52 GB**, or a page file Windows manages: a run commits about 48 GB |
| CPU | x64 with AVX2. Both the processor and the card set the frame rate |
| Disk | an SSD and about **10 GB free** for the caches (translated shaders and compiled pipelines) |

Our measurements above are on a 16 GB card at 4K using about 12.7 GB of process video memory — smaller cards need
the Series S profile and an upscaler (see *Expected performance by hardware*).

## Expected performance by hardware

The launcher's **Recommended settings** button picks a console profile and upscaler from your card memory and RAM.
Only one PC was measured for it: a 12 GB NVIDIA RTX card with 32 GB of RAM (Series X profile, 2560x1440, DLSS
Balanced: about 25 fps median, slowest tenth of seconds about 19; indoors about 31). Rules of thumb until more
hardware is measured:

- **6-8 GB cards**: under 30 fps at any upscaler mode; a page file of at least 40 GB on an SSD.
- **12 GB + 16 GB RAM**: Series S profile; paging and stutter likely (the program holds 22-25 GB even as Series S).
- **16 GB cards**: at least the 12 GB figures; 4K is untested on them — the 4K numbers above are the only 4K
  measurements we have.
- **PCs with 16 GB of RAM**: the launcher picks Series S and shrinks the layer's copies; a page file of at least
  40 GB on an SSD cured out-of-memory crashes for a tester. Close other programs while playing.

Reports from testers for other hardware are welcome (see *Reporting a problem*).

## Building from source

You need about 30 minutes and 10 GB of free disk space.

1. **Install the tools** (once), in PowerShell:

   ```powershell
   winget install Git.Git
   winget install Rustlang.Rustup
   winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"
   ```

   Close the window and open a new one, so that `git` and `cargo` are found. The Rust toolchain is pinned in
   `rust-toolchain.toml`; rustup fetches it.

2. **Build**:

   ```powershell
   git clone https://github.com/recon-zhd0-gh/dingus-schmingus
   cd dingus-schmingus
   cargo build --release --locked -p victory
   ```

   or, for the full package (launcher plus the layer, the folder a release zip would hold):

   ```powershell
   .\scripts\build-launcher.ps1 -Package
   ```

   If PowerShell says running scripts is disabled, allow your own scripts once with
   `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned`.

3. **For development**: `cargo xtask install-hooks` installs the pre-commit asset-policy hook (`.githooks/`);
   `cargo xtask policy` checks the repository by hand; `cargo test --workspace --locked` runs the tests (no game
   file needed). The diagnostics build (frame timelines, captures, GPU timing):
   `cargo build --locked --profile diag -p victory --features diagnostics`. Check DLSS without a program:
   `target\release\victory.exe upscaler-check --device` (`--present` for frame generation).

The configuration file `victory.toml` (from `victory.example.toml`) names where the program's files and the caches
are; **every path must be outside the repository** — the tools refuse otherwise.

## Running it

- **The layer**: `target\release\victory.exe run <the program's folder or .exe> --execute`. The picture stands
  still for 1-2 s at the first 3D frame; the first frames can be too dark.
- **The launcher**: built by `.\scripts\build-launcher.ps1` (see `launcher/README.txt`). The first start asks
  once for the program's folder, offers **Recommended settings**, and has an F1 menu while playing (statistics on
  screen with F3).
- **Switches**: `.\scripts\play.ps1` starts the layer with the switch sets measured for speed; every
  `VICTORY_...` switch is described in a comment where the code reads it, and the full table of switches this
  project added or changed is in [docs/switches.md](docs/switches.md).
- **Title profiles**: what the layer needs to know about one program (patch locations, shader roles, texture
  tables) is a profile installed outside the repository — the launcher's **Load title profile…** button, or
  `VICTORY_TITLE_PROFILE_DIR`. Without one the layer runs with profile-dependent features off, and the log says
  so. Format: [docs/title-profile-format.md](docs/title-profile-format.md).
- **DLSS (NVIDIA RTX)**: NVIDIA's licence does not let us ship Streamline — download the SDK from
  <https://github.com/NVIDIA-RTX/Streamline/releases>, unpack it anywhere, and point the launcher's **Streamline
  folder** row at it (or `VICTORY_STREAMLINE_DIR`).
- **FSR (any card)**: AMD's [FidelityFX SDK](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases)
  (2.x), the same way (**FidelityFX folder** row, or `VICTORY_FIDELITYFX_DIR`).
- **The first run is slow, once**: each pipeline is compiled by the driver the first time it is drawn (about a
  minute per new scene, objects missing meanwhile). Everything is written down; later starts compile ahead in the
  "Getting ready" window. After an update of the layer or of the driver, it happens again.

## Upscaling and frame generation

- **Series X and Series S profiles**: the layer can present the program as either console. Series X renders more
  (measured at 2560x1440 output and at 4K, see above); Series S renders less and needs less video memory, but
  still holds 22-25 GB of RAM.
- **DLSS Super Resolution** (RTX, Streamline folder set): Quality (67%), Balanced (58%, default), Performance
  (50%), Ultra Performance (33%) render fewer pixels and upscale; DLAA renders at full size.
- **FSR upscaling** (any card, FidelityFX folder set): used only when DLSS is off. "FSR" takes FSR 4 where the
  driver offers it, else FSR 3.1.
- **Frame generation**: DLSS (RTX 40 or later, 3x-6x on RTX 50 cards) or FSR 2x (any card, but needs an upscaler
  of ours on). Turn it on only if the statistics panel shows a steady 30 *rendered* fps: generated frames over
  fewer than 30 feel worse than they look. About 0.5-1.4 GB more video memory.
- More in [docs/dlss.md](docs/dlss.md) and [docs/multi-frame-generation.md](docs/multi-frame-generation.md).

## Known issues

- **No ray tracing in the picture.** The program's own ray tracing run as translated shaders is experimental and
  off by default (`VICTORY_BVH_BUILDER=1`: about 3 fps and a broken picture today). An estimate stands in for
  indirect light and reflections; water shows the sky only.
- **First run compiles pipelines** per scene (see *Running it*).
- **Memory**: 8 GB cards run short; dense frames drop the rate; on a 16 GB card the peak approaches the limit
  (see *Measured performance*). Per-category residency accounting and a hard budget gate are open work.
- **Video textures** in bright surroundings are far too dark; the cause is not found.
- **Reported, not reproduced here**: all-white frames with only the HUD, objects that show or vanish for an
  instant, blocky faces, dark patches on water, soft surface textures, flicker at the draw distance.
- The full list with measurements: [docs/status.md](docs/status.md). Open work is in the issue tracker.

## Roadmap

In the order the issue tracker says they matter:

- **Memory**: per-category residency accounting and a hard VRAM budget gate; transient spike capping with
  hysteresis eviction.
- **Stability**: command-list and mapped-view lifetime fixes; a deterministic PSO/descriptor churn soak with the
  D3D12 debug layer in the test suite.
- **Shaders**: lower the remaining 32-lane (Warp32) refusals; opt-in native FP16 lowering.
- **Telemetry**: per-frame GPU timing (median / 1% low), longest-fence duration and pipeline-build counters in the
  benchmark output.
- **Releases**: the first tagged release, with changelog and SHA-256 checksums.
- **Hardware**: measured recommended settings for more cards (AMD, Intel) and RAM sizes.

## Reference

- [docs/status.md](docs/status.md) — measurements, known faults, recent changes.
- [docs/architecture.md](docs/architecture.md) — the layer's parts.
- [docs/switches.md](docs/switches.md) — every switch this project added or changed.
- [docs/findings.md](docs/findings.md) — measurements behind the choices.
- [docs/dlss.md](docs/dlss.md), [docs/multi-frame-generation.md](docs/multi-frame-generation.md) — upscaling and frame generation.
- [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md) — ray tracing in compute shaders, and the light estimate.
- [docs/replay.md](docs/replay.md) — recording a frame and replaying it.
- [docs/saves.md](docs/saves.md) — where saves are and how to back them up.
- [docs/title-profile-format.md](docs/title-profile-format.md) — the title profile format.
- [docs/underwater-wave32.md](docs/underwater-wave32.md) — a wave32 shader fix, with its verification.
- [docs/asset-policy.md](docs/asset-policy.md) — what may and may not be in this repository.

## Troubleshooting

- **Logs**: the launcher's **Logs** button opens `%LOCALAPPDATA%\foxhound\logs`; the newest file is the last
  start (see *Reporting a problem*).
- **My antivirus flags the executables.** They are unsigned (a code-signing certificate costs money every year),
  and machine-learning engines flag such programs. Compare the files' SHA-256 with the release notes when
  releases exist, or build them yourself from this source. Neither program goes online, except that on Windows 10
  the launcher offers — and only after you say yes — to download Microsoft's Direct3D 12 runtime from nuget.org.
  They write only under `%LOCALAPPDATA%\victory` and `%LOCALAPPDATA%\foxhound`, plus one desktop shortcut.
- **Windows 10 asks to download Direct3D 12.** Windows 10's own Direct3D 12 lacks what every translated shader
  uses. The launcher fetches Microsoft's newer runtime (the D3D12 Agility SDK, about 20 MB, from nuget.org, kept
  only when Microsoft signed it). `scripts\get-d3d12.ps1 -Dir <folder>` does the same by hand.
- **Linux with Proton or Wine.** Untested by us; testers run it through vkd3d-proton. **A black screen under
  Proton**: the layer builds a few small shaders of its own at start with Windows' shader compiler, and Proton's
  built-in one refuses them (the log says "composer not made … 0x80004005"). Install the native compiler into the
  prefix (`protontricks <appid> d3dcompiler_47`, or winetricks), then start again.
- **I closed the "Getting ready" window.** Nothing is lost: what was done is kept and the rest is done at the
  next start. "Skip" starts at once and compiles pipelines while you play (slow at first in new scenes).
- **Slow first start, stutter in every new scene.** Shader translation and pipeline compiling, once per version
  of the layer, graphics driver and folder. The second start is the one to judge.
- **Out of video memory, or DLSS stops with "out of VRAM".** The layer lowers its budget by itself when DLSS
  reports it and keeps room for frame generation. If it goes on: a lower "VRAM limit", DLSS Performance, frame
  generation off, or the Series S profile.
- **Crashes after a long session.** Look in the newest log for `host GPU device removed`, `a present failed
  hresult=0x887a0005` (device removed), `Failed to allocate upload buffer` (Windows ran out of commit: let
  Windows manage the page file, or make it larger) or `DLSS is out of the card's memory`. Close other programs;
  with under 3 GB of RAM free the layer slows its texture loading.
- **Frame-generation unlockers and other mods.** Proxy DLLs placed beside the program's `.exe` load before the
  layer and can break it. Put mods in `%LOCALAPPDATA%\victory\mods` instead. A mod runs with full access: only
  use ones you trust, and remove them before reporting a problem.
- **Very wide monitors.** In fullscreen the picture keeps its shape with black bars when the monitor's shape
  differs; `VICTORY_FIT_BARS=0` removes them.
- **Everything runs in slow motion.** A program that advances its world by a fixed step per frame runs slower
  than real time below its frame rate.

## Reporting a problem

1. Press **Logs** in the launcher and attach the **newest** log file (the game folder replaced with `<game>`).
   For a crash, also attach `crashes.log` from `%LOCALAPPDATA%\victory\data\<id>\` if there is one.
2. Say what you have: the commit you built (`git rev-parse --short HEAD`), graphics card and its memory, driver
   version, CPU, RAM and page file, Windows version, and the launcher's settings.
3. Say what happened, after how long, and whether it happens again on the next start. Remove mods and unlockers
   first, and say whether it also happens without them.
4. Open an [issue](https://github.com/recon-zhd0-gh/dingus-schmingus/issues). **Never attach game files, shader
   dumps or data extracted from a game** — describe faults technically (the issue template says the same).

## Credits

A tree of other people's work with more on top. This repository starts from one commit; the history of the work
before it is in the projects named here, whose authors wrote most of this code.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its contributors: the loader, the runtime
  services, the Direct3D 12 back end and the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** and the people whose pull requests it carries.
- **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)**: the submission line, write
  guards, relay and much of the speed work this project starts from.
- **[codec-d/cool_fox](https://github.com/codec-d/cool_fox)**: the base this project's line was taken from.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**: native 1440p output, the FidelityFX path on Series X,
  ray tracing fixes.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**: the light estimate, renderer
  ports (constants heap in place, heap records), texture upload order, the frame rate switch; ported commits name
  their source.
- Fixes taken as source patches, each read line by line: the BC7 rotation fix (fxceless), violet probe leftovers
  dropped from the light estimate (Ahyildiz, after Belobug), raw buffer views kept inside their buffer
  (lichenlang89, by way of CuteBooty/victory-8gb), dynamic descriptor slots given back only to their own heap
  (fxceless/victory-fork#1324), statistics kept out of release builds (LucaruluDev).
- **[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** and the authors of the
  commits ported from it in v0.8, named in each commit: Yve (audio DSP convolution), qlfu, Ethan Anderson,
  Wiktorxd-1, 0xkn0wh3r3, harrisotiropoulos-jpg, mint17, BE29ZZ (with ToolxMaster, Miquella135, adrianmjim and
  Robotniq), Capt-Speed, henriazz10 and shawn.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**, **[myokex/victory-amd](https://github.com/myokex/victory-amd)**
  (with Spexivus, joroyt and tightfall), Joshua Odom, **Geckomacabre** and **cxy0072019-sketch**.
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read as a reference; its instruction decoder and
  console-instruction emulation were replaced on 2026-12-02 by code of our own.
- **[Microsoft silicon-rans](https://github.com/microsoft/silicon-rans)** (MIT): the rANS probability models the
  BCPack decoder reads from its table file, which is not part of this repository (see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)).
- NVIDIA Streamline, DLSS and Reflex are NVIDIA's; they are loaded at run time from a folder you supply.
- Much of this project's code was written with [Claude Code](https://claude.com/claude-code).

## What is and is not here

- **No part of any game is in this repository or its releases**: no files, code, shaders, textures, audio,
  screenshots or footage, and no links to any of them. The patches the layer can apply, and the roles of a
  program's shaders, are not in this repository: they come from a title profile you install (see *Running it*),
  and every patch is checked against the length and BLAKE3 hash of the bytes it replaces before it is applied.
  The code holds no identifiers of any program's shaders; they come from the title profile.
- dingus-schmingus is a compatibility layer: it reads the files you point it at, translates their graphics
  commands and shaders on your PC while they run, and keeps the translations in a cache folder on your PC.
  Nothing it makes from them is uploaded or shared; apart from that optional Windows 10 runtime download,
  neither program goes online.
- It is meant only for software that you own and may run. It contains no game files, keys or decryption, and no
  tools or instructions to obtain, decrypt or extract a copy.
- **There are no prebuilt binaries yet.** When releases start, they will be published from this repository as
  tagged versions with SHA-256 checksums for every file. Repacks or bundles distributed elsewhere, especially
  ones that include game files, are not made, checked or endorsed by this project.
- dingus-schmingus is not affiliated with or endorsed by Microsoft/Xbox, NVIDIA, AMD or any game's developer or
  publisher. Names and trademarks belong to their owners.
- It is provided as is, without warranty of any kind (see [LICENSE](LICENSE)). Nothing here is legal advice.

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE) and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The repository holds no file outside that licence
([docs/asset-policy.md](docs/asset-policy.md)).
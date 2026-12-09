//! In-game benchmark capture, summary writer, and per-frame CSV exporter ([`larp_core::bench`]).
//!
//! Records presented frame intervals from the first present; once
//! `LARP_BENCH_MINUTES` (or `VICTORY_BENCH_MINUTES`) has elapsed, reads back
//! the final backbuffer, writes `screenshot.png`, `bench_stats.txt`, and
//! `frametimes.csv` (PortWatch Lab compatible) into `LARP_BENCH_DIR` /
//! `VICTORY_BENCH_DIR` (refusing any path inside a source repository), and
//! exits cleanly.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_core::bench::{self, Recorder};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

#[derive(Default)]
struct Run {
    started: Option<Instant>,
    last: Option<Instant>,
    sampled: Option<Instant>,
    frames: Recorder,
    vram_peak: u64,
    /// The peak private working set — the resident host-RAM footprint —
    /// the figure the host RAM gate checks in [`finish`].
    ram_peak: u64,
    /// The peak, sum and sample count of the process's private commit
    /// (`PagefileUsage`), polled with the memory figures at 1 Hz; printed
    /// for the record, not gated — see [`finish`].
    ram_commit_peak: u64,
    ram_commit_sum: u64,
    ram_commit_samples: u64,
    /// The per-second GPU-busy figures (`crate::host`'s card line) for the
    /// summary's `gpu_util_avg`: their sum and their count.
    busy_sum: f64,
    busy_samples: u64,
    /// The per-frame CPU time from the phase clock (`crate::phaseclock`),
    /// for `cpu_frame_ms_p50`/`cpu_frame_ms_p99`.
    cpu: Recorder,
    /// The per-frame phase snapshots (`crate::phaseclock`) for
    /// `phase_histogram.csv`, next to `frametimes.csv`.
    hist: Vec<[u64; crate::phaseclock::PHASE_COUNT]>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Run) -> T) -> T {
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    f(run.get_or_insert_with(Run::default))
}

/// Whether the frame being presented is the benchmark's final frame.
pub(crate) fn due() -> bool {
    if !bench::running() {
        return false;
    }
    let time = Duration::from_secs(60 * bench::minutes());
    with(|r| r.started.is_some_and(|s| s.elapsed() >= time))
}

/// Samples of the per-second GPU-busy figure (`crate::host`'s card line,
/// per cent of the second the card had our work queued) for the summary's
/// `gpu_util_avg`; only a running benchmark collects them.
pub(crate) fn gpu_busy_sample(busy: f64) {
    if !bench::running() || !busy.is_finite() {
        return;
    }
    with(|r| {
        r.busy_sum += busy;
        r.busy_samples += 1;
    });
}

/// Called after each presented frame; `memory` returns `(vram_bytes, ram_bytes)`
/// and is polled at most once per second.
pub(crate) fn presented(memory: impl FnOnce() -> (u64, u64)) {
    if !bench::running() {
        return;
    }
    let snap = crate::phaseclock::frame_snapshot();
    let now = Instant::now();
    with(|r| {
        r.started.get_or_insert(now);
        if let Some(last) = r.last.replace(now) {
            r.frames.add(now.duration_since(last).as_secs_f64());
        }
        // The frame's CPU time by phase (`crate::phaseclock`): its total
        // feeds `cpu_frame_ms_p50/p99`, its row the phase histogram.
        let total: u64 = snap.iter().sum();
        if total > 0 {
            r.cpu.add(total as f64 / 1e9);
        }
        if r.hist.len() < 4_000_000 {
            r.hist.push(snap);
        }
        if r.sampled
            .is_none_or(|s| now.duration_since(s) >= Duration::from_secs(1))
        {
            r.sampled = Some(now);
            let (vram, ram) = memory();
            r.vram_peak = r.vram_peak.max(vram);
            r.ram_peak = r.ram_peak.max(ram);
            let commit = crate::host::private_bytes();
            r.ram_commit_peak = r.ram_commit_peak.max(commit);
            r.ram_commit_sum = r.ram_commit_sum.saturating_add(commit);
            r.ram_commit_samples += 1;
            crate::host_mem_budget::sample(commit);
        }
    });
}

pub(crate) type ReadBack = (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);

/// Records a copy of `texture` (currently in `COPY_SOURCE` state) into a
/// freshly allocated readback buffer.
pub(crate) fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<ReadBack> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: `texture` is a live D3D12 backbuffer; subresource 0 footprint output is valid.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total),
        );
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: valid device and open command list; `buffer` and `texture` stay alive across the copy.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

fn output_dir() -> PathBuf {
    let raw = bench::env_var("LARP_BENCH_DIR", "VICTORY_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("dingus-bench"));
    if larp_core::ensure_outside_repo(&raw).is_err() {
        tracing::warn!(
            "benchmark: refusing output directory inside repository; falling back to temp dir"
        );
        std::env::temp_dir().join("dingus-bench")
    } else {
        raw
    }
}

/// Writes `screenshot.png` (if read back), `bench_stats.txt`, and `frametimes.csv`, then exits cleanly.
pub(crate) fn finish(shot: Option<ReadBack>) -> ! {
    let folder = output_dir();
    let _ = std::fs::create_dir_all(&folder);
    let mut text = String::new();
    if let Some((buffer, footprint)) = shot {
        match save(&buffer, &footprint, &folder.join("screenshot.png")) {
            Ok((w, h)) => text.push_str(&format!("width={w}\nheight={h}\n")),
            Err(e) => tracing::warn!(error = %e, "benchmark: no screenshot"),
        }
    }
    let gate_failed = with(|r| {
        text.push_str(&format!("route={}\n", bench::route().as_str()));
        if let Some(interval) = bench::env_var("LARP_FRAME_INTERVAL_MS", "VICTORY_FRAME_INTERVAL_MS")
        {
            text.push_str(&format!("frame_interval_ms={}\n", interval.trim()));
        }
        if let Some(s) = r.frames.summary() {
            text.push_str(&format!(
                "seconds={:.0}\nframes={}\naverage={:.1}\nmedian_ms={:.2}\np95_ms={:.2}\np99_ms={:.2}\np999_ms={:.2}\nworst_ms={:.2}\nlow_1pct={:.1}\nlow_01pct={:.1}\nstutters_50ms={}\nstutters_100ms={}\nlowest={:.1}\nhighest={:.1}\n",
                s.seconds,
                s.frames,
                s.average,
                s.median_ms,
                s.p95_ms,
                s.p99_ms,
                s.p999_ms,
                s.worst_ms,
                s.low_1pct,
                s.low_01pct,
                s.stutters_50ms,
                s.stutters_100ms,
                s.lowest,
                s.highest
            ));
        }
        let frames_ms = r.frames.measured_frames_ms();
        if !frames_ms.is_empty() {
            let mut csv = String::with_capacity(frames_ms.len() * 16 + 24);
            csv.push_str("frame,frametime_ms\n");
            for (idx, ms) in frames_ms.iter().enumerate() {
                csv.push_str(&format!("{},{:.3}\n", idx + 1, ms));
            }
            if let Err(e) = std::fs::write(folder.join("frametimes.csv"), csv) {
                tracing::warn!(error = %e, "benchmark: frametimes.csv not written");
            }
        }
        // The CPU feed's figures: the card's busy average (the per-second
        // sampler's samples), the per-frame CPU time's percentiles (the
        // phase clock's per-frame totals, [`larp_core::bench::Recorder`]'s
        // math), and the submission rate the deferred planner
        // (`crate::submitplan`) amortises.
        if r.busy_samples > 0 {
            text.push_str(&format!(
                "gpu_util_avg={:.1}\n",
                r.busy_sum / r.busy_samples as f64
            ));
        }
        if let Some(s) = r.cpu.summary() {
            text.push_str(&format!(
                "cpu_frame_ms_p50={:.2}\ncpu_frame_ms_p99={:.2}\n",
                s.median_ms, s.p99_ms
            ));
        }
        if let Some(started) = r.started {
            let secs = started.elapsed().as_secs_f64();
            if secs > 0.0 {
                text.push_str(&format!(
                    "submit_count_per_s={:.1}\n",
                    crate::host::submit_count() as f64 / secs
                ));
            }
        }
        if !r.hist.is_empty() {
            let mut csv = String::with_capacity(r.hist.len() * 80 + 96);
            csv.push_str("frame");
            for name in crate::phaseclock::PHASE_NAMES {
                csv.push(',');
                csv.push_str(name);
                csv.push_str("_ns");
            }
            csv.push_str(",total_ns\n");
            for (idx, snap) in r.hist.iter().enumerate() {
                csv.push_str(&format!("{},", idx + 1));
                for ns in snap {
                    csv.push_str(&format!("{ns},"));
                }
                let total: u64 = snap.iter().sum();
                csv.push_str(&format!("{total}\n"));
            }
            if let Err(e) = std::fs::write(folder.join("phase_histogram.csv"), csv) {
                tracing::warn!(error = %e, "benchmark: phase_histogram.csv not written");
            }
        }
        let gb = |b: u64| b as f64 / f64::from(1u32 << 30);
        text.push_str(&format!(
            "vram_gb={:.2}\nram_gb={:.2}\n",
            gb(r.vram_peak),
            gb(r.ram_peak)
        ));
        // The host RAM gate: the run fails when its peak private WORKING
        // SET — the resident host-RAM footprint `ram_gb` reports — passes
        // the ceiling (`crate::host_mem_budget`). The private commit
        // (`PagefileUsage`, printed above for the record) is not gated: a
        // D3D12 title commits around twice its working set, the driver's
        // and runtime's address-space commitment for GPU resources that no
        // host-RAM ladder gives back, so gating the commit would fail every
        // healthy run.
        let commit_peak = r.ram_commit_peak.max(crate::host_mem_budget::peak());
        let commit_avg = r
            .ram_commit_sum
            .checked_div(r.ram_commit_samples)
            .unwrap_or_else(crate::host_mem_budget::average);
        let (shed_events, shed_bytes) = crate::host_mem_budget::totals();
        let over = larp_core::bench::gate(r.ram_peak, crate::host_mem_budget::ceiling());
        text.push_str(&format!(
            "ram_commit_peak_gb={:.2}\nram_commit_avg_gb={:.2}\nram_gate={}\nshed_events={shed_events}\nshed_bytes={shed_bytes}\n",
            gb(commit_peak),
            gb(commit_avg),
            if over.is_ok() { "pass" } else { "fail" },
        ));
        // The card's VRAM figures and gate, additively: the fields above
        // keep their order and names, so a default run's parsing is
        // unchanged. The ceiling is `crate::cardmem`'s effective one (the
        // `LARP_VRAM_BUDGET_MIB` override where set, else the card class's
        // — never a one-shot budget sample; `crate::host::video_memory` is
        // the moving figure). The VRAM gate fails the run only where the
        // override is set, so a default run's exit is unchanged.
        let ceiling = crate::cardmem::vram_ceiling();
        let vram_over = larp_core::bench::gate(r.vram_peak, ceiling);
        text.push_str(&format!(
            "vram_ceiling_mib={}\nvram_peak_mib={}\nvram_headroom_mib={}\nvram_gate={}\noom_textures={}\n",
            ceiling >> 20,
            r.vram_peak >> 20,
            ceiling.saturating_sub(r.vram_peak) >> 20,
            if vram_over.is_ok() { "pass" } else { "fail" },
            crate::cardmem::oom_textures(),
        ));
        // The card-side shed log beside `frametimes.csv` (only written
        // where a shed happened; the lines are deterministic).
        let shed_csv = crate::vram_budget::csv();
        if !shed_csv.is_empty() {
            let mut out =
                String::from("seq,source,resource_class,bytes,cumulative,ceiling,headroom\n");
            out.push_str(&shed_csv);
            if let Err(e) = std::fs::write(folder.join("shed_events.csv"), out) {
                tracing::warn!(error = %e, "benchmark: shed_events.csv not written");
            }
        }
        over.is_err() || (crate::cardmem::vram_budget_forced() && vram_over.is_err())
    });
    if let Err(e) = std::fs::write(folder.join("bench_stats.txt"), text) {
        tracing::warn!(error = %e, "benchmark: figures not written");
    }
    tracing::info!(folder = %folder.display(), "benchmark: done, closing");
    std::process::exit(if gate_failed { 1 } else { 0 });
}

/// Saves a readback buffer as an 8-bit RGB PNG.
fn save(
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    path: &Path,
) -> Result<(u32, u32), String> {
    let f = footprint.Footprint;
    let rgb: fn(&[u8]) -> [u8; 3] = match f.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => |p| [p[0], p[1], p[2]],
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => |p| [p[2], p[1], p[0]],
        DXGI_FORMAT_R10G10B10A2_UNORM => |p| {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            [0, 10, 20].map(|s| (v >> (s + 2)) as u8)
        },
        other => return Err(format!("format {} is not known", other.0)),
    };
    let mut raw = Vec::with_capacity((f.Width as usize * 3 + 1) * f.Height as usize);
    let mut data = std::ptr::null_mut();
    // SAFETY: GPU copy completed before `finish`; mapping covers `Height` rows of `RowPitch` bytes.
    unsafe {
        buffer
            .Map(0, None, Some(&mut data))
            .map_err(|e| e.to_string())?;
        let pitch = f.RowPitch as usize;
        for y in 0..f.Height as usize {
            let row =
                std::slice::from_raw_parts(data.cast::<u8>().add(y * pitch), f.Width as usize * 4);
            raw.push(0);
            for p in row.chunks_exact(4) {
                raw.extend(rgb(p));
            }
        }
        buffer.Unmap(0, None);
    }
    std::fs::write(path, png(f.Width, f.Height, &raw)).map_err(|e| e.to_string())?;
    Ok((f.Width, f.Height))
}

/// Encodes filtered RGB scanlines into an 8-bit RGB PNG.
fn png(width: u32, height: u32, raw: &[u8]) -> Vec<u8> {
    fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        png.extend((data.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend(kind);
        png.extend(data);
        let mut crc = !0u32;
        for &b in &png[start..] {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
            }
        }
        png.extend((!crc).to_be_bytes());
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, _) = zlib_rs::compress_slice(&mut compressed, raw, zlib_rs::DeflateConfig::new(3));
    chunk(&mut png, b"IDAT", idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

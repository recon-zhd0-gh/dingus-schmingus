//! Unattended 2-stage in-game benchmark support (`LARP_BENCH=rt|nort` or `VICTORY_BENCH=rt|nort`).
//!
//! When benchmark mode is enabled, the compatibility layer:
//! - briefly pulses Enter / gamepad A once a second during initial boot (`5..26 s`) to advance
//!   past title and menu screens,
//! - holds Left Shift (`0xA0`) and gamepad A in repeating 3.5 s hold / 0.5 s release windows
//!   (`26..58 s`) so any opening cutscene is skipped as soon as it starts (finishing strictly
//!   before movement and measurement begin),
//! - optionally drives a deterministic clean-room controller/camera route
//!   (`LARP_BENCH_ROUTE=idle|orbit|walk` or `VICTORY_BENCH_ROUTE`),
//! - records presented frame intervals, omitting the initial startup/settle window
//!   (`LARP_BENCH_SKIP_SEC`, default `65 s`),
//! - writes `screenshot.png`, `bench_stats.txt` (including p95/p99/p99.9, 1%-low, 0.1%-low,
//!   and >50/>100 ms stutter counts), and per-frame `frametimes.csv` (PortWatch Lab compatible)
//!   into `LARP_BENCH_DIR` / `VICTORY_BENCH_DIR` (always outside any source repository), then exits cleanly.

use std::sync::OnceLock;
use std::time::Instant;

/// Default seconds at the start omitted from frame-rate statistics (boot, menus,
/// opening cutscene skip, and post-menu settle) when the run is at least twice this length.
pub const SKIPPED_SECONDS: f64 = 65.0;

/// Seconds from the title's first input poll during which Enter / A is pulsed
/// once a second to advance past start screens and menus into loading.
const ENTER_SECONDS: std::ops::Range<f64> = 5.0..26.0;

/// Seconds from the title's first input poll during which Left Shift (`0xA0`) and
/// gamepad A are held in repeating 3.5 s hold / 0.5 s release windows so any
/// opening cutscene is skipped as soon as it begins. Ends cleanly before
/// [`ROUTE_START_SECONDS`] and [`SKIPPED_SECONDS`].
const CUTSCENE_SKIP_SECONDS: std::ops::Range<f64> = 26.0..58.0;

/// Length of each repeating cutscene-skip cycle (3.5 s continuous hold + 0.5 s release).
const CUTSCENE_SKIP_CYCLE_SECONDS: f64 = 4.0;
const CUTSCENE_SKIP_HOLD_SECONDS: f64 = 3.5;

/// Windows virtual key code for Left Shift (`VK_LSHIFT`), matching host keyboard reports.
const VK_LSHIFT: u8 = 0xA0;

/// Second from the title's first input poll at which the deterministic movement
/// route begins (after a short settle gap following [`CUTSCENE_SKIP_SECONDS`]).
const ROUTE_START_SECONDS: f64 = 60.0;

/// Reads a `LARP_*` environment variable with fallback to the legacy `VICTORY_*` name.
pub fn env_var(larp_key: &str, victory_key: &str) -> Option<String> {
    std::env::var(larp_key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var(victory_key)
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
}

/// Deterministic input route executed during automated gameplay benchmarks
/// (`LARP_BENCH_ROUTE=idle|orbit|walk`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Route {
    /// No movement after startup Enter pulses (legacy standing measurement).
    #[default]
    Idle,
    /// Continuous camera sweep + alternating forward/back strafe (16 s cycle).
    Orbit,
    /// Walking, sprinting, strafing, and camera sweeps (24 s cycle).
    Walk,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Orbit => "orbit",
            Self::Walk => "walk",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "orbit" => Self::Orbit,
            "walk" => Self::Walk,
            _ => Self::Idle,
        }
    }
}

/// Whether this process is running an automated benchmark (`LARP_BENCH=rt|nort`).
pub fn running() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        env_var("LARP_BENCH", "VICTORY_BENCH")
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "rt" | "nort"))
    })
}

/// How long the benchmark runs in minutes (`LARP_BENCH_MINUTES`, default 5, 1..=240).
pub fn minutes() -> u64 {
    static MINS: OnceLock<u64> = OnceLock::new();
    *MINS.get_or_init(|| {
        env_var("LARP_BENCH_MINUTES", "VICTORY_BENCH_MINUTES")
            .and_then(|v| v.trim().parse().ok())
            .filter(|m| (1..=240).contains(m))
            .unwrap_or(5)
    })
}

/// Seconds omitted from the start of frame-rate statistics
/// (`LARP_BENCH_SKIP_SEC`, default [`SKIPPED_SECONDS`], 0..=600).
pub fn skipped_seconds() -> f64 {
    static SKIP: OnceLock<f64> = OnceLock::new();
    *SKIP.get_or_init(|| {
        env_var("LARP_BENCH_SKIP_SEC", "VICTORY_BENCH_SKIP_SEC")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|s| s.is_finite() && (0.0..=600.0).contains(s))
            .unwrap_or(SKIPPED_SECONDS)
    })
}

/// Selected deterministic input route (`LARP_BENCH_ROUTE`, default `idle`).
pub fn route() -> Route {
    static ROUTE: OnceLock<Route> = OnceLock::new();
    *ROUTE.get_or_init(|| {
        env_var("LARP_BENCH_ROUTE", "VICTORY_BENCH_ROUTE")
            .map(|v| Route::parse(&v))
            .unwrap_or_default()
    })
}

/// Frame clock interval override in milliseconds (`LARP_FRAME_INTERVAL_MS` or
/// `VICTORY_FRAME_INTERVAL_MS`, `0` = uncapped / no wait, `0..=1000`).
pub fn frame_interval_override_ms() -> Option<f64> {
    static OVERRIDE: OnceLock<Option<f64>> = OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        env_var("LARP_FRAME_INTERVAL_MS", "VICTORY_FRAME_INTERVAL_MS")
            .and_then(|v| parse_interval_ms(&v))
    })
}

pub fn parse_interval_ms(spec: &str) -> Option<f64> {
    spec.trim()
        .parse::<f64>()
        .ok()
        .filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))
}

/// Whether Enter / A is pulsed at `seconds` (brief 150 ms tap once per second).
fn enter_down(seconds: f64) -> bool {
    ENTER_SECONDS.contains(&seconds) && seconds.fract() < 0.15
}

/// Whether the cutscene-skip hold (Left Shift / gamepad A) is active at `seconds`
/// (repeating 3.5 s continuous hold + 0.5 s release across [`CUTSCENE_SKIP_SECONDS`]).
fn cutscene_skip_down(seconds: f64) -> bool {
    CUTSCENE_SKIP_SECONDS.contains(&seconds)
        && (seconds - CUTSCENE_SKIP_SECONDS.start).rem_euclid(CUTSCENE_SKIP_CYCLE_SECONDS)
            < CUTSCENE_SKIP_HOLD_SECONDS
}

/// Whether synthetic gamepad button A should be held at `seconds`
/// (menu confirm taps during [`ENTER_SECONDS`], continuous cutscene-skip holds
/// during [`CUTSCENE_SKIP_SECONDS`]).
pub fn synthetic_gamepad_a_at(seconds: f64) -> bool {
    enter_down(seconds) || cutscene_skip_down(seconds)
}

/// Whether synthetic gamepad button A is currently held by the automated benchmark.
pub fn synthetic_gamepad_a() -> bool {
    running() && synthetic_gamepad_a_at(bench_elapsed())
}

/// Virtual key codes driven at `seconds` for `route`.
pub fn route_keys(route: Route, seconds: f64) -> Vec<u8> {
    if enter_down(seconds) {
        return vec![0x0D];
    }
    if cutscene_skip_down(seconds) {
        return vec![VK_LSHIFT];
    }
    if seconds < ROUTE_START_SECONDS {
        return Vec::new();
    }
    let t = seconds - ROUTE_START_SECONDS;
    match route {
        Route::Idle => Vec::new(),
        Route::Orbit => {
            let phase = t.rem_euclid(16.0);
            if phase < 4.0 {
                vec![b'L']
            } else if phase < 8.0 {
                vec![b'W', b'L']
            } else if phase < 12.0 {
                vec![b'J']
            } else {
                vec![b'S', b'J']
            }
        }
        Route::Walk => {
            let phase = t.rem_euclid(24.0);
            if phase < 4.0 {
                vec![b'W']
            } else if phase < 8.0 {
                vec![b'W', VK_LSHIFT, b'L']
            } else if phase < 12.0 {
                vec![b'W', b'D']
            } else if phase < 16.0 {
                vec![b'L', b'I']
            } else if phase < 20.0 {
                vec![b'W', VK_LSHIFT, b'J']
            } else {
                vec![b'S', b'A']
            }
        }
    }
}

fn bench_elapsed() -> f64 {
    static SINCE: OnceLock<Instant> = OnceLock::new();
    SINCE.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Virtual key codes currently driven by the automated benchmark.
pub fn synthetic_keys() -> Vec<u8> {
    if !running() {
        return Vec::new();
    }
    route_keys(route(), bench_elapsed())
}

/// Presented frame intervals in seconds.
#[derive(Default)]
pub struct Recorder {
    frames: Vec<f64>,
}

/// Aggregated frame-rate and frametime distribution statistics over the measured gameplay window.
#[derive(Debug, PartialEq)]
pub struct Summary {
    pub seconds: f64,
    pub frames: usize,
    pub average: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub worst_ms: f64,
    pub low_1pct: f64,
    pub low_01pct: f64,
    pub stutters_50ms: usize,
    pub stutters_100ms: usize,
    pub lowest: f64,
    pub highest: f64,
}

/// The host RAM gate over a run's peak private commit: `Ok(())` where the
/// peak is at or under `ceiling` (equality passes), `Err` with the bytes
/// over it. Dependency-free, so it is unit-testable with synthetic traces.
pub fn gate(peak_commit: u64, ceiling: u64) -> Result<(), u64> {
    if peak_commit <= ceiling {
        Ok(())
    } else {
        Err(peak_commit - ceiling)
    }
}

/// The host RAM gate: the ceiling on a run's peak private commit and the
/// samples that fed it, with the check the benchmark's summary path runs
/// ([`gate`]). Where [`Recorder`] holds the frame figures, this holds the
/// memory figures; the run fails when its peak commit passes the ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemGate {
    /// The ceiling in bytes.
    pub ceiling: u64,
    peak: u64,
    sum: u64,
    samples: u64,
}

impl MemGate {
    /// A gate with a `ceiling` and no samples yet.
    pub fn new(ceiling: u64) -> Self {
        Self { ceiling, peak: 0, sum: 0, samples: 0 }
    }

    /// Records one private-commit sample.
    pub fn sample(&mut self, commit: u64) {
        self.peak = self.peak.max(commit);
        self.sum = self.sum.saturating_add(commit);
        self.samples += 1;
    }

    /// The mean of the samples recorded; 0 with none.
    pub fn average(&self) -> u64 {
        self.sum.checked_div(self.samples).unwrap_or(0)
    }

    /// The gate's check over the peak recorded ([`gate`]).
    pub fn check(&self) -> Result<(), u64> {
        gate(self.peak, self.ceiling)
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    let idx = ((sorted.len() as f64 * p) as usize).min(sorted.len() - 1);
    sorted[idx]
}

impl Recorder {
    pub fn add(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            self.frames.push(seconds);
        }
    }

    fn measured_slice(&self, skip_secs: f64) -> Option<&[f64]> {
        let total: f64 = self.frames.iter().sum();
        let skip = if skip_secs > 0.0 && total >= skip_secs + 25.0 {
            skip_secs
        } else {
            0.0
        };
        let mut at = 0.0;
        let first = self.frames.iter().position(|dt| {
            at += dt;
            at > skip
        })?;
        let frames = &self.frames[first..];
        (!frames.is_empty()).then_some(frames)
    }

    pub fn measured_frames_ms(&self) -> Vec<f64> {
        self.measured_frames_ms_with_skip(skipped_seconds())
    }

    pub fn measured_frames_ms_with_skip(&self, skip_secs: f64) -> Vec<f64> {
        self.measured_slice(skip_secs)
            .map(|slice| slice.iter().map(|dt| dt * 1000.0).collect())
            .unwrap_or_default()
    }

    pub fn summary(&self) -> Option<Summary> {
        self.summary_with_skip(skipped_seconds())
    }

    pub fn summary_with_skip(&self, skip_secs: f64) -> Option<Summary> {
        let frames = self.measured_slice(skip_secs)?;
        let seconds: f64 = frames.iter().sum();
        if seconds <= 0.0 {
            return None;
        }
        let average = frames.len() as f64 / seconds;
        let mut sorted = frames.to_vec();
        sorted.sort_by(f64::total_cmp);
        let median_ms = sorted[sorted.len() / 2] * 1000.0;
        let p95 = percentile_sorted(&sorted, 0.95);
        let p99 = percentile_sorted(&sorted, 0.99);
        let p999 = percentile_sorted(&sorted, 0.999);
        let worst = *sorted.last()?;
        let stutters_50ms = frames.iter().filter(|&&dt| dt > 0.050).count();
        let stutters_100ms = frames.iter().filter(|&&dt| dt > 0.100).count();
        let (mut lowest, mut highest) = (f64::INFINITY, 0.0f64);
        let (mut span, mut count) = (0.0, 0u32);
        for dt in frames {
            span += dt;
            count += 1;
            if span >= 1.0 {
                let fps = f64::from(count) / span;
                lowest = lowest.min(fps);
                highest = highest.max(fps);
                (span, count) = (0.0, 0);
            }
        }
        if highest == 0.0 {
            (lowest, highest) = (average, average);
        }
        Some(Summary {
            seconds,
            frames: frames.len(),
            average,
            median_ms,
            p95_ms: p95 * 1000.0,
            p99_ms: p99 * 1000.0,
            p999_ms: p999 * 1000.0,
            worst_ms: worst * 1000.0,
            low_1pct: 1.0 / p99,
            low_01pct: 1.0 / p999,
            stutters_50ms,
            stutters_100ms,
            lowest,
            highest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_window_of_a_long_run_is_left_out() {
        let mut r = Recorder::default();
        (0..65).for_each(|_| r.add(1.0));
        (0..3000).for_each(|_| r.add(0.02));
        (0..300).for_each(|_| r.add(0.1));
        let s = r.summary_with_skip(65.0).expect("summary");
        assert_eq!(s.frames, 3300);
        assert!((s.seconds - 90.0).abs() < 1e-6);
        assert!((s.median_ms - 20.0).abs() < 1e-6);
        assert!((s.p99_ms - 100.0).abs() < 1e-6);
        assert!((s.low_1pct - 10.0).abs() < 1e-6);
        assert!((s.low_01pct - 10.0).abs() < 1e-6);
        assert_eq!(s.stutters_50ms, 300);
        assert_eq!(s.stutters_100ms, 0);
        assert_eq!(r.measured_frames_ms_with_skip(65.0).len(), 3300);
    }

    #[test]
    fn enter_and_cutscene_skip_end_strictly_before_measurement_skip() {
        const {
            assert!(ENTER_SECONDS.end <= CUTSCENE_SKIP_SECONDS.start);
            assert!(CUTSCENE_SKIP_SECONDS.end < ROUTE_START_SECONDS);
            assert!(ROUTE_START_SECONDS < SKIPPED_SECONDS);
        }
        assert!(!enter_down(4.9));
        assert!(enter_down(5.05));
        assert!(synthetic_gamepad_a_at(5.05));
        assert!(enter_down(25.05));
        assert!(!enter_down(26.05));

        // Repeating 3.5 s hold + 0.5 s release during cutscene-skip window (26..58 s)
        assert!(cutscene_skip_down(26.0));
        assert!(cutscene_skip_down(29.4));
        assert!(!cutscene_skip_down(29.6));
        assert!(cutscene_skip_down(30.1));
        assert!(cutscene_skip_down(57.4));
        assert!(!cutscene_skip_down(57.6));
        assert!(!cutscene_skip_down(58.0));

        assert_eq!(route_keys(Route::Orbit, 27.5), vec![VK_LSHIFT]);
        assert!(synthetic_gamepad_a_at(27.5));
        assert!(route_keys(Route::Orbit, 29.6).is_empty());
        assert!(!synthetic_gamepad_a_at(29.6));
        assert!(!synthetic_gamepad_a_at(61.0));
    }

    #[test]
    fn gate_fails_over_ceiling() {
        let gib = 1u64 << 30;
        let mib = 1u64 << 20;
        let ceiling = 10 * gib + 512 * mib; // 10.5 GiB
        // A trace peaking at 10.6 GiB fails the gate by its excess ...
        let peak = 10 * gib + 614 * mib;
        assert_eq!(gate(peak, ceiling), Err(peak - ceiling));
        // ... 10.4 GiB passes ...
        assert_eq!(gate(10 * gib + 410 * mib, ceiling), Ok(()));
        // ... and boundary equality passes.
        assert_eq!(gate(ceiling, ceiling), Ok(()));
        // The average is computed correctly from the samples.
        let mut g = MemGate::new(ceiling);
        assert_eq!(g.average(), 0);
        assert_eq!(g.check(), Ok(()));
        g.sample(9 * gib);
        g.sample(11 * gib);
        g.sample(10 * gib);
        assert_eq!(g.average(), (9 * gib + 11 * gib + 10 * gib) / 3);
        assert_eq!(g.check(), Err(11 * gib - ceiling));
    }

    #[test]
    fn routes_and_interval_parsing_work() {
        assert_eq!(route_keys(Route::Orbit, 61.0), vec![b'L']);
        assert_eq!(route_keys(Route::Orbit, 65.0), vec![b'W', b'L']);
        assert_eq!(route_keys(Route::Walk, 65.0), vec![b'W', VK_LSHIFT, b'L']);
        assert_eq!(parse_interval_ms("0"), Some(0.0));
        assert_eq!(parse_interval_ms("16.667"), Some(16.667));
        assert_eq!(parse_interval_ms("-1"), None);
        assert_eq!(parse_interval_ms("1001"), None);

        // A 120 s sanity run must still skip the 65 s startup window.
        let mut r2 = Recorder::default();
        (0..120).for_each(|_| r2.add(1.0));
        let s2 = r2.summary_with_skip(65.0).expect("120 s summary");
        assert_eq!(s2.frames, 55);
    }
}

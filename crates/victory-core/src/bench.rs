//! Unattended in-game benchmark support (`VICTORY_BENCH=rt|nort`).
//!
//! When `VICTORY_BENCH` is set to `rt` or `nort`, the compatibility layer:
//! - briefly presses Enter / gamepad A once a second during startup to advance
//!   past title and menu screens into gameplay,
//! - records presented frame intervals, skipping the initial loading/menu window,
//! - captures a final backbuffer screenshot (`screenshot.png`) and summary
//!   metrics (`bench_stats.txt`) into `VICTORY_BENCH_DIR` (always outside any
//!   source repository) after `VICTORY_BENCH_MINUTES` minutes, then exits cleanly.

use std::sync::OnceLock;
use std::time::Instant;

/// Default seconds at the start omitted from frame-rate statistics (boot & menus)
/// when the run is at least twice this length.
pub const SKIPPED_SECONDS: f64 = 60.0;

/// Whether this process is running an automated benchmark (`VICTORY_BENCH=rt|nort`).
pub fn running() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VICTORY_BENCH")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "rt" | "nort"))
    })
}

/// How long the benchmark runs in minutes (`VICTORY_BENCH_MINUTES`, default 5, 1..=240).
pub fn minutes() -> u64 {
    static MINS: OnceLock<u64> = OnceLock::new();
    *MINS.get_or_init(|| {
        std::env::var("VICTORY_BENCH_MINUTES")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|m| (1..=240).contains(m))
            .unwrap_or(5)
    })
}

/// Seconds from the title's first input poll during which Enter / A is pulsed
/// once a second to advance past start screens and menus into gameplay.
const ENTER_SECONDS: std::ops::Range<f64> = 5.0..75.0;

/// Whether Enter / A is held down at `seconds` (brief 150 ms pulse once per second).
fn enter_down(seconds: f64) -> bool {
    ENTER_SECONDS.contains(&seconds) && seconds.fract() < 0.15
}

/// Whether the automated benchmark is pulsing Enter / A right now.
pub fn presses_enter() -> bool {
    static SINCE: OnceLock<Instant> = OnceLock::new();
    running() && enter_down(SINCE.get_or_init(Instant::now).elapsed().as_secs_f64())
}

/// Presented frame intervals in seconds.
#[derive(Default)]
pub struct Recorder {
    frames: Vec<f64>,
}

/// Aggregated frame-rate statistics over the measured gameplay window.
#[derive(Debug, PartialEq)]
pub struct Summary {
    pub seconds: f64,
    pub frames: usize,
    pub average: f64,
    pub median_ms: f64,
    /// Frame rate corresponding to the 99th percentile (slowest 1%) frame time.
    pub low_1pct: f64,
    /// Slowest and quickest whole second.
    pub lowest: f64,
    pub highest: f64,
}

impl Recorder {
    pub fn add(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            self.frames.push(seconds);
        }
    }

    pub fn summary(&self) -> Option<Summary> {
        let total: f64 = self.frames.iter().sum();
        let skip = if total >= 2.0 * SKIPPED_SECONDS - 10.0 {
            SKIPPED_SECONDS
        } else {
            0.0
        };
        let mut at = 0.0;
        let first = self.frames.iter().position(|dt| {
            at += dt;
            at > skip
        })?;
        let frames = &self.frames[first..];
        let seconds: f64 = frames.iter().sum();
        if seconds <= 0.0 || frames.is_empty() {
            return None;
        }
        let average = frames.len() as f64 / seconds;
        let mut sorted = frames.to_vec();
        sorted.sort_by(f64::total_cmp);
        let median_ms = sorted[sorted.len() / 2] * 1000.0;
        let slow = sorted[((sorted.len() as f64 * 0.99) as usize).min(sorted.len() - 1)];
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
            low_1pct: 1.0 / slow,
            lowest,
            highest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_minute_of_a_long_run_is_left_out() {
        let mut r = Recorder::default();
        // 60 s of 1 fps boot/loading screens (should be skipped)
        (0..60).for_each(|_| r.add(1.0));
        // 60 s of 50 fps gameplay
        (0..3000).for_each(|_| r.add(0.02));
        // 30 s of 10 fps heavy scene
        (0..300).for_each(|_| r.add(0.1));
        let s = r.summary().expect("summary");
        assert_eq!(s.frames, 3300);
        assert!((s.seconds - 90.0).abs() < 1e-6);
        assert!((s.average - (3300.0 / 90.0)).abs() < 1e-6);
        assert!((s.median_ms - 20.0).abs() < 1e-6);
        assert!((s.low_1pct - 10.0).abs() < 1e-6);
        assert!((s.lowest - 10.0).abs() < 1e-6);
        assert!((s.highest - 50.0).abs() < 1e-6);
    }

    #[test]
    fn short_runs_keep_all_frames() {
        let mut r = Recorder::default();
        (0..100).for_each(|_| r.add(0.05));
        let s = r.summary().expect("summary");
        assert_eq!(s.frames, 100);
        assert!((s.average - 20.0).abs() < 1e-6);
        assert!((s.median_ms - 50.0).abs() < 1e-6);
    }

    #[test]
    fn enter_pulses_only_within_startup_window() {
        assert!(!enter_down(4.9));
        assert!(enter_down(5.05));
        assert!(!enter_down(5.50));
        assert!(enter_down(60.10));
        assert!(!enter_down(75.05));
    }
}

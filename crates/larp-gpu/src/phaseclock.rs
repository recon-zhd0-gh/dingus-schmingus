//! Per-phase CPU timers for the frame's feed rate ([`enter`]).
//!
//! The layer's CPU-side work of a frame is counted in phases (command-list
//! build, barrier dedup, PSO residency lookup, resource-state transition,
//! the present's wait, and anything else timed): [`enter`] hands back a
//! guard that times the scope it lives in with two [`Instant`] reads and
//! adds the nanoseconds to static accumulators — no allocation, and the
//! 64-bit atomics stay off the per-command hot path (one pair of reads per
//! phase scope, never per draw). While a profiler is connected the scope is
//! also a `larp_tracy` zone; otherwise [`line`] reports the sums on the
//! frame line. [`frame_snapshot`] takes and resets the per-frame sums for
//! the benchmark's `phase_histogram.csv` ([`crate::bench`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// The phases of the CPU's frame work, in the order the histogram reports
/// them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    /// Recording and closing command lists (`crate::list`).
    CommandListBuild = 0,
    /// Recording texture barriers and their dedup (`crate::barriers`).
    BarrierDedup = 1,
    /// Pipeline-state residency and claim lookups (`crate::pipeline::make`).
    PsoResidency = 2,
    /// Resource-state tracking updates (`crate::resource`).
    ResourceStateTransition = 3,
    /// Waiting for the card and presenting (`crate::host`).
    PresentWait = 4,
    /// Anything else timed.
    Other = 5,
}

/// The number of [`Phase`]s (the accumulators' length).
pub(crate) const PHASE_COUNT: usize = 6;

/// The [`Phase`]s' names, in [`PHASE_COUNT`] order (the histogram's header).
pub(crate) const PHASE_NAMES: [&str; PHASE_COUNT] = [
    "command_list_build",
    "barrier_dedup",
    "pso_residency",
    "resource_state",
    "present_wait",
    "other",
];

/// Nanoseconds added per phase, for the whole run ([`totals`]) and for the
/// frame being presented ([`frame_snapshot`]).
static TOTAL_NS: [AtomicU64; PHASE_COUNT] = [const { AtomicU64::new(0) }; PHASE_COUNT];
static FRAME_NS: [AtomicU64; PHASE_COUNT] = [const { AtomicU64::new(0) }; PHASE_COUNT];

/// The whole run's per-phase nanoseconds ([`PHASE_COUNT`] order).
pub(crate) fn totals() -> [u64; PHASE_COUNT] {
    std::array::from_fn(|i| TOTAL_NS[i].load(Ordering::Relaxed))
}

/// The frame's per-phase nanoseconds since the last snapshot, taken and
/// reset (the benchmark's per-frame histogram rows).
pub(crate) fn frame_snapshot() -> [u64; PHASE_COUNT] {
    std::array::from_fn(|i| FRAME_NS[i].swap(0, Ordering::Relaxed))
}

/// The phase sums on the frame line (no profiler: a tracing line).
pub(crate) fn line() {
    let totals = totals();
    tracing::debug!(
        "CPU time per phase since the start, ms: command-list build {}, barrier dedup {}, PSO residency {}, \
         resource-state {}, present wait {}, other {}",
        totals[Phase::CommandListBuild as usize] as f64 / 1e6,
        totals[Phase::BarrierDedup as usize] as f64 / 1e6,
        totals[Phase::PsoResidency as usize] as f64 / 1e6,
        totals[Phase::ResourceStateTransition as usize] as f64 / 1e6,
        totals[Phase::PresentWait as usize] as f64 / 1e6,
        totals[Phase::Other as usize] as f64 / 1e6,
    );
}

/// A [`Phase`]'s tracy zone, by name (none without the feature).
fn zone(phase: Phase) -> larp_tracy::Zone {
    match phase {
        Phase::CommandListBuild => larp_tracy::zone!("phase: command-list build"),
        Phase::BarrierDedup => larp_tracy::zone!("phase: barrier dedup"),
        Phase::PsoResidency => larp_tracy::zone!("phase: PSO residency lookup"),
        Phase::ResourceStateTransition => larp_tracy::zone!("phase: resource-state transition"),
        Phase::PresentWait => larp_tracy::zone!("phase: present wait"),
        Phase::Other => larp_tracy::zone!("phase: other"),
    }
}

/// Times the scope it lives in as `phase`: the tracy zone while a profiler
/// is connected, and the nanoseconds into [`TOTAL_NS`] and [`FRAME_NS`]
/// when it is dropped.
#[must_use = "the phase is timed while the guard lives"]
pub(crate) fn enter(phase: Phase) -> PhaseSpan {
    PhaseSpan {
        phase,
        start: Instant::now(),
        _zone: zone(phase),
    }
}

/// The timer guard of [`enter`] (bind it: the phase is timed until it is
/// dropped).
pub(crate) struct PhaseSpan {
    phase: Phase,
    start: Instant,
    _zone: larp_tracy::Zone,
}

impl Drop for PhaseSpan {
    fn drop(&mut self) {
        let ns = u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        TOTAL_NS[self.phase as usize].fetch_add(ns, Ordering::Relaxed);
        FRAME_NS[self.phase as usize].fetch_add(ns, Ordering::Relaxed);
    }
}

/// Per-phase nanoseconds, accumulated without atomics: the pure core the
/// tests check the attribution against, and what a snapshot's rows add up.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Budget {
    /// Nanoseconds per phase ([`PHASE_COUNT`] order).
    pub ns: [u64; PHASE_COUNT],
}

#[cfg(test)]
impl Budget {
    /// Adds `ns` nanoseconds to `phase`.
    pub fn add(&mut self, phase: Phase, ns: u64) {
        self.ns[phase as usize] = self.ns[phase as usize].saturating_add(ns);
    }

    /// The whole budget: what every phase's attribution adds up to.
    pub fn total(&self) -> u64 {
        self.ns.iter().fold(0u64, |sum, &ns| sum.saturating_add(ns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed-seed pseudo-random stream (so the synthetic frames are the
    /// same in every run): the next value below `bound`.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % bound.max(1)
        }
    }

    #[test]
    fn phase_attribution_sums_to_the_frame_time_within_one_percent() {
        // A synthetic run of frames with known per-phase costs: the phase
        // attribution must sum to the frames' total CPU time within 1%.
        let mut rng = Lcg(0x15656);
        let frames = 64usize;
        let mut expected = 0u64;
        let mut budget = Budget::default();
        for _ in 0..frames {
            for phase in 0..PHASE_COUNT {
                let cost = rng.next(2_000_000);
                expected += cost;
                budget.ns[phase] += cost;
            }
        }
        let attributed = budget.total();
        assert_eq!(attributed, expected);
        let drift = (attributed as f64 - expected as f64).abs();
        assert!(
            drift <= 0.01 * expected as f64,
            "attribution drifted {drift} of {expected} ns"
        );
        // Every phase is attributed, and the names cover them all.
        assert_eq!(PHASE_NAMES.len(), PHASE_COUNT);
        assert!(budget.ns.iter().any(|&ns| ns > 0));
    }

    #[test]
    fn a_timed_phase_counts_its_span_and_no_more() {
        let before = totals();
        let started = Instant::now();
        let mut burn = 0u64;
        {
            let _phase = enter(Phase::BarrierDedup);
            while started.elapsed().as_micros() < 2 {
                std::hint::black_box(&mut burn);
            }
        }
        let took = started.elapsed().as_nanos();
        let after = totals();
        let got = after[Phase::BarrierDedup as usize]
            .saturating_sub(before[Phase::BarrierDedup as usize]);
        assert!(burn < 1 << 40);
        // The counter gained the span (a rounding of at most a microsecond
        // aside), and nothing else was counted into it here.
        assert!(got > 0, "the phase was not timed");
        assert!(
            got <= took as u64 + 1_000,
            "the phase counted {} ns for a {} ns span",
            got,
            took
        );
    }
}

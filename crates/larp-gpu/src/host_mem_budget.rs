//! The host's memory budget: a ceiling on the process's private commit and
//! the deterministic ladder that gives bytes back when it is passed
//! ([`crate::cardmem`] is the same shape on the card's side;
//! [`crate::hostmem`] is the account of what the pools hold).
//!
//! The ceiling is derived once from the host's physical memory
//! ([`ceiling_from`]: 21/32 of it, clamped — 10.5 GiB on a 16 GiB host,
//! strictly tighter on a 12 GiB one), or named by the launch
//! (`LARP_HOST_MEM_BUDGET_MIB`, in the shape of `crate::cardmem::ask`).
//! Shedding
//! stops at the ceiling less a margin ([`target_bytes`]): the margin covers
//! what no pool names — the runtime's and the driver's own commit, command
//! lists among them (measured at ~0.68 MB each in `crate::host`).
//!
//! The ladder walks its rungs ([`RUNGS`]) in fixed order; each rung gives
//! back what it can with no live reference (a source a descriptor still
//! names reports nothing and is never dropped), and every shed says
//! `{seq, reason_code, bytes}` to a bounded event log ([`note`]). Rung
//! order is total, so identical states reproduce identical event sequences.
//! [`tick`] samples the commit (throttled) and runs the ladder from the
//! presenting thread's per-frame look; an idle ladder costs one throttled
//! sample and one comparison.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// One rung of the shed ladder, in the order rungs are walked ([`RUNGS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Rung {
    /// Shrink the staging ring to its low-water mark (`crate::staging`).
    StagingRingShrink = 0,
    /// Evict cold entries of the in-RAM shader caches.
    ShaderCacheEvict,
    /// Release decoded-but-unreferenced texture scratch.
    TextureScratchRelease,
    /// Collapse duplicate host mirrors of ray-tracing structures.
    RtMirrorCollapse,
    /// Force GPU-side residency of the largest host heap (last resort).
    LargestHeapResidencyForce,
}

/// Every rung, in the ladder's order.
pub(crate) const RUNGS: [Rung; 5] = [
    Rung::StagingRingShrink,
    Rung::ShaderCacheEvict,
    Rung::TextureScratchRelease,
    Rung::RtMirrorCollapse,
    Rung::LargestHeapResidencyForce,
];

impl Rung {
    /// Its reason code in the event log.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::StagingRingShrink => "STAGING_RING_SHRINK",
            Self::ShaderCacheEvict => "SHADER_CACHE_EVICT",
            Self::TextureScratchRelease => "TEXTURE_SCRATCH_RELEASE",
            Self::RtMirrorCollapse => "RT_MIRROR_COLLAPSE",
            Self::LargestHeapResidencyForce => "LARGEST_HEAP_RESIDENCY_FORCE",
        }
    }
}

/// The bounds of the ceiling, in MiB.
const CEILING_MIB_LEAST: u64 = 2048;
const CEILING_MIB_MOST: u64 = 12 * 1024;

/// The ceiling in bytes for a host with `phys` bytes of physical memory,
/// with the launch's `asked_mib` taking its place clamped: 21/32 of the
/// physical memory, clamped — 10.5 GiB on a 16 GiB host, strictly tighter
/// on a 12 GiB one. Pure, for the tests.
pub(crate) fn ceiling_from(phys: u64, asked_mib: Option<u64>) -> u64 {
    if let Some(mib) = asked_mib {
        return mib.clamp(CEILING_MIB_LEAST, CEILING_MIB_MOST) << 20;
    }
    ((phys >> 20) * 21 / 32).clamp(CEILING_MIB_LEAST, CEILING_MIB_MOST) << 20
}

/// What shedding aims to stay under: the ceiling less a margin (a
/// sixteenth of it, at least 256 MiB) covering what no pool names.
pub(crate) fn target_bytes(ceiling: u64) -> u64 {
    ceiling.saturating_sub((ceiling / 16).max(256 << 20))
}

/// The deterministic shed plan for `over` bytes given what each rung can
/// give up: walks [`RUNGS`] in fixed order, taking at each what it can up
/// to what is left, stopping as soon as the plan covers `over`. Ordered and
/// total, so identical states reproduce identical plans; a rung with
/// nothing to give up (or a live reference on it) is skipped.
#[allow(dead_code)] // the deterministic model of `sheds`; the tests check it.
pub(crate) fn shed_plan(over: u64, available: [u64; RUNGS.len()]) -> Vec<(usize, u64)> {
    let mut plan = Vec::new();
    let mut left = over;
    for (i, can) in available.iter().enumerate() {
        if left == 0 {
            break;
        }
        let take = (*can).min(left);
        if take > 0 {
            plan.push((i, take));
            left -= take;
        }
    }
    plan
}

/// The host's physical memory in bytes, 16 GiB where the system says none.
fn physical_bytes() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut s = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: our own system and a sized structure.
    let asked = unsafe { GlobalMemoryStatusEx(&mut s) } != 0;
    if asked { s.ullTotalPhys } else { 16 << 30 }
}

/// The ceiling in bytes for this run: derived once from the host's physical
/// memory, or named by `LARP_HOST_MEM_BUDGET_MIB` (clamped).
pub(crate) fn ceiling() -> u64 {
    static CEILING: OnceLock<u64> = OnceLock::new();
    *CEILING.get_or_init(|| {
        let asked =
            larp_core::bench::env_var("LARP_HOST_MEM_BUDGET_MIB", "VICTORY_HOST_MEM_BUDGET_MIB")
                .and_then(|v| v.trim().parse::<u64>().ok());
        let ceiling = ceiling_from(physical_bytes(), asked);
        tracing::info!("host memory: budget {} MB", ceiling >> 20);
        ceiling
    })
}

/// How often the commit is sampled from the per-frame look.
const TICK: Duration = Duration::from_millis(200);
/// How long a shed pass is held before another may run.
const HELD: Duration = Duration::from_millis(50);
/// Events the log keeps (the oldest goes out past it).
const EVENTS_KEPT: usize = 64;

/// What the ladder holds: the window's commit figures, the bounded event
/// log, and what each rung gives back ([`register`]).
struct State {
    peak: u64,
    sum: u64,
    samples: u64,
    seen: Option<Instant>,
    shed_at: Option<Instant>,
    seq: u64,
    events: Vec<(u64, &'static str, u64)>,
    registered: [Option<fn() -> u64>; RUNGS.len()],
}

static STATE: Mutex<State> = Mutex::new(State {
    peak: 0,
    sum: 0,
    samples: 0,
    seen: None,
    shed_at: None,
    seq: 0,
    events: Vec::new(),
    registered: [None; RUNGS.len()],
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Registers what `rung` gives back: a call that reclaims now and says the
/// bytes reclaimed, made with no lock of the layer's held. Overwrites an
/// earlier registration.
#[allow(dead_code)] // the ladder's extension point: the rung hooks register into it.
pub(crate) fn register(rung: Rung, shed: fn() -> u64) {
    state().registered[rung as usize] = Some(shed);
}

/// Records one commit sample (the benchmark's 1 Hz poll and [`tick`]'s).
pub(crate) fn sample(commit: u64) {
    let mut s = state();
    s.peak = s.peak.max(commit);
    s.sum = s.sum.saturating_add(commit);
    s.samples += 1;
}

/// The peak commit sampled over the measured window.
pub(crate) fn peak() -> u64 {
    state().peak
}

/// The mean commit sampled over the measured window; 0 with no samples.
pub(crate) fn average() -> u64 {
    let s = state();
    s.sum.checked_div(s.samples).unwrap_or(0)
}

/// The event log's totals: `(events, bytes)` shed so far.
pub(crate) fn totals() -> (usize, u64) {
    let s = state();
    (s.events.len(), s.events.iter().map(|&(_, _, b)| b).sum())
}

/// Says one shed to the event log: `{seq, reason_code, bytes}`.
fn note(rung: Rung, bytes: u64) {
    let mut s = state();
    s.seq += 1;
    let seq = s.seq;
    if s.events.len() >= EVENTS_KEPT {
        s.events.remove(0);
    }
    s.events.push((seq, rung.code(), bytes));
}

/// Runs the ladder for `over` bytes: walks the rungs in fixed order, asks
/// each what it can give up, says every shed to the event log, and stops as
/// soon as the plan covers `over`.
fn sheds(over: u64) {
    let mut left = over;
    for &rung in &RUNGS {
        if left == 0 {
            break;
        }
        let Some(shed) = state().registered[rung as usize] else {
            continue;
        };
        let got = shed();
        if got > 0 {
            note(rung, got);
            left = left.saturating_sub(got);
        }
    }
}

/// One frame's pass, from the presenting thread's per-frame look
/// (`crate::cardmem::look`): samples the commit at most every [`TICK`], and
/// where it is over [`target_bytes`], runs the ladder (at most every
/// [`HELD`]). Idle, this is one throttled sample and one comparison.
pub(crate) fn tick() {
    let over = {
        let mut s = state();
        if s.seen.is_some_and(|t| t.elapsed() < TICK) {
            return;
        }
        s.seen = Some(Instant::now());
        let commit = crate::host::private_bytes();
        s.peak = s.peak.max(commit);
        s.sum = s.sum.saturating_add(commit);
        s.samples += 1;
        if s.shed_at.is_some_and(|t| t.elapsed() < HELD) {
            0
        } else {
            commit.saturating_sub(target_bytes(ceiling()))
        }
    };
    if over > 0 {
        state().shed_at = Some(Instant::now());
        sheds(over);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;

    #[test]
    fn budget_scales_with_host_memory() {
        // 10.5 GiB on a 16 GiB host.
        assert_eq!(ceiling_from(16 * GIB, None), 10 * GIB + 512 * MIB);
        // A 12 GiB-class host gets a strictly tighter budget.
        let tight = ceiling_from(12 * GIB, None);
        assert!(tight < 10 * GIB + 512 * MIB);
        // Monotonic (non-strict: the most-clamp flattens large hosts).
        let mut last = 0;
        for gib in 8..=32 {
            let c = ceiling_from(gib * GIB, None);
            assert!(c >= last, "{gib} GiB host gave {c} after {last}");
            last = c;
        }
        // The launch's override wins, clamped at both ends.
        assert_eq!(ceiling_from(16 * GIB, Some(8192)), 8192 * MIB);
        assert_eq!(ceiling_from(16 * GIB, Some(99_999)), CEILING_MIB_MOST << 20);
        assert_eq!(ceiling_from(16 * GIB, Some(1)), CEILING_MIB_LEAST << 20);
    }

    #[test]
    fn ladder_order_is_deterministic() {
        // Fake sources on all five rungs, each able to give up 100 MiB.
        let available = [100 * MIB; RUNGS.len()];
        let first = shed_plan(250 * MIB, available);
        let second = shed_plan(250 * MIB, available);
        // Rung order is the ladder's fixed order, codes stable, and the
        // event logs byte-for-byte identical across the two runs.
        assert_eq!(first, second);
        let log = |plan: &[(usize, u64)]| {
            plan.iter()
                .map(|&(i, b)| format!("{}|{b}", RUNGS[i].code()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(log(&first), log(&second));
        assert_eq!(first, vec![(0, 100 * MIB), (1, 100 * MIB), (2, 50 * MIB)]);
        // The reclaimed bytes sum to the requested delta.
        assert_eq!(first.iter().map(|&(_, b)| b).sum::<u64>(), 250 * MIB);
        // A later rung is only reached when the earlier ones are spent.
        let only_late = shed_plan(120 * MIB, [10 * MIB, 0, 0, 50 * MIB, 200 * MIB]);
        assert_eq!(only_late, vec![(0, 10 * MIB), (3, 50 * MIB), (4, 60 * MIB)]);
    }

    #[test]
    fn shed_is_idempotent() {
        // Repeated sheds with nothing reclaimable are no-ops: no events.
        let none = [0u64; RUNGS.len()];
        for _ in 0..3 {
            assert!(shed_plan(512 * MIB, none).is_empty());
            assert!(shed_plan(0, none).is_empty());
        }
        // Once a rung has given everything it had, its second plan takes
        // nothing more (no double-shed of the same bytes).
        let mut available = [100 * MIB, 0, 0, 0, 0];
        let first = shed_plan(100 * MIB, available);
        assert_eq!(first, vec![(0, 100 * MIB)]);
        available[0] = 0;
        assert!(shed_plan(100 * MIB, available).is_empty());
        // A source a descriptor still names reports nothing: the rung is
        // skipped and nothing referenced is dropped.
        let referenced = [0, 50 * MIB, 0, 0, 0];
        let plan = shed_plan(10 * MIB, referenced);
        assert_eq!(plan, vec![(1, 10 * MIB)]);
        assert!(!plan.iter().any(|&(i, _)| i == 0));
    }
}

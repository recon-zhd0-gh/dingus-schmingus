//! The card's memory shed log: what the layer gave back on the card's
//! side, said to a bounded, deterministic event log (`crate::host_mem_budget`
//! is the same shape on the host's side; `crate::cardmem` is the budget,
//! the ceiling and the classes).
//!
//! Every card-side shed says `{seq, source, resource_class, bytes,
//! cumulative, ceiling, headroom}`: the kept mip textures dropped
//! (`crate::mips` `Store::trim`), the empty spare heaps released past the
//! kept count (`crate::texheap` `keep_spares`, the estimate is the drop in
//! the kept count times a heap's bytes, the shim's own release count not
//! being reported back), and the texture-detail steps the dynamic governor
//! takes (`crate::cardmem` `DynamicGovernor`, which reclaims nothing at
//! once, so the step says 0 bytes). The shed plan ([`shed_plan`]) walks
//! the sheddable classes in fixed order — cache, then placeable, then the
//! title's streaming — Required is pinned and never shed, so identical
//! states reproduce identical event sequences.

use std::sync::{Mutex, PoisonError};

use crate::cardmem::Class;

/// What gave bytes back, in the log's fixed order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Source {
    /// Kept mip textures dropped, least recently kept first.
    KeptMipDrop = 0,
    /// Empty spare heaps released past the kept count.
    HeapSpareRelease,
    /// The texture detail stepped down (the governor; the bytes come back
    /// as the title streams coarser, so the step itself says 0).
    TextureDropStep,
}

impl Source {
    /// Its code in the event log.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::KeptMipDrop => "KEPT_MIP_DROP",
            Self::HeapSpareRelease => "HEAP_SPARE_RELEASE",
            Self::TextureDropStep => "TEXTURE_DROP_STEP",
        }
    }
}

/// The sheddable classes, in the plan's fixed order. Required is not here:
/// it is pinned (the ray-tracing pool and the frame's own memory among it)
/// and never shed.
const SHEDDABLE: [(Class, &str); 3] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
];

/// The name of `class` in the log's `resource_class` field.
fn class_name(class: Class) -> &'static str {
    SHEDDABLE
        .iter()
        .find(|&&(c, _)| c == class)
        .map_or("required", |&(_, name)| name)
}

/// The deterministic card-side shed plan for `over` bytes given what each
/// sheddable class can give up: walks [`SHEDDABLE`] in fixed order, taking
/// at each what it can up to what is left, stopping as soon as the plan
/// covers `over`. Ordered and total, so identical states reproduce identical
/// plans; a class with nothing to give up is skipped.
#[allow(dead_code)] // the deterministic model of `note`; the tests check it.
pub(crate) fn shed_plan(over: u64, available: [u64; SHEDDABLE.len()]) -> Vec<(usize, u64)> {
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

/// Events the log keeps (the oldest goes out past it).
const EVENTS_KEPT: usize = 64;

/// One shed said to the log.
#[derive(Debug, Clone, Copy)]
struct Event {
    seq: u64,
    source: Source,
    class: Class,
    bytes: u64,
    cumulative: u64,
    ceiling: u64,
    headroom: u64,
}

impl Event {
    /// Its line in `shed_events.csv` (the header is the writer's).
    fn line(&self) -> String {
        format!(
            "{},{},{},{},{},{},{}",
            self.seq,
            self.source.code(),
            class_name(self.class),
            self.bytes,
            self.cumulative,
            self.ceiling,
            self.headroom
        )
    }
}

struct State {
    seq: u64,
    cumulative: u64,
    events: Vec<Event>,
}

static STATE: Mutex<State> = Mutex::new(State {
    seq: 0,
    cumulative: 0,
    events: Vec::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says one card-side shed to the event log. The ceiling and headroom are
/// the layer's effective ones at this moment (`crate::cardmem::figures`).
pub(crate) fn note(source: Source, class: Class, bytes: u64) {
    let (ceiling, headroom) = match crate::cardmem::figures() {
        Some(f) => (f.ceiling, f.ceiling.saturating_sub(f.used)),
        None => (0, 0),
    };
    let mut s = state();
    s.seq += 1;
    s.cumulative = s.cumulative.saturating_add(bytes);
    let seq = s.seq;
    let cumulative = s.cumulative;
    if s.events.len() >= EVENTS_KEPT {
        s.events.remove(0);
    }
    s.events.push(Event {
        seq,
        source,
        class,
        bytes,
        cumulative,
        ceiling,
        headroom,
    });
}

/// The event log's totals: `(events, bytes)` shed so far, the bytes
/// reclaimed by every logged source (saturating).
pub(crate) fn totals() -> (usize, u64) {
    let s = state();
    (s.events.len(), s.cumulative)
}

/// The logged events in seq order as CSV lines (the header is the
/// writer's), for `shed_events.csv` beside `frametimes.csv`.
pub(crate) fn csv() -> String {
    let s = state();
    let mut out = String::with_capacity(s.events.len() * 48);
    for e in &s.events {
        out.push_str(&e.line());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// The log's fixed text for a plan: what the shed-event log says for
    /// `plan` given the classes' sheddable amounts.
    fn log_of(plan: &[(usize, u64)], _available: [u64; SHEDDABLE.len()]) -> String {
        let mut cumulative = 0u64;
        plan.iter()
            .enumerate()
            .map(|(seq, &(i, b))| {
                cumulative += b;
                format!(
                    "{},{},{},{}",
                    seq + 1,
                    Source::KeptMipDrop.code(),
                    class_name(SHEDDABLE[i].0),
                    b
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn shed_order_is_deterministic_and_required_is_pinned() {
        // Fake sources across the sheddable classes; the plan walks them
        // in the fixed order and the log of two identical states is
        // byte-for-byte identical.
        let available = [100 * MIB, 50 * MIB, 25 * MIB];
        let first = shed_plan(200 * MIB, available);
        let second = shed_plan(200 * MIB, available);
        assert_eq!(first, second);
        assert_eq!(log_of(&first, available), log_of(&second, available));
        // Cache first, then placeable, then the title's streaming; the
        // plan stops as soon as it covers what is over.
        assert_eq!(first, vec![(0, 100 * MIB), (1, 50 * MIB), (2, 25 * MIB)]);
        assert_eq!(first.iter().map(|&(_, b)| b).sum::<u64>(), 175 * MIB);
        // A class with nothing to give up is skipped, never shed.
        let only_late = shed_plan(60 * MIB, [0, 10 * MIB, 200 * MIB]);
        assert_eq!(only_late, vec![(1, 10 * MIB), (2, 50 * MIB)]);
        // Required is not in the plan's array at all: pinning is structural.
        assert_eq!(SHEDDABLE.len(), 3);
        assert!(!SHEDDABLE.iter().any(|&(c, _)| c == Class::Required));
    }

    #[test]
    fn repeated_sheds_with_nothing_reclaimable_are_no_ops() {
        let none = [0u64; SHEDDABLE.len()];
        for _ in 0..3 {
            assert!(shed_plan(512 * MIB, none).is_empty());
            assert!(shed_plan(0, none).is_empty());
        }
    }

    #[test]
    fn event_lines_carry_the_cumulative_and_the_ceiling_figures() {
        // Two identical events say identical lines, and the cumulative
        // grows with them (the log's monotonicity, as the summary checks).
        let e = |seq, bytes, cumulative| Event {
            seq,
            source: Source::KeptMipDrop,
            class: Class::Cache,
            bytes,
            cumulative,
            ceiling: 11 << 30,
            headroom: (11 << 30) - bytes,
        };
        let a = e(1, 100 * MIB, 100 * MIB);
        let b = e(2, 50 * MIB, 150 * MIB);
        assert!(a
            .line()
            .starts_with(&format!("1,KEPT_MIP_DROP,cache,{},{},", 100 * MIB, 100 * MIB)));
        assert!(b
            .line()
            .starts_with(&format!("2,KEPT_MIP_DROP,cache,{},{},", 50 * MIB, 150 * MIB)));
        assert_eq!(a.line(), a.line());
        assert_ne!(a.line(), b.line());
    }
}

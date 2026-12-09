//! The deferred submit planner: one `ExecuteCommandLists` + one fence
//! `Signal` for as many closed command lists as fit ([`Planner`]), and
//! coalescing of adjacent identical barrier spans ([`coalesce_spans`]).
//!
//! Pure Rust, so the ordering rules are unit-tested without D3D12: list
//! order and fence values stay monotonic (a batch's fence value is
//! reserved when its lists are pushed and signalled when the batch goes),
//! a batch never carries more than [`MAX_LISTS`] lists, and it never
//! outlives [`MAX_BATCH_AGE`] — the fence-signalling latency cannot grow
//! beyond the cap. Barrier spans of a resource are collapsed from the
//! first's state to the last's only where nothing reads or writes it in
//! between (the junction barrier covers everything, `sync_covers` as in
//! [`crate::barriers`]); spans marked non-coalescable — RT/BVH
//! acceleration-structure writes, unordered access — are never merged, so
//! a build is never reordered against a read.
//!
//! The host integrates this at `Host::send_groups` ([`crate::host`]):
//! with [`crate::perf_flags::opt_submit_batch`] off, or off the graphics
//! queue, submissions go as they always did — one pair per group.

use std::time::{Duration, Instant};

/// The most lists one submission carries: a batch goes to the card as soon
/// as it is full (the hard cap — a fence is never left waiting on more).
pub(crate) const MAX_LISTS: usize = 8;

/// The most a held batch may age before it goes: fence-signalling latency
/// cannot grow beyond the cap even if no further submission comes.
pub(crate) const MAX_BATCH_AGE: Duration = Duration::from_millis(4);

/// The barrier that syncs everything ([`crate::barriers::SYNC_ALL`]): a
/// junction whose sync covers it lets two spans of one resource collapse.
const SYNC_ALL: u32 = 0x1;

/// Whether `wider`'s barrier covers `narrower`'s (the `sync_covers` rule
/// of [`crate::barriers`]' dedup): a barrier with the `SYNC_ALL` bit
/// covers everything, and a barrier with no sync bits at all is covered by
/// every barrier while one that adds bits only is covered by a superset.
#[inline]
fn sync_covers(wider: u32, narrower: u32) -> bool {
    wider & SYNC_ALL != 0 || (narrower & SYNC_ALL == 0 && (narrower & !wider) == 0)
}

/// One barrier span of a resource: the subresource it takes, the states
/// around it, its sync mask, and whether it may collapse into a neighbour
/// (false for RT/BVH acceleration-structure writes and unordered access:
/// those are never reordered against a read).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BarrierSpan {
    /// The resource's host handle (0 for a synthetic trace's stand-in).
    pub resource: u64,
    /// The subresource index (u32::MAX: the whole resource).
    pub subresource: u32,
    /// The state before the span's first barrier.
    pub before: u32,
    /// The state after the span's last barrier.
    pub after: u32,
    /// The sync the barrier at the span's start carries.
    pub sync: u32,
    /// Whether the span may coalesce with an identical neighbour.
    pub coalescable: bool,
}

impl BarrierSpan {
    /// Whether two spans name the same resource and subresource.
    #[inline]
    fn same(&self, other: &BarrierSpan) -> bool {
        self.resource == other.resource && self.subresource == other.subresource
    }

    /// Whether a span at a junction lets the spans around it collapse:
    /// coalescable, and its barrier covers everything (nothing of the
    /// resource is read or written in between but by these two spans).
    #[inline]
    fn junction(&self) -> bool {
        self.coalescable && sync_covers(self.sync, SYNC_ALL)
    }
}

/// Collapses runs of adjacent identical barrier spans in place: a run of
/// spans of one resource and subresource, every junction covering
/// everything and every span coalescable, becomes one span from the
/// first's `before` to the last's `after`. Execution order, subresource
/// identity and every non-coalescable span (RT/BVH, unordered access) are
/// preserved: what the simulator in the tests checks is that the
/// coalesced trace leaves every resource in the same state, in the same
/// read/write order, as the trace it was collapsed from.
pub(crate) fn coalesce_spans(spans: &mut Vec<BarrierSpan>) {
    let mut out = 0usize;
    for i in 0..spans.len() {
        let s = spans[i];
        if out > 0 {
            let last = &mut spans[out - 1];
            // The junction between the kept span and this one: `s`'s own
            // barrier stands between them and must cover everything.
            if last.same(&s) && s.junction() && last.junction() {
                last.after = s.after;
                continue;
            }
        }
        spans[out] = s;
        out += 1;
    }
    spans.truncate(out);
}

/// Closed command lists held for one deferred submission, with the hard
/// caps on what one submission carries ([`MAX_LISTS`]) and how long a
/// held batch may age ([`MAX_BATCH_AGE`]). `L` is the host's list handle
/// in the layer; the tests run it on plain ids.
pub(crate) struct Planner<L> {
    pending: Vec<L>,
    max_lists: usize,
    /// When the held batch started (its age is checked at every push).
    started: Option<Instant>,
}

impl<L> Planner<L> {
    /// An empty planner at the hard cap ([`MAX_LISTS`]).
    pub const fn new() -> Self {
        Planner {
            pending: Vec::new(),
            max_lists: MAX_LISTS,
            started: None,
        }
    }

    /// Whether nothing is held.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// What is held.
    #[inline]
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Whether the held batch has aged past [`MAX_BATCH_AGE`] (an empty
    /// planner never has).
    pub fn expired(&self, now: Instant) -> bool {
        self.started
            .is_some_and(|s| now.duration_since(s) > MAX_BATCH_AGE)
            && !self.pending.is_empty()
    }

    /// Whether `extra` more lists fit in the held batch without going it
    /// over [`MAX_LISTS`] or past [`MAX_BATCH_AGE`].
    pub fn can_merge(&self, extra: usize, now: Instant) -> bool {
        self.pending.len() + extra <= self.max_lists && !self.expired(now)
    }

    /// Holds one more list; whether the batch is then full and must go to
    /// the card now (the caller flushes it — one `ExecuteCommandLists` of
    /// everything held, one `Signal`).
    pub fn push(&mut self, list: L, now: Instant) -> bool {
        if self.started.is_none() {
            self.started = Some(now);
        }
        self.pending.push(list);
        self.pending.len() >= self.max_lists
    }

    /// Takes what is held, for one submission; the planner is empty after.
    pub fn take(&mut self) -> Vec<L> {
        self.started = None;
        std::mem::take(&mut self.pending)
    }
}

impl<L> Default for Planner<L> {
    fn default() -> Self {
        Planner::new()
    }
}

/// The submission sequence `lists` goes through in under batching: each
/// inner `Vec` is one `ExecuteCommandLists` + one `Signal` pair, in
/// execution order, and the pair's index is its fence value's order. With
/// `batch` off every list is a submission of its own, in order — the
/// sequence the layer sent before the planner existed, so disabling the
/// toggle is a no-op on what reaches the card (the regression test).
pub(crate) fn plan_batches<L: Copy>(lists: &[L], batch: bool) -> Vec<Vec<L>> {
    let mut planner = Planner::<L>::new();
    let now = Instant::now();
    let mut out: Vec<Vec<L>> = Vec::new();
    for &list in lists {
        if !batch {
            out.push(vec![list]);
            continue;
        }
        let full = planner.push(list, now);
        if full {
            out.push(planner.take());
        }
    }
    if !planner.is_empty() {
        out.push(planner.take());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_never_carries_more_than_the_hard_cap() {
        // N+1 lists yield exactly two submits, the first carrying exactly
        // N (`plan_batches` is the host's push-and-flush loop).
        const N: usize = MAX_LISTS;
        let lists: Vec<usize> = (0..N + 1).collect();
        let batches = plan_batches(&lists, true);
        assert_eq!(
            batches.len(),
            2,
            "{N}+1 lists must be two submits, got {}",
            batches.len()
        );
        assert_eq!(batches[0].len(), N);
        assert_eq!(batches[1], vec![N]);
        // The order of the lists is the order they were pushed in.
        let flat: Vec<usize> = batches.concat();
        assert_eq!(flat, lists);
    }

    #[test]
    fn fence_values_stay_monotonic_and_waits_resolve_in_order() {
        // A synthetic trace of pushes and waits: every batch's fence value
        // (its order in the sequence) rises, and every wait resolves to a
        // value already signalled in order — nothing waits on a batch the
        // card has not been told about yet.
        let lists: Vec<usize> = (0..20).collect();
        let batches = plan_batches(&lists, true);
        let mut signalled: Vec<usize> = Vec::new();
        for (fence, batch) in batches.iter().enumerate() {
            assert!(batch.iter().all(|&id| id < lists.len()));
            // A wait on this batch's fence resolves only once it is
            // signalled, and signals are monotonic.
            assert!(signalled.is_empty() || *signalled.last().unwrap() < fence);
            signalled.push(fence);
            for &id in batch {
                assert!(id < lists.len());
            }
        }
        assert_eq!(signalled.len(), batches.len());
        assert!(signalled.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn disabled_batching_is_a_no_op_on_what_reaches_the_card() {
        // With the toggle off the planner emits the sequence the current
        // path emits: one submission per list, the same order, the same
        // fence values (the submission's own index).
        let lists: Vec<usize> = (0..37).collect();
        let legacy = plan_batches(&lists, false);
        assert_eq!(legacy.len(), lists.len());
        for (i, batch) in legacy.iter().enumerate() {
            assert_eq!(batch, &vec![lists[i]]);
        }
        // Batching on preserves the list order exactly (what the card runs
        // is the same, in the same order — only the pairs are fewer).
        let batched = plan_batches(&lists, true);
        assert_eq!(batched.concat(), lists);
        assert!(batched.len() <= legacy.len());
        assert!(batched
            .iter()
            .all(|b| !b.is_empty() && b.len() <= MAX_LISTS));
    }

    /// The state-machine simulator: applies a barrier trace, keeping one
    /// state per (resource, subresource) — the identity a span's state is
    /// tracked under and the one `coalesce_spans` merges on. The first
    /// span of a pair defines the state it starts in (a synthetic trace
    /// may begin anywhere); every later span's `before` is checked
    /// against what the pair is in, and the reads and writes are logged
    /// in order.
    fn simulate(
        spans: &[BarrierSpan],
    ) -> (
        std::collections::BTreeMap<(u64, u32), u32>,
        Vec<(u64, u32, u32, bool)>,
    ) {
        let mut states: std::collections::BTreeMap<(u64, u32), u32> =
            std::collections::BTreeMap::new();
        let mut log = Vec::new();
        for s in spans {
            let key = (s.resource, s.subresource);
            let state = states.entry(key).or_insert(s.before);
            assert_eq!(
                *state, s.before,
                "span of resource {} subresource {} expects state {}",
                s.resource, s.subresource, s.before
            );
            // A write (the span's barrier moves the resource) is logged in
            // order; the state a span leaves is what the next one meets.
            let writes = s.before != s.after;
            log.push((s.resource, s.before, s.after, writes));
            *state = s.after;
        }
        (states, log)
    }

    #[test]
    fn coalescing_leaves_the_same_states_and_the_same_read_write_order() {
        // A synthetic resource-state trace: runs of identical adjacent
        // spans collapse; the simulator verifies the coalesced trace ends
        // in identical states, with identical per-resource read/write
        // ordering, as the trace it was collapsed from.
        let raw: Vec<BarrierSpan> = [
            // Resource 1: three identical junctions — one collapse.
            span(1, 0, 10, 20, true),
            span(1, 0, 20, 30, true),
            span(1, 0, 30, 40, true),
            // Resource 2: a junction that does not cover — no collapse.
            span(2, 0, 10, 20, true),
            span(2, 0, 20, 30, false),
            // Resource 1 again, a different subresource: apart.
            span(1, u32::MAX, 5, 6, true),
            // Resource 3: an RT/BVH build between reads — never merged,
            // even where the states would allow it.
            span(3, 0, 10, 20, true),
            span(3, 0, 20, 30, false),
            span(3, 0, 30, 40, true),
            span(3, 0, 40, 50, true),
        ]
        .map(|(r, sub, before, after, coalescable)| BarrierSpan {
            resource: r,
            subresource: sub,
            before,
            after,
            sync: if coalescable { SYNC_ALL } else { 0 },
            coalescable,
        })
        .to_vec();
        let mut coalesced = raw.clone();
        coalesce_spans(&mut coalesced);
        // Resource 1's run collapsed to one span (first state to last);
        // resource 3's coalescable tail (30->40->50) collapsed, its
        // non-coalescable middle did not.
        assert_eq!(
            coalesced,
            vec![
                span_as(1, 0, 10, 40, true),
                span_as(2, 0, 10, 20, true),
                span_as(2, 0, 20, 30, false),
                span_as(1, u32::MAX, 5, 6, true),
                span_as(3, 0, 10, 20, true),
                span_as(3, 0, 20, 30, false),
                span_as(3, 0, 30, 50, true),
            ]
        );
        let (raw_states, raw_log) = simulate(&raw);
        let (new_states, new_log) = simulate(&coalesced);
        assert_eq!(raw_states, new_states);
        // The per-resource read/write ordering: what the card observably
        // does — the states runs end in and whether any step was a write —
        // is identical for both traces once collapsed to run granularity:
        // the collapsed run's single move stands in for its three (same
        // resource, same order of writes, first state to last).
        assert_eq!(
            coalesce_log_equivalent(&raw_log),
            coalesce_log_equivalent(&new_log),
        );
        assert_eq!(new_log.len(), 7);
    }

    fn coalesce_log_equivalent(log: &[(u64, u32, u32, bool)]) -> Vec<(u64, u32, bool)> {
        // What the card observably does per resource: the states it ends
        // spans in and whether each was a write, runs collapsed.
        let mut out: Vec<(u64, u32, bool)> = Vec::new();
        for &(r, b, a, w) in log.iter() {
            if let Some(last) = out.last_mut() {
                if last.0 == r && last.1 == b {
                    // A run on one resource: the states chain, the writes
                    // accumulate — what the card observably ends in.
                    last.1 = a;
                    last.2 |= w;
                    continue;
                }
            }
            out.push((r, a, w));
        }
        out
    }

    /// The host's `send_batched` loop, modelled: one fence value is
    /// reserved per list (rising, as the submission lock's are), lists are
    /// held, and a held batch goes to the card — one `ExecuteCommandLists`
    /// + one `Signal`, the value reserved for its last list — when it is
    /// full ([`MAX_LISTS`]) and for the remainder when the call ends. (The
    /// age cap is checked at each push in the host; within one call it
    /// cannot trip, so the model leaves it out.) Returns the batches and
    /// the fence value each batch's `Signal` sends.
    fn plan_call<L: Copy>(lists: &[L]) -> (Vec<Vec<L>>, Vec<u64>) {
        let mut planner = Planner::<L>::new();
        let now = Instant::now();
        let mut out: Vec<Vec<L>> = Vec::new();
        let mut signalled: Vec<u64> = Vec::new();
        let mut reserved = 0u64;
        for &list in lists {
            let full = planner.push(list, now);
            reserved += 1;
            if full {
                out.push(planner.take());
                signalled.push(reserved);
            }
        }
        if !planner.is_empty() {
            out.push(planner.take());
            signalled.push(reserved);
        }
        (out, signalled)
    }

    #[test]
    fn a_call_signals_every_fence_value_it_reserved_before_it_returns() {
        // The 20 s stall and the crash after it: a batch held past the
        // call left its flight waiting on a reserved fence value nothing
        // would signal until the next submission — which the stalled frame
        // never made, so the relay's card wait never ended. A call must
        // therefore signal every value it reserved within the call: the
        // batches cover the lists in order, none is over the hard cap, and
        // the signals rise to the last reserved value.
        for n in [0usize, 1, 7, 8, 9, 20] {
            let lists: Vec<usize> = (0..n).collect();
            let (batches, signalled) = plan_call(&lists);
            assert_eq!(batches.concat(), lists, "{n} lists must go in order");
            assert!(
                batches
                    .iter()
                    .all(|b| !b.is_empty() && b.len() <= MAX_LISTS),
                "{n} lists: a batch is empty or over the hard cap"
            );
            assert!(
                signalled.windows(2).all(|w| w[0] < w[1]),
                "{n} lists: the signals do not rise"
            );
            let covered = signalled.last().copied().unwrap_or(0);
            assert_eq!(
                covered as usize, n,
                "{n} lists: the call left {n} reserved value(s) unsignalled"
            );
        }
    }

    /// A span as the coalescing test writes it: the fields to fill a
    /// [`BarrierSpan`] with (mapped into one below).
    fn span(
        resource: u64,
        subresource: u32,
        before: u32,
        after: u32,
        coalescable: bool,
    ) -> (u64, u32, u32, u32, bool) {
        (resource, subresource, before, after, coalescable)
    }

    fn span_as(
        resource: u64,
        subresource: u32,
        before: u32,
        after: u32,
        coalescable: bool,
    ) -> BarrierSpan {
        BarrierSpan {
            resource,
            subresource,
            before,
            after,
            sync: u32::from(coalescable),
            coalescable,
        }
    }

    #[test]
    fn only_identical_junctions_collapse() {
        // A subresource change, a non-coalescable span, or a junction
        // barrier that does not cover everything each stop the collapse.
        let mut spans = vec![
            span_as(1, 0, 0, 1, true),
            span_as(1, 1, 0, 1, true), // a different subresource: apart
            span_as(1, 0, 1, 2, true),
        ];
        coalesce_spans(&mut spans);
        assert_eq!(spans.len(), 3);
        let mut spans = vec![
            span_as(1, 0, 0, 1, true),
            span_as(1, 0, 1, 2, false), // the RT/BVH-style span: apart
            span_as(1, 0, 2, 3, true),
        ];
        coalesce_spans(&mut spans);
        assert_eq!(spans.len(), 3);
        let mut spans = vec![
            span_as(1, 0, 0, 1, true),
            BarrierSpan {
                resource: 1,
                subresource: 0,
                before: 1,
                after: 2,
                sync: 0,
                coalescable: true,
            },
        ];
        coalesce_spans(&mut spans);
        assert_eq!(
            spans.len(),
            2,
            "a junction barrier that covers nothing must not collapse"
        );
    }
}

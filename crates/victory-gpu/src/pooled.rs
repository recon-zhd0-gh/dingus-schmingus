//! Small host buffers placed in pooled heaps ([`buffer_pool_on`], on unless
//! `VICTORY_BUFFER_POOL=0`): shared buffers of up to [`shared_cap`] in 16 MiB heaps of
//! the PC's memory and card buffers of up to [`card_cap`] in 4 MiB heaps of the card's,
//! both sub-allocated in recyclable blocks: a slot is given back when its buffer's last
//! reference goes and used again after a rest ([`REST_MS`]), and empty blocks past the
//! spare cap are trimmed, the card's at once when the card's memory runs tight.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};
const SLOT: u64 = crate::ahead::SIZE;
const SHARED_SLOTS: usize = 256;
const SHARED_BLOCK: u64 = (SHARED_SLOTS as u64) * SLOT; // 16 MiB
const CARD_SLOTS: usize = 64;
const CARD_BLOCK: u64 = (CARD_SLOTS as u64) * SLOT; // 4 MiB
const SHARED_CAP_DEFAULT_MB: u64 = 4; // 64 slots
const CARD_CAP_DEFAULT_MB: u64 = 1; // 16 slots
const REST_MS: u64 = 2500;
const SHARED_SPARES_NORMAL: usize = 2;
const CARD_SPARES_NORMAL: usize = 2;

/// On unless the switch says `0`.
fn parse_buffer_pool(raw: Option<&str>) -> bool {
    !raw.is_some_and(|v| v.trim() == "0")
}

/// A cap in MiB from the environment, defaulted and clamped to the block's own size.
fn parse_cap_mb(raw: Option<&str>, default_mb: u64, max_mb: u64) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default_mb)
        .clamp(1, max_mb)
}

fn shared_cap() -> u64 {
    static CAP: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        parse_cap_mb(
            std::env::var("VICTORY_BUFFER_POOL_MAX_SHARED_MB").ok().as_deref(),
            SHARED_CAP_DEFAULT_MB,
            SHARED_BLOCK >> 20,
        ) << 20
    })
}

fn card_cap() -> u64 {
    static CAP: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        parse_cap_mb(
            std::env::var("VICTORY_BUFFER_POOL_MAX_CARD_MB").ok().as_deref(),
            CARD_CAP_DEFAULT_MB,
            CARD_BLOCK >> 20,
        ) << 20
    })
}

/// Whether the host's shared and card buffers up to [`shared_cap`] and [`card_cap`] are
/// placed in pooled 16 MiB / 4 MiB heaps (`VICTORY_BUFFER_POOL=0`: off, a committed
/// resource each, as before). Each committed buffer costs its own creation, residency
/// call and wait; placed in a heap made once, a buffer costs a placement. After MiniVI
/// c15df49b (Androtim, #289), whose figure was the submitting thread's preparing from 38.4
/// to 25.8 ms a frame, with video memory creeping on a 6 GB card (card blocks go back
/// when empty past the spare cap, at once under memory pressure).
fn buffer_pool_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse_buffer_pool(std::env::var("VICTORY_BUFFER_POOL").ok().as_deref()))
}

fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// The words and masks covering slots `first..first + count` of a block of `width`
/// slots, clamped to the block; the shifts are checked, so no width can panic a debug
/// build at a shift edge.
fn slot_range_mask(first: u16, count: u16, width: usize, mut f: impl FnMut(usize, u64)) {
    let start = usize::from(first).min(width);
    let end = start.saturating_add(usize::from(count)).min(width);
    if start >= end {
        return;
    }
    let first_word = start / 64;
    let last_word = (end - 1) / 64;
    for w in first_word..=last_word {
        let lo = if w == first_word { start & 63 } else { 0 };
        let hi = if w == last_word && (end & 63) != 0 { end & 63 } else { 64 };
        let low = u64::MAX.checked_shl(lo as u32).unwrap_or(0);
        let high = u64::MAX.checked_shr((64 - hi) as u32).unwrap_or(0);
        f(w, low & high);
    }
}

/// The first slot of a contiguous run of `slots` free slots in `taken` (bit set =
/// taken), or `None` when no run fits. First fit: the lowest run wins, and a run may
/// span word boundaries.
fn find_free_slots(taken: &[u64], slots: u16) -> Option<u16> {
    let n = usize::from(slots);
    if n == 0 || n > taken.len() * 64 {
        return None;
    }
    let mut run = 0usize; // free slots ending at the current word's first slot
    let mut run_start = 0usize;
    for (w, &word) in taken.iter().enumerate() {
        let base = w * 64;
        if word == 0 {
            if run == 0 {
                run_start = base;
            }
            run += 64;
            if run >= n {
                return Some(run_start as u16);
            }
        } else if word == u64::MAX {
            run = 0;
        } else {
            let tz = word.trailing_zeros() as usize;
            if run + tz >= n {
                return Some((base - run) as u16);
            }
            // The word's head-free slots join the run above, so the scan below starts
            // past them; `tz < 64` since the word is not zero.
            let mut free = !word & !((1u64 << tz) - 1);
            while free != 0 {
                let bit = free.trailing_zeros() as usize;
                let len = (!(free >> bit)).trailing_zeros() as usize;
                if len >= n {
                    return Some((base + bit) as u16);
                }
                let next = bit + len;
                if next >= 64 {
                    break;
                }
                free &= !0u64 << next;
            }
            run = word.leading_zeros() as usize;
            run_start = base + 64 - run;
        }
    }
    None
}

struct SharedBlock {
    id: u64,
    heap: Option<ID3D12Heap>,
    slots: usize,
    taken: [u64; 4],
    ever_used: [u64; 4],
    live: u16,
    resting: VecDeque<(u64, u16, u16)>,
}

// SAFETY: `ID3D12Heap` is free-threaded and only mutated under its pool's mutex.
unsafe impl Send for SharedBlock {}

impl SharedBlock {
    fn new(id: u64, heap: Option<ID3D12Heap>, slots: usize) -> Self {
        Self {
            id,
            heap,
            slots,
            taken: [0; 4],
            ever_used: [0; 4],
            live: 0,
            resting: VecDeque::new(),
        }
    }

    /// The taken-mask words covering the block's slots.
    fn words(&self) -> &[u64] {
        &self.taken[..self.slots.div_ceil(64)]
    }

    fn mark(words: &mut [u64; 4], width: usize, first: u16, count: u16, set: bool) {
        slot_range_mask(first, count, width, |w, mask| {
            if set {
                words[w] |= mask;
            } else {
                words[w] &= !mask;
            }
        });
    }

    fn any(words: &[u64; 4], width: usize, first: u16, count: u16) -> bool {
        let mut hit = false;
        slot_range_mask(first, count, width, |w, mask| hit |= (words[w] & mask) != 0);
        hit
    }

    fn alloc_slots(&mut self, slots: u16) -> Option<(u16, bool)> {
        let first = find_free_slots(self.words(), slots)?;
        Self::mark(&mut self.taken, self.slots, first, slots, true);
        let needs_zero = Self::any(&self.ever_used, self.slots, first, slots);
        Self::mark(&mut self.ever_used, self.slots, first, slots, true);
        self.live += 1;
        Some((first, needs_zero))
    }

    fn retire_rested(&mut self, now_ms: u64) {
        while let Some(&(freed_ms, first, count)) = self.resting.front() {
            if now_ms.saturating_sub(freed_ms) < REST_MS {
                break;
            }
            self.resting.pop_front();
            Self::mark(&mut self.taken, self.slots, first, count, false);
        }
    }

    fn give(&mut self, first: u16, count: u16, now_ms: u64) {
        self.live = self.live.saturating_sub(1);
        self.resting.push_back((now_ms, first, count));
    }

    fn cancel(&mut self, first: u16, count: u16) {
        self.live = self.live.saturating_sub(1);
        Self::mark(&mut self.taken, self.slots, first, count, false);
    }

    fn is_empty(&self) -> bool {
        self.live == 0 && self.resting.is_empty()
    }
}

struct SharedPool {
    next_id: u64,
    slots: usize,
    blocks: Vec<SharedBlock>,
}

impl SharedPool {
    const fn new(slots: usize) -> Self {
        Self {
            next_id: 1,
            slots,
            blocks: Vec::new(),
        }
    }

    fn take(&mut self, slots: u16, now_ms: u64) -> Option<(u64, u16, ID3D12Heap, bool)> {
        // Retire rested slots and prefer non-empty blocks so truly idle heaps can drain and be trimmed.
        for block in &mut self.blocks {
            block.retire_rested(now_ms);
        }
        for empty_pass in [false, true] {
            for block in &mut self.blocks {
                if block.is_empty() != empty_pass {
                    continue;
                }
                if let Some((first, needs_zero)) = block.alloc_slots(slots) {
                    let heap = block.heap.clone()?;
                    return Some((block.id, first, heap, needs_zero));
                }
            }
        }
        None
    }

    fn insert(&mut self, heap: ID3D12Heap, slots: u16) -> (u64, u16) {
        let id = self.next_id;
        self.next_id += 1;
        let mut block = SharedBlock::new(id, Some(heap), self.slots);
        let (first, _) = block
            .alloc_slots(slots)
            .expect("fresh block must fit requested slot run");
        self.blocks.push(block);
        (id, first)
    }

    fn give(&mut self, block_id: u64, first: u16, count: u16, now_ms: u64) {
        if let Some(block) = self.blocks.iter_mut().find(|b| b.id == block_id) {
            block.give(first, count, now_ms);
        }
    }

    fn cancel(&mut self, block_id: u64, first: u16, count: u16) {
        if let Some(block) = self.blocks.iter_mut().find(|b| b.id == block_id) {
            block.cancel(first, count);
        }
    }

    fn trim(&mut self, now_ms: u64, max_spares: usize) -> Vec<SharedBlock> {
        let mut empty = 0usize;
        let mut dropped = Vec::new();
        let mut i = 0;
        while i < self.blocks.len() {
            self.blocks[i].retire_rested(now_ms);
            if self.blocks[i].is_empty() {
                if empty >= max_spares {
                    dropped.push(self.blocks.swap_remove(i));
                    continue;
                }
                empty += 1;
            }
            i += 1;
        }
        dropped
    }

    /// The blocks held and the slots resting in them, for the log.
    fn counts(&self) -> (usize, u64) {
        let resting = self
            .blocks
            .iter()
            .map(|b| b.resting.iter().map(|&(_, _, c)| u64::from(c)).sum::<u64>())
            .sum();
        (self.blocks.len(), resting)
    }
}

static SHARED_POOL: Mutex<SharedPool> = Mutex::new(SharedPool::new(SHARED_SLOTS));
static POOL_STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const STAT_SHARED_HEAPS: usize = 0;
const STAT_SHARED_BUFFERS: usize = 1;
const STAT_CARD_HEAPS: usize = 2;
const STAT_CARD_BUFFERS: usize = 3;

#[repr(C)]
struct SharedReclaim {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    block_id: u64,
    first_slot: u16,
    count: u16,
    /// Whether the range belongs to the card pool's blocks rather than the shared's.
    card: bool,
}

struct SharedReclaimMethods([*const (); 3]);
// SAFETY: function pointers only.
unsafe impl Sync for SharedReclaimMethods {}

static SHARED_RECLAIM_METHODS: SharedReclaimMethods = SharedReclaimMethods([
    shared_reclaim_query as *const (),
    shared_reclaim_add_ref as *const (),
    shared_reclaim_release as *const (),
]);

const SHARED_RECLAIM_KEY: GUID = GUID::from_u128(0x8c1e3a42_7d04_4f9b_a12e_94c51b0e3f21);

unsafe extern "system" fn shared_reclaim_query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32 as i32);
    // SAFETY: COM query arguments follow D3D12's `SetPrivateDataInterface` contract.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            shared_reclaim_add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    E_NOINTERFACE
}

unsafe extern "system" fn shared_reclaim_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` stays alive while any COM reference remains.
    unsafe { (*this.cast::<SharedReclaim>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn shared_reclaim_release(this: *mut c_void) -> u32 {
    // SAFETY: last release reclaims the `Box` and returns its range to the pool it
    // came from, `SHARED_POOL` or `CARD_POOL`.
    unsafe {
        let left = (*this.cast::<SharedReclaim>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<SharedReclaim>());
            let pool = if gone.card { &CARD_POOL } else { &SHARED_POOL };
            pool.lock()
                .unwrap_or_else(|e| e.into_inner())
                .give(gone.block_id, gone.first_slot, gone.count, crate::host::now_ms());
        }
        left
    }
}

fn attach_shared_reclaim(buffer: &ID3D12Resource, block_id: u64, first_slot: u16, count: u16, card: bool) {
    let made = Box::into_raw(Box::new(SharedReclaim {
        methods: &SHARED_RECLAIM_METHODS.0,
        references: AtomicU32::new(1),
        block_id,
        first_slot,
        count,
        card,
    }));
    // SAFETY: `made` is a valid `IUnknown` COM object with refcount 1; `object` drops its
    // stack ref while `buffer` keeps one ref on success.
    unsafe {
        let object = IUnknown::from_raw(made.cast());
        if buffer.SetPrivateDataInterface(&SHARED_RECLAIM_KEY, &object).is_err() {
            // Never return the range if the destructor hook failed to attach.
            std::mem::forget(object);
        }
    }
}

fn note_pool_progress() {
    let sb = POOL_STATS[STAT_SHARED_BUFFERS].load(Ordering::Relaxed);
    let cb = POOL_STATS[STAT_CARD_BUFFERS].load(Ordering::Relaxed);
    let total = sb + cb;
    if total == 1 || total.is_multiple_of(2000) {
        let (shared_blocks, shared_resting) = SHARED_POOL.lock().unwrap_or_else(|e| e.into_inner()).counts();
        let (card_blocks, card_resting) = CARD_POOL.lock().unwrap_or_else(|e| e.into_inner()).counts();
        tracing::info!(
            shared_buffers = sb,
            shared_heaps = POOL_STATS[STAT_SHARED_HEAPS].load(Ordering::Relaxed),
            shared_blocks,
            shared_resting,
            card_buffers = cb,
            card_heaps = POOL_STATS[STAT_CARD_HEAPS].load(Ordering::Relaxed),
            card_blocks,
            card_resting,
            "buffer pools served placed resources without per-buffer MakeResident/mapped stalls"
        );
    }
}

/// A slot is given back when its buffer's last reference goes, and used again after
/// [`REST_MS`] by the clock, not by a fence: as everywhere in this layer, a buffer is
/// let go only when no list the card has yet to run holds it (lists keep what they use
/// until their submission has run), so the rest is a margin, not the guarantee.
///
/// Sub-allocates a CPU-visible `WRITE_BACK` `L0` buffer of `size` bytes inside a 16 MiB
/// pooled `ID3D12Heap`, returning `None` to fall back to a committed buffer when outside cap
/// or disabled (`VICTORY_BUFFER_POOL=0`).
pub(crate) fn alloc_pooled_shared(host: &crate::host::Host, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if !buffer_pool_on() || size == 0 || size > shared_cap() {
        return None;
    }
    let slots = size.div_ceil(SLOT) as u16;
    let now_ms = crate::host::now_ms();
    // Empty blocks past the spares go back now and then, and at once under pressure.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    if ASKED.fetch_add(1, Ordering::Relaxed).is_multiple_of(256) {
        trim_pool(&SHARED_POOL, crate::residency::pressured() || crate::residency::critical_commit(), SHARED_SPARES_NORMAL);
    }
    let existing = {
        let mut pool = SHARED_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.take(slots, now_ms)
    };
    let (block_id, first_slot, heap, needs_zero) = match existing {
        Some(found) => found,
        None => {
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: SHARED_BLOCK,
                Properties: D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_CUSTOM,
                    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                    ..Default::default()
                },
                Alignment: 0,
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
            };
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: plain heap creation + residency sync once per 16 MiB block.
            let made_heap = unsafe { host.device.CreateHeap(&desc, &mut heap) }.and_then(|()| {
                let h = heap.as_ref().ok_or_else(windows::core::Error::empty)?;
                crate::host::resident(&host.device, h)?;
                crate::host::mapped(&host.device)?;
                Ok(())
            });
            let Ok(()) = made_heap else {
                return None;
            };
            let heap = heap?;
            POOL_STATS[STAT_SHARED_HEAPS].fetch_add(1, Ordering::Relaxed);
            let (block_id, first_slot) = {
                let mut pool = SHARED_POOL.lock().unwrap_or_else(|e| e.into_inner());
                pool.insert(heap.clone(), slots)
            };
            (block_id, first_slot, heap, false)
        }
    };
    let offset = u64::from(first_slot) * SLOT;
    let desc = buffer_desc(size);
    let mut buffer: Option<ID3D12Resource> = None;
    let mut data = std::ptr::null_mut();
    // SAFETY: `offset..offset + slots*SLOT` lies exclusively inside `heap` and is 64 KiB aligned.
    let made = unsafe {
        host.device
            .CreatePlacedResource(&heap, offset, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
            .and_then(|()| {
                let b = buffer.as_ref().ok_or_else(windows::core::Error::empty)?;
                b.Map(0, None, Some(&mut data))
            })
    };
    match (made, buffer) {
        (Ok(()), Some(b)) => {
            if needs_zero {
                // SAFETY: `b` mapped `[0..size.max(1))` in write-back CPU memory.
                unsafe { std::ptr::write_bytes(data.cast::<u8>(), 0, size.max(1) as usize) };
            }
            attach_shared_reclaim(&b, block_id, first_slot, slots, false);
            POOL_STATS[STAT_SHARED_BUFFERS].fetch_add(1, Ordering::Relaxed);
            note_pool_progress();
            Some((b, data.cast()))
        }
        _ => {
            SHARED_POOL
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .cancel(block_id, first_slot, slots);
            None
        }
    }
}

static CARD_POOL: Mutex<SharedPool> = Mutex::new(SharedPool::new(CARD_SLOTS));

/// Whether the card's memory is tight: host memory pressure, a critical commit, or the
/// budget's seven tenths in use once this block is added (the rule [`crate::ahead`]
/// fills the card store by).
fn video_memory_tight(host: &crate::host::Host, need: u64) -> bool {
    if crate::residency::pressured() || crate::residency::critical_commit() {
        return true;
    }
    host.video_memory().is_some_and(|[budget, used, ..]| used + need > budget / 100 * 70)
}

/// Sub-allocates a device-local UAV buffer of `size` bytes inside a zero-initialized 4 MiB
/// `ID3D12Heap`, its slots given back when the buffer's last reference goes and used again
/// after a rest, like the shared pool's. A fresh `DEFAULT` heap needs no zeroing (D3D12
/// zero-initializes it), and no new block is made while the card's memory is tight: the
/// buffer then falls back to a committed resource. The heap is kept alive by the block and
/// marked high priority for residency.
pub(crate) fn alloc_pooled_card(host: &crate::host::Host, size: u64) -> Option<ID3D12Resource> {
    if !buffer_pool_on() || size == 0 || size > card_cap() {
        return None;
    }
    let slots = size.div_ceil(SLOT) as u16;
    let now_ms = crate::host::now_ms();
    // Empty blocks past the spares go back now and then, and at once under pressure.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    if ASKED.fetch_add(1, Ordering::Relaxed).is_multiple_of(256) {
        trim_pool(&CARD_POOL, video_memory_tight(host, CARD_BLOCK), CARD_SPARES_NORMAL);
    }
    let existing = {
        let mut pool = CARD_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.take(slots, now_ms)
    };
    let (block_id, first_slot, heap, _needs_zero) = match existing {
        Some(found) => found,
        None => {
            if video_memory_tight(host, CARD_BLOCK) {
                return None;
            }
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: CARD_BLOCK,
                Properties: D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                Alignment: 0,
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
            };
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: plain heap creation (zero-initialized by D3D12) + residency sync once per 4 MiB block.
            let made_heap = unsafe { host.device.CreateHeap(&desc, &mut heap) }.and_then(|()| {
                let h = heap.as_ref().ok_or_else(windows::core::Error::empty)?;
                crate::host::resident(&host.device, h)?;
                crate::host::mapped(&host.device)?;
                Ok(())
            });
            let Ok(()) = made_heap else {
                return None;
            };
            let heap = heap?;
            POOL_STATS[STAT_CARD_HEAPS].fetch_add(1, Ordering::Relaxed);
            // (Its buffers are placed, and only a heap can be marked:
            // `VICTORY_RESIDENCY_PRIORITY`.)
            crate::host::keep_high(&host.device, &heap);
            let (block_id, first_slot) = {
                let mut pool = CARD_POOL.lock().unwrap_or_else(|e| e.into_inner());
                pool.insert(heap.clone(), slots)
            };
            (block_id, first_slot, heap, false)
        }
    };
    let offset = u64::from(first_slot) * SLOT;
    let desc = buffer_desc(size);
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: `offset..offset + slots*SLOT` lies exclusively inside `heap` (the block's
    // taken mask keeps other buffers off it) and is 64 KiB aligned.
    let made = unsafe {
        host.device
            .CreatePlacedResource(&heap, offset, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
    };
    let (Ok(()), Some(b)) = (made, buffer) else {
        CARD_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel(block_id, first_slot, slots);
        return None;
    };
    attach_shared_reclaim(&b, block_id, first_slot, slots, true);
    POOL_STATS[STAT_CARD_BUFFERS].fetch_add(1, Ordering::Relaxed);
    note_pool_progress();
    Some(b)
}

fn trim_pool(pool: &Mutex<SharedPool>, tight: bool, spares: usize) {
    let max_spares = if tight { 0 } else { spares };
    let now_ms = crate::host::now_ms();
    let dropped = pool.lock().unwrap_or_else(|e| e.into_inner()).trim(now_ms, max_spares);
    drop(dropped);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_range_mask_handles_bounds_and_full_width() {
        let mut words = [0u64; 4];
        // A single slot.
        slot_range_mask(0, 1, 64, |w, m| words[w] = m);
        assert_eq!(words[0], 1);
        // A multi-slot run clamped at the block's width.
        words = [0; 4];
        slot_range_mask(62, 8, 64, |w, m| words[w] |= m);
        assert_eq!(words[0], 0xC000_0000_0000_0000);
        // An empty range calls nothing: no panic at the shift edges.
        slot_range_mask(0, 0, 64, |_, _| panic!("an empty range must not mark"));
        // A full 64-slot block, and a 256-slot one over the whole mask array.
        words = [0; 4];
        slot_range_mask(0, 64, 64, |w, m| words[w] |= m);
        assert_eq!(words[0], u64::MAX);
        words = [0; 4];
        slot_range_mask(0, 256, 256, |w, m| words[w] |= m);
        assert_eq!(words, [u64::MAX; 4]);
        // A start past the width marks nothing.
        words = [0; 4];
        slot_range_mask(64, 4, 64, |w, m| words[w] |= m);
        assert_eq!(words, [0; 4]);
    }

    #[test]
    fn find_free_slots_packs_and_skips_fragmented_runs() {
        let mut taken = [0u64; 4];
        assert_eq!(find_free_slots(&taken, 1), Some(0));
        // Fragmented: slots 0..4 and 60..64 taken, an 8-slot run starts at 4.
        taken[0] = 0xF | (0xF << 60);
        assert_eq!(find_free_slots(&taken, 8), Some(4));
        // Nothing fits in a full block, nor a run longer than the free slots.
        taken = [0; 4];
        taken[0] = u64::MAX;
        assert_eq!(find_free_slots(&taken[..1], 1), None);
        taken = [0, u64::MAX, u64::MAX, u64::MAX];
        assert_eq!(find_free_slots(&taken, 65), None);
        // A run spanning word boundaries is found at its lowest slot.
        taken = [0xF, 0, 0, 0];
        assert_eq!(find_free_slots(&taken, 64), Some(4));
        // Zero slots never fit.
        assert_eq!(find_free_slots(&[0; 4], 0), None);
    }

    #[test]
    fn resting_slots_only_reclaimed_after_deadline() {
        let mut block = SharedBlock::new(1, None, 64);
        let (first, needs_zero) = block.alloc_slots(2).expect("a fresh block fits");
        assert_eq!((first, needs_zero), (0, false));
        block.give(first, 2, 1_000);
        // Before the deadline the slots stay taken.
        block.retire_rested(1_000 + REST_MS - 1);
        assert_eq!(find_free_slots(block.words(), 2), Some(2));
        // After it they return to the free mask, ever-used, and ask for zeroing.
        block.retire_rested(1_000 + REST_MS);
        assert_eq!(find_free_slots(block.words(), 2), Some(0));
        let (again, needs_zero) = block.alloc_slots(2).expect("the block fits again");
        assert_eq!((again, needs_zero), (0, true));
    }

    #[test]
    fn empty_blocks_reclaimed_above_spare_limit() {
        let mut pool = SharedPool::new(64);
        for id in 1..=4 {
            let mut block = SharedBlock::new(id, None, 64);
            block.alloc_slots(1).expect("a fresh block fits");
            block.give(0, 1, 0);
            block.retire_rested(REST_MS + 1); // empty: given back and rested
            pool.blocks.push(block);
        }
        let mut live = SharedBlock::new(5, None, 64);
        live.alloc_slots(1).expect("a fresh block fits");
        pool.blocks.push(live);
        // With 2 spares allowed, 2 of the 4 empty blocks go and the live one stays.
        let dropped = pool.trim(0, 2);
        assert_eq!(dropped.len(), 2);
        assert_eq!(pool.blocks.len(), 3);
        assert!(pool.blocks.iter().any(|b| b.live == 1));
        // Tight: every empty block goes, however few.
        let dropped = pool.trim(0, 0);
        assert_eq!(dropped.len(), 2);
        assert_eq!(pool.blocks.len(), 1);
    }

    #[test]
    fn buffer_pool_config_parsing() {
        // On unless the switch says 0.
        assert!(parse_buffer_pool(None));
        assert!(parse_buffer_pool(Some("1")));
        assert!(parse_buffer_pool(Some(" 1 ")));
        assert!(!parse_buffer_pool(Some("0")));
        assert!(!parse_buffer_pool(Some(" 0 ")));
        // Caps default and clamp to the block's own size.
        assert_eq!(parse_cap_mb(None, 4, 16), 4);
        assert_eq!(parse_cap_mb(Some("8"), 4, 16), 8);
        assert_eq!(parse_cap_mb(Some("64"), 4, 16), 16);
        assert_eq!(parse_cap_mb(Some("junk"), 4, 16), 4);
        assert_eq!(parse_cap_mb(Some("0"), 4, 16), 1);
    }
}

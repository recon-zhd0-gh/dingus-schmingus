//! Clean-room Rust acceleration of hot title concurrency primitives
//! (`LARP_RECOMP_SYNC=1`, opt-in; off by default after A/B benchmarks showed
//! lower 1%-low/p99 latency on single-CCD desktops without detour relay overhead).
//!
//! Adapted from `ReTerryDavis/ReVIctory@22c60db0c` (GPL-3.0-or-later):
//! - `CriticalSectionLock` (`+0x4b40`, 14,586 call sites): replaces the out-of-line
//!   TLS-redirect thunk and out-of-line `PAUSE; RET` call with a direct inline TLS
//!   read + TTAS (test-and-test-and-set) spin loop + inline `core::hint::spin_loop()`,
//!   eliminating cache-line RFO storms under multi-thread render recording contention.
//! - `CriticalSectionUnlock` (`+0x4d9dab0`, 15,073 call sites): inline CAS unlock with
//!   `spin_loop()` backoff.
//! - `MpmcPriorityPop` (`+0x4d9d9f0`) & `MpmcPriorityPush` (`+0x4da41a0`): flattened
//!   bounded 2048-slot Vyukov MPMC queue operations.
//! - `MarkStreamingBit` (`+0x4d9ed60`) & `MarkStreamingBitRaw` (`+0x4d9edf0`): flattens
//!   the call chain and tests the residency bit before issuing `LOCK OR`, avoiding
//!   cross-core atomic RFOs when a bit is already marked.
//!
//! Every target verifies its expected build hash and full prologue signature before
//! installing a zero-clobber detour via `larp_loader::detour`. Any build whose bytes
//! differ is left completely untouched.

use std::sync::atomic::{
    AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

const CRIT_SECTION_LOCK_RVA: usize = 0x000_4b40;
const CRIT_SECTION_UNLOCK_RVA: usize = 0x4d9_dab0;
const MPMC_PRIORITY_POP_RVA: usize = 0x4d9_d9f0;
const MPMC_PRIORITY_PUSH_RVA: usize = 0x4da_41a0;
const MARK_STREAMING_BIT_RVA: usize = 0x4d9_ed60;
const MARK_STREAMING_RAW_RVA: usize = 0x4d9_edf0;

const INIT_TLS_TID_RVA: usize = 0x10d_65a0;
const CRIT_SECTION_WAIT_RVA: usize = 0x0a7_c330;
const CRIT_SECTION_WAKE_RVA: usize = 0x001_9c50;
const STREAMING_MGR_PTR_RVA: usize = 0x764_b240;

const TLS_TID_OFFSET: usize = 0x1454;
const UNLOCKED_STATE: u64 = 0xffff_ffff_0000_0000;

const MPMC_RING_STRIDE: usize = 0x6008;
const MPMC_RING_MASK: u32 = 0x7ff;
const MPMC_RING_CAP: u32 = 0x800;

/// Full prologue of `+0x4b40` before `mov rax, gs:[0x58]` (18 whole-instruction bytes).
const CRIT_SECTION_LOCK_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28,
    0x8b, 0x69, 0x1c, 0x48, 0x8b, 0x19,
];
const CRIT_SECTION_LOCK_DISPLACE: usize = 18;

const CRIT_SECTION_UNLOCK_PROLOGUE: &[u8] = &[
    0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00,
    0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x44, 0x8d, 0x48, 0xff, 0x48, 0x89,
];
const CRIT_SECTION_UNLOCK_DISPLACE: usize = 6;

const MPMC_PRIORITY_POP_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x63, 0x79, 0x18, 0x48,
    0x85, 0xff, 0x78, 0x44, 0x48, 0x69, 0xdf, 0x08, 0x60, 0x00, 0x00, 0x48,
];
const MPMC_PRIORITY_POP_DISPLACE: usize = 11;

const MPMC_PRIORITY_PUSH_PROLOGUE: &[u8] = &[
    0x0f, 0xb6, 0x42, 0x0c, 0x48, 0x69, 0xc0, 0x08, 0x60, 0x00, 0x00, 0x48,
    0x01, 0xc1, 0xe9, 0x0d, 0x00, 0x00, 0x00, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc,
];
const MPMC_PRIORITY_PUSH_DISPLACE: usize = 14;

const MARK_STREAMING_BIT_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x89, 0xd6, 0x89, 0xcf, 0xe8,
    0x30, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x54, 0x24, 0x2c, 0x89, 0xf9, 0x41,
];
const MARK_STREAMING_BIT_DISPLACE: usize = 11;

const MARK_STREAMING_RAW_PROLOGUE: &[u8] = &[
    0x81, 0xe2, 0xff, 0xff, 0xff, 0x0f, 0x81, 0xfa, 0xff, 0xff, 0xff, 0x0f,
    0x74, 0x3c, 0x89, 0xd0, 0x48, 0x69, 0xc0, 0xcd, 0x49, 0x49, 0x10, 0x49,
];
const MARK_STREAMING_RAW_DISPLACE: usize = 12;

static IMAGE_BASE: AtomicUsize = AtomicUsize::new(0);
static TITLE_TLS_IDX: AtomicU32 = AtomicU32::new(u32::MAX);
static INIT_TLS_TID_ADDR: AtomicUsize = AtomicUsize::new(0);
static CRIT_SECTION_WAIT_ADDR: AtomicUsize = AtomicUsize::new(0);
static CRIT_SECTION_WAKE_ADDR: AtomicUsize = AtomicUsize::new(0);
static STREAMING_MGR_SLOT: AtomicUsize = AtomicUsize::new(0);

static ORIG_LOCK: AtomicUsize = AtomicUsize::new(0);
static ORIG_UNLOCK: AtomicUsize = AtomicUsize::new(0);
static ORIG_MPMC_POP: AtomicUsize = AtomicUsize::new(0);
static ORIG_MPMC_PUSH: AtomicUsize = AtomicUsize::new(0);
static ORIG_STREAM_BIT: AtomicUsize = AtomicUsize::new(0);
static ORIG_STREAM_RAW: AtomicUsize = AtomicUsize::new(0);

type InitTlsTidFn = unsafe extern "win64" fn() -> u32;
type CritSectionWaitFn = unsafe extern "win64" fn(*mut u8, u32, u64) -> u8;
type CritSectionWakeFn = unsafe extern "win64" fn(*mut u8);

fn enabled() -> bool {
    parse_enabled(std::env::var("LARP_RECOMP_SYNC").ok().as_deref())
}

fn parse_enabled(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        )
    })
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn current_title_tls_block() -> *mut u8 {
    let tls_array: *const *mut u8;
    // SAFETY: Windows x64 TEB `gs:[0x58]` always holds `ThreadLocalStoragePointer`.
    unsafe {
        core::arch::asm!(
            "mov {}, gs:[0x58]",
            out(reg) tls_array,
            options(nostack, pure, readonly),
        );
        *tls_array.add(TITLE_TLS_IDX.load(Relaxed) as usize)
    }
}

/// Core TTAS recursive mutex lock shared by live detours and unit tests.
#[inline(always)]
unsafe fn critical_section_lock_inner(
    lock: *mut u8,
    tid_slot: *mut u32,
    init_tid: InitTlsTidFn,
    slow_wait: CritSectionWaitFn,
) {
    // SAFETY: caller ensures `lock` and `tid_slot` are valid.
    let mut spin_budget = unsafe { (lock.add(0x1c) as *const u32).read() };
    let state_atomic = unsafe { &*(lock as *const AtomicU64) };
    let mut state = state_atomic.load(Relaxed);

    let mut tid = unsafe { tid_slot.read() };
    if tid == u32::MAX {
        tid = unsafe { init_tid() };
        unsafe { tid_slot.write(tid) };
    }

    // Reentrant fast path: current thread already owns the lock.
    if (state >> 32) as u32 == tid {
        let depth = unsafe { lock.add(0x10) as *mut u32 };
        unsafe { depth.write(depth.read().wrapping_add(1)) };
        return;
    }

    let desired = ((tid as u64) << 32) | 1;

    // TTAS spin loop: read shared cache line before LOCK CMPXCHG, inline PAUSE.
    if spin_budget != 0 {
        loop {
            if state == UNLOCKED_STATE
                && state_atomic
                    .compare_exchange_weak(UNLOCKED_STATE, desired, Acquire, Relaxed)
                    .is_ok()
            {
                unsafe { (lock.add(0x10) as *mut u32).write(1) };
                return;
            }
            core::hint::spin_loop();
            spin_budget -= 1;
            if spin_budget == 0 {
                break;
            }
            state = state_atomic.load(Relaxed);
        }
        state = state_atomic.load(Relaxed);
    }

    // Contended fallback.
    loop {
        if state == UNLOCKED_STATE {
            match state_atomic.compare_exchange(UNLOCKED_STATE, desired, Acquire, Relaxed) {
                Ok(_) => {
                    unsafe { (lock.add(0x10) as *mut u32).write(1) };
                    return;
                }
                Err(actual) => {
                    state = actual;
                    continue;
                }
            }
        }
        if unsafe { slow_wait(lock, tid, state) } != 0 {
            return;
        }
        state = state_atomic.load(Relaxed);
    }
}

#[cfg(target_arch = "x86_64")]
extern "win64" fn recomp_critical_section_lock(lock: *mut u8) {
    // SAFETY: initialized once in `install()` before any title thread starts.
    unsafe {
        let tls = current_title_tls_block();
        let tid_slot = tls.add(TLS_TID_OFFSET) as *mut u32;
        let init_tid: InitTlsTidFn = std::mem::transmute(INIT_TLS_TID_ADDR.load(Relaxed));
        let slow_wait: CritSectionWaitFn = std::mem::transmute(CRIT_SECTION_WAIT_ADDR.load(Relaxed));
        critical_section_lock_inner(lock, tid_slot, init_tid, slow_wait);
    }
}

#[inline(always)]
unsafe fn critical_section_unlock_inner(lock: *mut u8, wake: CritSectionWakeFn) {
    // SAFETY: caller ensures `lock` is a valid recursive lock currently owned.
    unsafe {
        let depth_ptr = lock.add(0x10) as *mut u32;
        let next_depth = depth_ptr.read().wrapping_sub(1);
        depth_ptr.write(next_depth);
        if next_depth != 0 {
            return;
        }
        let state_atomic = &*(lock as *const AtomicU64);
        let mut state = state_atomic.load(Relaxed);
        loop {
            let desired = UNLOCKED_STATE | u64::from((state as u32).wrapping_sub(1));
            match state_atomic.compare_exchange_weak(state, desired, Release, Relaxed) {
                Ok(_) => break,
                Err(actual) => {
                    state = actual;
                    core::hint::spin_loop();
                }
            }
        }
        if (state as u32) & 0xffff_fffe != 0 {
            wake(lock);
        }
    }
}

extern "win64" fn recomp_critical_section_unlock(lock: *mut u8) {
    // SAFETY: initialized once in `install()` before any title thread starts.
    unsafe {
        let wake: CritSectionWakeFn = std::mem::transmute(CRIT_SECTION_WAKE_ADDR.load(Relaxed));
        critical_section_unlock_inner(lock, wake);
    }
}

/// Lock-free multi-priority Vyukov MPMC queue popper.
extern "win64" fn recomp_mpmc_priority_pop(pool: *const u8) -> usize {
    // SAFETY: `pool` is a valid priority queue array passed by the title.
    unsafe {
        let top_prio = (pool.add(0x18) as *const i32).read();
        if top_prio < 0 {
            return 0;
        }
        let mut prio = top_prio as isize;
        let base = (pool.add(0x08) as *const *mut u8).read();

        while prio >= 0 {
            let ring = base.add((prio as usize) * MPMC_RING_STRIDE);
            let head = (&*(ring as *const AtomicU32)).load(Relaxed);
            let tail_atomic = &*(ring.add(0x04) as *const AtomicU32);
            let mut tail = tail_atomic.load(Relaxed);

            if head != tail {
                loop {
                    let slot_idx = (tail & MPMC_RING_MASK) as usize;
                    let seq_atomic = &*(ring.add(0x08 + slot_idx * 4) as *const AtomicU32);
                    let seq = seq_atomic.load(Acquire);
                    let diff = seq.wrapping_sub(tail.wrapping_add(1)) as i32;
                    if diff == 0 {
                        match tail_atomic.compare_exchange_weak(
                            tail,
                            tail.wrapping_add(1),
                            Relaxed,
                            Relaxed,
                        ) {
                            Ok(_) => {
                                let val = (ring.add(0x2008 + slot_idx * 8) as *const usize).read();
                                seq_atomic.store(tail.wrapping_add(MPMC_RING_CAP), Release);
                                if val != 0 {
                                    return val;
                                }
                                break;
                            }
                            Err(actual) => {
                                tail = actual;
                            }
                        }
                    } else if diff > 0 {
                        tail = tail_atomic.load(Relaxed);
                    } else {
                        break;
                    }
                }
            }
            prio -= 1;
        }
        0
    }
}

/// Lock-free multi-priority Vyukov MPMC queue pusher with `spin_loop()` backoff.
extern "win64" fn recomp_mpmc_priority_push(queue: *mut u8, item: *mut u8) {
    // SAFETY: `queue` and `item` are valid title queue structures.
    unsafe {
        let prio = item.add(0x0c).read() as usize;
        let ring = queue.add(prio * MPMC_RING_STRIDE);
        let head_atomic = &*(ring as *const AtomicU32);
        let mut pos = head_atomic.load(Relaxed);
        loop {
            let slot = (pos & MPMC_RING_MASK) as usize;
            let seq_slot = &*(ring.add(0x08 + slot * 4) as *const AtomicU32);
            if seq_slot.load(Acquire) != pos {
                core::hint::spin_loop();
                pos = head_atomic.load(Relaxed);
                continue;
            }
            let next = pos.wrapping_add(1);
            match head_atomic.compare_exchange_weak(pos, next, Relaxed, Relaxed) {
                Ok(_) => {
                    (ring.add(0x2008 + slot * 8) as *mut *mut u8).write(item);
                    seq_slot.store(next, Release);
                    return;
                }
                Err(actual) => {
                    pos = actual;
                    core::hint::spin_loop();
                }
            }
        }
    }
}

#[inline(always)]
fn streaming_bit_coords(idx: u32) -> (usize, usize, u32) {
    // Exact magic-multiply division by 503 (`0x1f7`): `2^37 / 503 = 0x104949cd`.
    let prod = (idx as u64).wrapping_mul(0x1049_49cd);
    let q = (prod >> 37) as u32;
    let word_idx = (prod >> 42) as usize;
    let rem = idx.wrapping_sub(q.wrapping_mul(503)) as usize;
    let bit_mask = 1u32 << (q & 31);
    (rem, word_idx, bit_mask)
}

#[inline(always)]
unsafe fn mark_streaming_bit_raw_inner(mgr: *const u8, id: u32) {
    let idx = id & 0x0fff_ffff;
    // SAFETY: `mgr` points to the title's initialized streaming residency table.
    unsafe {
        if idx == 0x0fff_ffff {
            let base = (mgr.add(0x7678) as *const *const u8).read();
            let slot = &*(base.add(0x10_4948) as *const AtomicU32);
            if (slot.load(Relaxed) & 0x4000) == 0 {
                slot.fetch_or(0x4000, Relaxed);
            }
            return;
        }
        let (rem, word_idx, bit_mask) = streaming_bit_coords(idx);
        let table_ptr = (mgr.add(rem * 160 + 0x58) as *const *const AtomicU32).read();
        let slot = &*table_ptr.add(word_idx);
        // Test before LOCK OR to avoid exclusive cache-line RFOs when already set.
        if (slot.load(Relaxed) & bit_mask) == 0 {
            slot.fetch_or(bit_mask, Relaxed);
        }
    }
}

extern "win64" fn recomp_mark_streaming_bit(base_id: u32, packed: u32) {
    // SAFETY: `STREAMING_MGR_SLOT` points to `[image_base + 0x764b240]`.
    unsafe {
        let mgr_slot = STREAMING_MGR_SLOT.load(Relaxed) as *const *const u8;
        let mgr = mgr_slot.read();
        let low = packed & 0x003f_ffff;
        let delta = if low == 0x003f_ffff { u32::MAX } else { low };
        let id = delta.wrapping_add(base_id);
        mark_streaming_bit_raw_inner(mgr, id);
    }
}

extern "win64" fn recomp_mark_streaming_bit_raw(mgr: *const u8, id: u32) {
    // SAFETY: forwarded from title caller.
    unsafe { mark_streaming_bit_raw_inner(mgr, id) };
}

unsafe fn install_one(
    base: usize,
    name: &'static str,
    rva: usize,
    full_prologue: &[u8],
    displace_len: usize,
    hook: usize,
    orig: &AtomicUsize,
) -> bool {
    let target = base + rva;
    // SAFETY: `target` lies inside the mapped title `.text` section before threads start.
    let actual = unsafe { std::slice::from_raw_parts(target as *const u8, full_prologue.len()) };
    if actual != full_prologue {
        tracing::warn!(
            name,
            rva = format_args!("{rva:#x}"),
            "recomp_sync: prologue mismatch; leaving title function untouched"
        );
        return false;
    }
    match unsafe { larp_loader::detour(target, &full_prologue[..displace_len], &[], hook, orig) } {
        Ok(()) => {
            tracing::debug!(name, rva = format_args!("{rva:#x}"), "recomp_sync: installed");
            true
        }
        Err(e) => {
            tracing::warn!(name, rva = format_args!("{rva:#x}"), error = %e, "recomp_sync: detour failed");
            false
        }
    }
}

/// Installs surgical clean-room concurrency detours on the mapped title image
/// before any title thread executes (`LARP_RECOMP_SYNC=0` disables).
pub fn install(blake3_hex: &str, base: usize) {
    if !enabled() {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        return;
    }
    IMAGE_BASE.store(base, Relaxed);
    INIT_TLS_TID_ADDR.store(base + INIT_TLS_TID_RVA, Relaxed);
    CRIT_SECTION_WAIT_ADDR.store(base + CRIT_SECTION_WAIT_RVA, Relaxed);
    CRIT_SECTION_WAKE_ADDR.store(base + CRIT_SECTION_WAKE_RVA, Relaxed);
    STREAMING_MGR_SLOT.store(base + STREAMING_MGR_PTR_RVA, Relaxed);

    let mut installed = 0usize;
    let mut total = 0usize;

    #[cfg(target_arch = "x86_64")]
    if let Some(tls_idx) = larp_loader::title_tls_index() {
        TITLE_TLS_IDX.store(tls_idx, Relaxed);
        total += 1;
        if unsafe {
            install_one(
                base,
                "CriticalSectionLock",
                CRIT_SECTION_LOCK_RVA,
                CRIT_SECTION_LOCK_PROLOGUE,
                CRIT_SECTION_LOCK_DISPLACE,
                recomp_critical_section_lock as *const () as usize,
                &ORIG_LOCK,
            )
        } {
            installed += 1;
        }
    }

    let targets: [(&'static str, usize, &[u8], usize, usize, &AtomicUsize); 5] = [
        (
            "CriticalSectionUnlock",
            CRIT_SECTION_UNLOCK_RVA,
            CRIT_SECTION_UNLOCK_PROLOGUE,
            CRIT_SECTION_UNLOCK_DISPLACE,
            recomp_critical_section_unlock as *const () as usize,
            &ORIG_UNLOCK,
        ),
        (
            "MpmcPriorityPop",
            MPMC_PRIORITY_POP_RVA,
            MPMC_PRIORITY_POP_PROLOGUE,
            MPMC_PRIORITY_POP_DISPLACE,
            recomp_mpmc_priority_pop as *const () as usize,
            &ORIG_MPMC_POP,
        ),
        (
            "MpmcPriorityPush",
            MPMC_PRIORITY_PUSH_RVA,
            MPMC_PRIORITY_PUSH_PROLOGUE,
            MPMC_PRIORITY_PUSH_DISPLACE,
            recomp_mpmc_priority_push as *const () as usize,
            &ORIG_MPMC_PUSH,
        ),
        (
            "MarkStreamingBit",
            MARK_STREAMING_BIT_RVA,
            MARK_STREAMING_BIT_PROLOGUE,
            MARK_STREAMING_BIT_DISPLACE,
            recomp_mark_streaming_bit as *const () as usize,
            &ORIG_STREAM_BIT,
        ),
        (
            "MarkStreamingBitRaw",
            MARK_STREAMING_RAW_RVA,
            MARK_STREAMING_RAW_PROLOGUE,
            MARK_STREAMING_RAW_DISPLACE,
            recomp_mark_streaming_bit_raw as *const () as usize,
            &ORIG_STREAM_RAW,
        ),
    ];

    for (name, rva, prologue, displace, hook, orig) in targets {
        total += 1;
        if unsafe { install_one(base, name, rva, prologue, displace, hook, orig) } {
            installed += 1;
        }
    }

    tracing::info!(
        installed,
        total,
        "recomp_sync: clean-room hot concurrency detours active (LARP_RECOMP_SYNC=0 to disable)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "win64" fn fake_init_tid() -> u32 {
        42
    }

    unsafe extern "win64" fn fake_wait(_lock: *mut u8, _tid: u32, _state: u64) -> u8 {
        1
    }

    static WOKEN: AtomicU32 = AtomicU32::new(0);
    unsafe extern "win64" fn fake_wake(_lock: *mut u8) {
        WOKEN.fetch_add(1, Relaxed);
    }

    #[test]
    fn env_switch_defaults_off_and_honors_opt_in() {
        assert!(!parse_enabled(None));
        assert!(!parse_enabled(Some("0")));
        assert!(!parse_enabled(Some("off")));
        assert!(!parse_enabled(Some("FALSE")));
        assert!(parse_enabled(Some("1")));
        assert!(parse_enabled(Some("on")));
        assert!(parse_enabled(Some("TRUE")));
    }

    #[test]
    fn ttas_lock_and_unlock_handle_reentrancy_and_waiter_wake() {
        let mut lock_buf = [0u64; 4];
        lock_buf[0] = UNLOCKED_STATE;
        let ptr = lock_buf.as_mut_ptr() as *mut u8;
        unsafe { (ptr.add(0x1c) as *mut u32).write(8) };

        let mut tid_slot = u32::MAX;
        unsafe {
            critical_section_lock_inner(ptr, &mut tid_slot, fake_init_tid, fake_wait);
            assert_eq!(tid_slot, 42);
            assert_eq!((ptr.add(0x10) as *const u32).read(), 1);
            assert_eq!(lock_buf[0], (42u64 << 32) | 1);

            // Reentrant acquire increments depth without touching owner state.
            critical_section_lock_inner(ptr, &mut tid_slot, fake_init_tid, fake_wait);
            assert_eq!((ptr.add(0x10) as *const u32).read(), 2);

            // First unlock drops depth to 1, stays owned.
            WOKEN.store(0, Relaxed);
            critical_section_unlock_inner(ptr, fake_wake);
            assert_eq!((ptr.add(0x10) as *const u32).read(), 1);
            assert_eq!(lock_buf[0], (42u64 << 32) | 1);
            assert_eq!(WOKEN.load(Relaxed), 0);

            // Simulate a waiting thread (count = 2 -> waiter bit set) and unlock.
            lock_buf[0] = (42u64 << 32) | 2;
            critical_section_unlock_inner(ptr, fake_wake);
            assert_eq!((ptr.add(0x10) as *const u32).read(), 0);
            assert_eq!(lock_buf[0], UNLOCKED_STATE | 1);
            assert_eq!(WOKEN.load(Relaxed), 1);
        }
    }

    #[test]
    fn streaming_bit_magic_division_matches_exact_503() {
        for idx in [0u32, 1, 502, 503, 504, 16095, 16096, 123_456, 0x00ff_ffff] {
            let (rem, word_idx, bit_mask) = streaming_bit_coords(idx);
            let q = idx / 503;
            assert_eq!(rem, (idx % 503) as usize, "rem mismatch for {idx}");
            assert_eq!(word_idx, (q / 32) as usize, "word mismatch for {idx}");
            assert_eq!(bit_mask, 1u32 << (q % 32), "bit mismatch for {idx}");
        }
    }

    #[test]
    fn vyukov_mpmc_priority_push_and_pop_preserve_priority_order() {
        let mut rings = vec![0u8; 2 * MPMC_RING_STRIDE];
        for p in 0..2 {
            let ring = unsafe { rings.as_mut_ptr().add(p * MPMC_RING_STRIDE) };
            for i in 0..MPMC_RING_CAP {
                unsafe {
                    (ring.add(0x08 + (i as usize) * 4) as *mut u32).write(i);
                }
            }
        }
        let mut low_item = [0u8; 32];
        low_item[0x0c] = 0;
        let mut high_item = [0u8; 32];
        high_item[0x0c] = 1;

        recomp_mpmc_priority_push(rings.as_mut_ptr(), low_item.as_mut_ptr());
        recomp_mpmc_priority_push(rings.as_mut_ptr(), high_item.as_mut_ptr());

        let mut pool = [0u64; 4];
        pool[1] = rings.as_mut_ptr() as u64;
        pool[3] = 1; // top_prio = 1

        let first = recomp_mpmc_priority_pop(pool.as_ptr() as *const u8);
        let second = recomp_mpmc_priority_pop(pool.as_ptr() as *const u8);
        let third = recomp_mpmc_priority_pop(pool.as_ptr() as *const u8);

        assert_eq!(first, high_item.as_mut_ptr() as usize);
        assert_eq!(second, low_item.as_mut_ptr() as usize);
        assert_eq!(third, 0);
    }
}

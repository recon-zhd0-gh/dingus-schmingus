//! Periodic background idle-memory sweeping (`VICTORY_SWEEP_ASYNC=0`: inline)
//! and submission retirement lag tuning (`VICTORY_BURY_LAG`, `VICTORY_LANDED_LAG`).

use super::*;

/// Parses `VICTORY_SWEEP_ASYNC` (default enabled; `"0"` runs inline on the submit thread).
fn parse_sweep_async(raw: Option<&str>) -> bool {
    raw.is_none_or(|v| v.trim() != "0")
}

pub(super) fn sweep_async_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| parse_sweep_async(std::env::var("VICTORY_SWEEP_ASYNC").ok().as_deref()))
}

/// Once a second, or immediately on a DXGI VRAM budget change, runs idle-memory
/// sweeping off the submission thread (copies of windows of title memory,
/// staging buffers, host copies of textures the title fills, empty pool blocks,
/// stale descriptor slots, and spare chunks).
/// `VICTORY_SWEEP=0` keeps everything; `VICTORY_SWEEP_ASYNC=0` runs inline.
pub(super) fn trigger_sweep() {
    // The in-place probe and census, if asked for (`VICTORY_INPLACE_PROBE`).
    crate::inplace::tick();
    // The tiled windows probe, once, if asked for (`VICTORY_TILED_PROBE`).
    crate::tilepool::probe_once();
    // The only reader of the budget's event (it resets when read), and before
    // `VICTORY_SWEEP=0` returns, so the reservation still follows the budget.
    let budget_changed = host_made().is_some_and(|h| {
        let changed = h.budget_changed();
        if changed {
            h.update_vram_reservation();
        }
        changed
    });
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("VICTORY_SWEEP").is_none_or(|v| v != "0")) {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if budget_changed {
        LAST.store(now, Ordering::Relaxed);
    } else if now < last.saturating_add(1000)
        || LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    if !sweep_async_on() {
        sweep_once();
        return;
    }
    type WorkerSignal = std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>;
    static WORKER: OnceLock<Option<WorkerSignal>> = OnceLock::new();
    let signal = WORKER.get_or_init(|| {
        let pair = std::sync::Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let worker_pair = pair.clone();
        let spawned = std::thread::Builder::new().name("victory-sweep".into()).spawn(move || {
            #[cfg(windows)]
            // SAFETY: sets this background sweep thread's own scheduling priority below normal.
            unsafe {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let (lock, cv) = &*worker_pair;
            loop {
                {
                    let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !*pending {
                        pending = cv.wait(pending).unwrap_or_else(|e| e.into_inner());
                    }
                    *pending = false;
                }
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(sweep_once)) {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("non-string panic payload");
                    tracing::warn!(error = msg, "victory-sweep iteration panicked");
                }
            }
        });
        match spawned {
            Ok(_) => Some(pair),
            Err(e) => {
                tracing::warn!(error = %e, "could not spawn victory-sweep thread; falling back to inline sweep");
                None
            }
        }
    });
    match signal {
        Some(pair) => {
            let (lock, cv) = &**pair;
            if let Ok(mut pending) = lock.try_lock() {
                *pending = true;
                cv.notify_one();
            }
        }
        None => sweep_once(),
    }
}

fn sweep_once() {
    #[cfg(feature = "diagnostics")]
    crate::book::check();
    crate::residency::refresh();
    // Host slots keeping released resources alive (`VICTORY_RELEASE_STALE_SLOTS`).
    crate::descriptor::release_stale_slots();
    if crate::residency::pressured() {
        trim_spare_chunks(if crate::residency::critical_commit() { 0 } else { spare_warm() });
        crate::texback::trim_pool();
        crate::shadow::trim_snapshot_pool();
    }
    crate::pool::room(host().and_then(|h| h.video_memory()));
    crate::pipeline::trim_library();
    crate::shadow::let_go_idle();
    crate::texture::let_go_idle();
    crate::resource::let_go_idle();
    crate::resource::compact();
}

fn parse_bury_lag(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse().ok()).unwrap_or(16)
}

/// How many submissions later than it could (the last one that may use it
/// has finished) an object let go is dropped, and a host list that has run
/// is reset. Objects let go while nothing runs wait as well: lists recorded
/// and not yet sent may name them. `VICTORY_BURY_LAG=0`: not.
pub(crate) fn bury_lag() -> u64 {
    static LAG: OnceLock<u64> = OnceLock::new();
    *LAG.get_or_init(|| parse_bury_lag(std::env::var("VICTORY_BURY_LAG").ok().as_deref()))
}

fn parse_landed_lag(raw: Option<&str>, bury_lag: u64) -> usize {
    raw.and_then(|v| v.trim().parse().ok())
        .unwrap_or(8usize)
        .min(bury_lag as usize)
}

/// Completed submissions held in `line.landed` before `list::recycle` resets
/// their `HostList`s, releases dynamic descriptor slots, and returns pooled
/// scratch/upload chunks. Defaults to `8` (bounded by [`bury_lag`]; override
/// with `VICTORY_LANDED_LAG`).
pub(super) fn landed_lag() -> usize {
    static LAG: OnceLock<usize> = OnceLock::new();
    *LAG.get_or_init(|| parse_landed_lag(std::env::var("VICTORY_LANDED_LAG").ok().as_deref(), bury_lag()))
}

#[cfg(test)]
mod tests {
    use super::{parse_bury_lag, parse_landed_lag, parse_sweep_async};

    #[test]
    fn sweep_async_defaults_on_and_honors_zero_override() {
        assert!(parse_sweep_async(None));
        assert!(parse_sweep_async(Some("1")));
        assert!(!parse_sweep_async(Some("0")));
        assert!(!parse_sweep_async(Some(" 0 ")));
    }

    #[test]
    fn bury_and_landed_lag_defaults_and_clamping() {
        assert_eq!(parse_bury_lag(None), 16);
        assert_eq!(parse_bury_lag(Some("32")), 32);
        assert_eq!(parse_bury_lag(Some("bad")), 16);
        assert_eq!(parse_landed_lag(None, 16), 8);
        assert_eq!(parse_landed_lag(Some("12"), 16), 12);
        assert_eq!(parse_landed_lag(Some("24"), 16), 16);
        assert_eq!(parse_landed_lag(None, 4), 4);
    }
}

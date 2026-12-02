//! First uploads of textures picked by index on a copy queue of their own
//! (`VICTORY_UPLOAD_AHEAD`): read, detiled and copied by threads of ours as
//! soon as the texture pass has made them, and the slots that wait for them
//! shown when the copy has run. Recorded into the pass's list, as every other
//! upload is, the copy ran with the frame that needs it, so a slot that shows
//! its texture only after its upload ([`crate::descriptor::host::show_after`])
//! was black or grey in that frame, and in the next.
//!
//! Only a texture that no list has used is taken: made in the last second,
//! in the common state, and never asked for an upload before
//! ([`crate::resource::HostTexture::ahead`]). It stays in the common state
//! (a copy queue's copies leave it there), from which the card's shaders read
//! it as any texture.

use std::collections::VecDeque;
use std::sync::atomic::{
    AtomicU8, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Staging;
use crate::object::This;
use crate::resource::HostTexture;

/// [`HostTexture::ahead`]: no upload was asked for yet; one is on its way
/// here; it has run; one was recorded into a list.
pub(crate) const NONE: u8 = 0;
const PENDING: u8 = 1;
const DONE: u8 = 2;
pub(crate) const LISTED: u8 = 3;

/// Bytes of title memory on their way at most: past it uploads go into the
/// lists, as before.
const MOST: u64 = 96 << 20;
/// Bytes and textures of one submission at most.
const BATCH: (u64, usize) = (16 << 20, 64);

/// Whether it is on (`VICTORY_UPLOAD_AHEAD`; off).
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("VICTORY_UPLOAD_AHEAD") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_UPLOAD_AHEAD").is_some_and(|v| v != "0"))
}

/// An upload on its way.
pub(crate) struct Job {
    staging: Arc<Staging>,
    copy: Arc<HostTexture>,
    asked: std::time::Instant,
    /// What to do when it has run.
    then: Mutex<Then>,
}

/// What [`Job::then`] does with what waits for a job.
enum Then {
    /// The copy has not run yet: they are kept until it has.
    Pending(Vec<Box<dyn FnOnce() + Send>>),
    /// It has: they are called now.
    Done,
    /// It did not run: they are never called (a list uploads the texture,
    /// and its slots show it as for any other).
    Failed,
}

impl Job {
    /// Calls `f` when the copy has run: now if it has; never if it failed.
    pub(crate) fn then(&self, f: impl FnOnce() + Send + 'static) {
        let mut then = self.then.lock().unwrap_or_else(|e| e.into_inner());
        match &mut *then {
            Then::Pending(then) => then.push(Box::new(f)),
            Then::Done => {
                drop(then);
                f();
            }
            Then::Failed => {
                drop(then);
                drop(f);
            }
        }
    }
}

/// What a texture asked for here gets.
pub(crate) enum Taken {
    /// A job of its own, to be [`send`] once what follows it is added.
    New(Arc<Job>),
    /// One already on its way, or that has run.
    Known(Arc<Job>),
}

static QUEUE: (Mutex<VecDeque<Arc<Job>>>, Condvar) = (Mutex::new(VecDeque::new()), Condvar::new());
/// Those on their way, by host copy ([`HostTexture::serial`]); `None`: taken
/// ([`PENDING`]), its staging still being made.
static ON_THEIR_WAY: Mutex<Vec<(u64, Option<Arc<Job>>)>> = Mutex::new(Vec::new());
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static LANDED: Condvar = Condvar::new();
static BYTES: AtomicU64 = AtomicU64::new(0);
/// Since the start: uploads, bytes, microseconds from the asking until the
/// copy had run, the longest; askings turned down; waits of lists.
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Takes the first upload of `resource`'s levels from `first` on, `there` of
/// whose bytes are mapped (`u64::MAX`: not known). `None`: the list's.
pub(crate) fn take(resource: This, first: u32, there: u64) -> Option<Taken> {
    if on() { claim(resource, first, there) } else { None }
}

fn claim(resource: This, first: u32, there: u64) -> Option<Taken> {
    workers()?;
    let turned_down = || {
        STATS[4].fetch_add(1, Relaxed);
        None
    };
    let copy = crate::resource::host_copy(resource)?;
    if copy.ahead.load(Acquire) == PENDING {
        let way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        return wait_known(way, copy.serial);
    }
    if !crate::residency::allow_staging_growth(false)
        || busy()
        || copy.flags() & 0x7 != 0
        || copy.state.load(Relaxed) != 0
        || copy.grown.load(Relaxed)
        || copy.tiled.is_some()
        || copy.holds.lock().unwrap_or_else(|e| e.into_inner()).is_some()
        || !crate::pool::fresh(&copy.texture)
        || super::host_wrote(resource as usize)
        || crate::resource::is_aliased(resource)
    {
        return turned_down();
    }
    // Taken and noted on the way under one lock: a list ([`listed`]) or a
    // second asking that sees it taken finds it there and waits for it.
    let mut guard = {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        match copy.ahead.compare_exchange(NONE, PENDING, AcqRel, Acquire) {
            Ok(_) => {}
            Err(PENDING) => return wait_known(way, copy.serial),
            Err(_) => {
                drop(way);
                return turned_down();
            }
        }
        way.push((copy.serial, None));
        IN_FLIGHT.store(way.len(), Release);
        PendingGuard { copy: &copy, armed: true }
    };
    super::PICKING.set(Some(there));
    let staging = super::staging(resource, &copy, first);
    super::PICKING.set(None);
    let Some(staging) = staging.filter(|s| {
        !s.on_demand && s.first == s.level0 && !s.uploaded.load(Relaxed) && s.once.load(Relaxed)
    }) else {
        drop(guard);
        return turned_down();
    };
    if super::no_wait() && super::fill_unlocked() {
        staging.expected.store(if there == u64::MAX { super::mapped_bytes(staging.memory, staging.read) } else { there }, Relaxed);
    }
    let job = Arc::new(Job {
        staging,
        copy: copy.clone(),
        asked: std::time::Instant::now(),
        then: Mutex::new(Then::Pending(Vec::new())),
    });
    BYTES.fetch_add(job.staging.read as u64, Relaxed);
    {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, slot)) = way.iter_mut().find(|(serial, slot)| *serial == copy.serial && slot.is_none()) {
            *slot = Some(job.clone());
        }
        guard.armed = false;
        LANDED.notify_all();
    }
    Some(Taken::New(job))
}

/// A host copy taken by [`claim`] whose job is not on its way yet: dropped
/// armed (turned down after all, or a panic), it gives the texture to the
/// lists and wakes those that wait for it.
struct PendingGuard<'a> {
    copy: &'a HostTexture,
    armed: bool,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        self.copy.ahead.store(LISTED, Release);
        way.retain(|(serial, job)| !(*serial == self.copy.serial && job.is_none()));
        IN_FLIGHT.store(way.len(), Release);
        LANDED.notify_all();
    }
}

/// The job of `serial`'s host copy, taken by another asking: waits while
/// its staging is still being made. `None`: it is not on its way (any more).
fn wait_known(mut way: MutexGuard<'_, Vec<(u64, Option<Arc<Job>>)>>, serial: u64) -> Option<Taken> {
    let started = std::time::Instant::now();
    loop {
        match way.iter().find(|(s, _)| *s == serial) {
            Some((_, Some(job))) => return Some(Taken::Known(job.clone())),
            Some((_, None)) if started.elapsed().as_millis() < 1000 => {}
            _ => return None,
        }
        way = LANDED.wait_timeout(way, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Sends a job of [`take`] on its way.
pub(crate) fn send(job: &Arc<Job>) {
    *OUT.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).push_back(job.clone());
    QUEUE.1.notify_one();
}

/// Jobs sent and not finished yet, what waits for them called included.
static OUT: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// The bytes on their way at most ([`MOST`]).
fn most() -> u64 {
    if crate::residency::limited_host_ram() { 32 << 20 } else { MOST }
}

/// Whether [`take`] turns down every texture now for the bytes on their way.
pub(crate) fn busy() -> bool {
    BYTES.load(Relaxed) >= most()
}

/// Waits until [`busy`] is not, or until `until`, or until a list wants the
/// texture pass (`crate::host::aside::TEXTURE_PASS_WANTED`: the pass beside
/// the lists must not keep it waiting); whether it is not busy.
pub(crate) fn wait_room(until: std::time::Instant) -> bool {
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    while busy() {
        let now = std::time::Instant::now();
        if now >= until || crate::host::aside::TEXTURE_PASS_WANTED.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return false;
        }
        let wait = (until - now).min(std::time::Duration::from_millis(5));
        way = LANDED.wait_timeout(way, wait).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// Waits until every job sent has run and called what waited for it, or
/// until `until`; whether they have.
pub(crate) fn wait_idle(until: std::time::Instant) -> bool {
    let mut out = OUT.0.lock().unwrap_or_else(|e| e.into_inner());
    while *out > 0 {
        let now = std::time::Instant::now();
        if now >= until {
            return false;
        }
        out = OUT.1.wait_timeout(out, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// Waits until every upload currently on its way here has finished copying
/// and run its completion callbacks (queuing slot flips into `FLIPS`).
/// Returns how many jobs were waited for.
pub(crate) fn drain() -> usize {
    if IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return 0;
    }
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = way.len();
    let started = std::time::Instant::now();
    while !way.is_empty() && started.elapsed().as_millis() < 2000 {
        way = LANDED
            .wait_timeout(way, std::time::Duration::from_millis(50))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    waiting
}

/// A list is about to record an upload into `copy`: one on its way here runs
/// first, and no other is taken after it.
pub(crate) fn listed(copy: &HostTexture) {
    // (A job is noted on its way under the same lock as it is taken, so one
    // seen taken here is found below until it has run or was given up.)
    if copy.ahead.compare_exchange(NONE, LISTED, AcqRel, Acquire) != Err(PENDING) {
        return;
    }
    STATS[5].fetch_add(1, Relaxed);
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    let started = std::time::Instant::now();
    while way.iter().any(|(serial, _)| *serial == copy.serial) && started.elapsed().as_millis() < 1000 {
        way = LANDED.wait_timeout(way, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// The copy queue and its threads, made on first use.
fn workers() -> Option<&'static ID3D12CommandQueue> {
    /// Free-threaded.
    struct Queue(ID3D12CommandQueue);
    // SAFETY: a command queue is free-threaded.
    unsafe impl Send for Queue {}
    // SAFETY: as above.
    unsafe impl Sync for Queue {}
    static WORKERS: OnceLock<Option<Queue>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            let host = crate::host::host()?;
            // SAFETY: plain object creation.
            let queue: ID3D12CommandQueue = unsafe {
                host.device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COPY,
                        ..Default::default()
                    })
                    .ok()?
            };
            for n in 0..2 {
                let worker = Worker::new(&host.device, queue.clone()).ok()?;
                std::thread::Builder::new().name(format!("uploads ahead {n}")).spawn(move || worker.work()).ok()?;
            }
            Some(Queue(queue))
        })
        .as_ref()
        .map(|q| &q.0)
}

struct Worker {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    /// Whether `allocator`'s last submission was sent and not seen run (its
    /// signal or the wait for it failed): it must not be reset.
    allocator_in_flight: bool,
    /// Allocators put aside so, and the jobs (staging buffers) their lists
    /// name, kept until a later submission of the queue was seen run (the
    /// queue runs its submissions in order).
    stale: Vec<ID3D12CommandAllocator>,
    held: Vec<Arc<Job>>,
}

// SAFETY: a worker's objects are its thread's own; the device and the queue
// are free-threaded.
unsafe impl Send for Worker {}

impl Worker {
    fn new(device: &ID3D12Device, queue: ID3D12CommandQueue) -> windows::core::Result<Worker> {
        // SAFETY: plain object creation.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            Ok(Worker {
                device: device.clone(),
                queue,
                allocator,
                list,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                allocator_in_flight: false,
                stale: Vec::new(),
                held: Vec::new(),
            })
        }
    }

    /// Puts the allocator whose submission was not seen run aside for a new
    /// one. (Kept here rather than [`crate::host::retire`]d: that follows the
    /// host's direct queue, not this copy queue.)
    fn replace_allocator(&mut self) -> windows::core::Result<()> {
        // SAFETY: plain object creation.
        let fresh: ID3D12CommandAllocator = unsafe { self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)? };
        self.stale.push(std::mem::replace(&mut self.allocator, fresh));
        self.allocator_in_flight = false;
        Ok(())
    }

    fn work(mut self) {
        let mut value = 0;
        loop {
            let mut jobs = Vec::new();
            {
                let mut queue = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
                while queue.is_empty() {
                    queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner());
                }
                let mut bytes = 0;
                while bytes < BATCH.0 && jobs.len() < BATCH.1
                    && let Some(job) = queue.pop_front()
                {
                    bytes += job.staging.read as u64;
                    jobs.push(job);
                }
            }
            value += 1;
            let ok = match self.copy(&jobs, value) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(error = %e, "uploads ahead did not run");
                    if self.allocator_in_flight {
                        self.held.extend(jobs.iter().cloned());
                        let _ = self.replace_allocator();
                    }
                    false
                }
            };
            finish(jobs, ok);
        }
    }

    fn copy(&mut self, jobs: &[Arc<Job>], value: u64) -> windows::core::Result<()> {
        if self.allocator_in_flight {
            self.replace_allocator()?;
        }
        for job in jobs {
            job.staging.refresh();
        }
        // SAFETY: this worker's allocator and list, whose last submission has
        // run (or was put aside above); the jobs hold what the list names
        // until after the wait, or (`held`) until a later one has run.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            for job in jobs {
                job.record(&self.list);
            }
            self.list.Close()?;
            let list: ID3D12CommandList = self.list.cast()?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            self.allocator_in_flight = true;
            self.queue.Signal(&self.fence, value)?;
            // (Without an event: this waits.)
            self.fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default())?;
        }
        self.allocator_in_flight = false;
        // What the queue ran before this has run too.
        self.stale.clear();
        self.held.clear();
        Ok(())
    }
}

impl Job {
    /// # Safety
    /// `list` is an open copy list, and the job lives until it has run.
    unsafe fn record(&self, list: &ID3D12GraphicsCommandList) {
        let (s, texture) = (&self.staging, &self.copy.texture);
        for (i, footprint) in s.footprints.iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s.first - s.level0 + i as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(&s.buffer) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: s.base + footprint.Offset, ..*footprint },
                },
            };
            // SAFETY: the caller's.
            unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
    }
}

/// The jobs' copies have run (`ok`), or did not: then the textures are the
/// lists' to upload, and what waited for them is never called.
fn finish(jobs: Vec<Arc<Job>>, ok: bool) {
    if !ok {
        for job in &jobs {
            job.staging.uploaded.store(false, Relaxed);
            job.staging.dirty.store(true, Relaxed);
            job.copy.ahead.store(LISTED, Release);
            BYTES.fetch_sub(job.staging.read as u64, Relaxed);
            let then = std::mem::replace(&mut *job.then.lock().unwrap_or_else(|e| e.into_inner()), Then::Failed);
            drop(then);
        }
        landed(&jobs);
        return;
    }
    for job in &jobs {
        job.staging.uploaded.store(true, Relaxed);
        job.staging.dirty.store(false, Relaxed);
        job.staging.note_held();
        job.copy.note_sent();
        // (Release: what [`is_done`] sees done the card has.)
        job.copy.ahead.store(DONE, Release);
        BYTES.fetch_sub(job.staging.read as u64, Relaxed);
    }
    for job in &jobs {
        let us = job.asked.elapsed().as_micros() as u64;
        let n = STATS[0].fetch_add(1, Relaxed) + 1;
        let bytes = STATS[1].fetch_add(job.staging.read as u64, Relaxed) + job.staging.read as u64;
        let all = STATS[2].fetch_add(us, Relaxed) + us;
        let most = STATS[3].fetch_max(us, Relaxed).max(us);
        if n == 1 || n.is_multiple_of(5000) {
            tracing::info!(
                "textures uploaded ahead of the lists (VICTORY_UPLOAD_AHEAD=1), since the start: {n}, {} MB, {:.1} ms from the asking until they were there, the longest {:.0}; {} turned down, {} waited for by lists",
                bytes >> 20,
                all as f64 / n as f64 / 1e3,
                most as f64 / 1e3,
                STATS[4].load(Relaxed),
                STATS[5].load(Relaxed)
            );
        }
        let then = std::mem::replace(&mut *job.then.lock().unwrap_or_else(|e| e.into_inner()), Then::Done);
        if let Then::Pending(then) = then {
            for f in then {
                f();
            }
        }
    }
    // Remove from `ON_THEIR_WAY` only after `job.then` callbacks have queued
    // their `FLIPS` entries so `drain()` observes every flip ready to apply.
    landed(&jobs);
    crate::descriptor::host::flip_now();
}

/// The jobs are no longer on their way, whether their copies ran or not.
fn landed(jobs: &[Arc<Job>]) {
    {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        way.retain(|(serial, _)| !jobs.iter().any(|job| job.copy.serial == *serial));
        IN_FLIGHT.store(way.len(), Release);
        LANDED.notify_all();
    }
    {
        let mut out = OUT.0.lock().unwrap_or_else(|e| e.into_inner());
        *out = out.saturating_sub(jobs.len() as u64);
        OUT.1.notify_all();
    }
}

/// Whether `resource`'s host copy was filled here: no list still brings what
/// it shows.
pub(crate) fn there(resource: This) -> bool {
    crate::resource::made_copy(resource).is_some_and(|copy| is_done(&copy.ahead))
}

/// Whether [`HostTexture::ahead`] says its copy has run here.
pub(crate) fn is_done(state: &AtomicU8) -> bool {
    state.load(std::sync::atomic::Ordering::Acquire) == DONE
}

/// The state of [`HostTexture::ahead`] of a new host copy.
pub(crate) fn fresh() -> AtomicU8 {
    AtomicU8::new(NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests here share `ON_THEIR_WAY`, `BYTES` and `OUT`: one at a time.
    fn serial() -> MutexGuard<'static, ()> {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A fresh 128x128 BC7 placed texture of eight levels and its host copy.
    fn placed(fill: u8) -> Option<(This, Arc<HostTexture>)> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        crate::host::host()?;
        let desc = [3u32, 0, 0, 0, 128, 0, 128, 0x8_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays for the test.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { std::ptr::write_bytes(at, fill, whole) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        crate::pool::fresh(&copy.texture).then_some((texture, copy))
    }

    /// A copy that did not run gives the texture back to the lists: not
    /// there, not uploaded, its bytes no longer on their way, nothing that
    /// waited for it (or asks later) called, and its submission not noted.
    #[test]
    fn failed_finish_reverts_state_and_suppresses_callbacks() {
        use std::sync::atomic::AtomicBool;
        let _serial = serial();
        let bytes = BYTES.load(Relaxed);
        let Some((texture, copy)) = placed(0x3c) else { return };
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        job.then(move || flag.store(true, Release));
        // As [`send`] counts it, without a worker taking it.
        *OUT.0.lock().unwrap() += 1;
        finish(vec![job.clone()], false);
        let flag = ran.clone();
        job.then(move || flag.store(true, Release));
        assert!(!ran.load(Acquire), "callbacks of a failed copy must never run");
        assert!(!there(texture));
        assert_eq!(copy.ahead.load(Acquire), LISTED);
        assert!(!job.staging.uploaded.load(Relaxed));
        assert!(job.staging.dirty.load(Relaxed));
        assert_eq!(BYTES.load(Relaxed), bytes);
        assert_eq!(copy.sent_submission(), 0, "a failed copy carried no upload");
        assert_eq!(drain(), 0);
        assert!(wait_idle(std::time::Instant::now() + std::time::Duration::from_secs(1)));
        assert!(claim(texture, 0, u64::MAX).is_none());
    }

    /// An asking that finds a host copy taken, its staging still being made,
    /// waits until that is given up (or its job is on its way).
    #[test]
    fn wait_known_waits_for_pending_reservation_to_clear() {
        let _serial = serial();
        let key = u64::MAX - 7;
        ON_THEIR_WAY.lock().unwrap().push((key, None));
        let clear = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let mut way = ON_THEIR_WAY.lock().unwrap();
            way.retain(|(serial, _)| *serial != key);
            LANDED.notify_all();
        });
        let started = std::time::Instant::now();
        let way = ON_THEIR_WAY.lock().unwrap();
        assert!(wait_known(way, key).is_none());
        let waited = started.elapsed();
        clear.join().unwrap();
        assert!(waited >= std::time::Duration::from_millis(100), "returned after {waited:?}, before it cleared");
        assert!(waited < std::time::Duration::from_millis(900), "returned after {waited:?}: missed the wake-up");
        assert!(ON_THEIR_WAY.lock().unwrap().iter().all(|(serial, _)| *serial != key));
    }

    /// A list that finds the texture taken while its staging is still being
    /// made waits for that, and is let go when it is given up: the texture
    /// is then the lists', and nothing of it is on its way.
    #[test]
    fn listed_waits_for_a_pending_reservation() {
        let _serial = serial();
        let Some((_texture, copy)) = placed(0x77) else { return };
        let in_flight = IN_FLIGHT.load(Acquire);
        let guard = {
            let mut way = ON_THEIR_WAY.lock().unwrap();
            assert_eq!(copy.ahead.compare_exchange(NONE, PENDING, AcqRel, Acquire), Ok(NONE));
            way.push((copy.serial, None));
            IN_FLIGHT.store(way.len(), Release);
            PendingGuard { copy: &copy, armed: true }
        };
        assert_eq!(IN_FLIGHT.load(Acquire), in_flight + 1);
        let (told, heard) = std::sync::mpsc::channel();
        let list = {
            let copy = copy.clone();
            std::thread::spawn(move || {
                listed(&copy);
                told.send(copy.ahead.load(Acquire)).unwrap();
            })
        };
        assert!(heard.recv_timeout(std::time::Duration::from_millis(150)).is_err(), "listed() did not wait");
        let dropped = std::time::Instant::now();
        drop(guard);
        assert_eq!(heard.recv_timeout(std::time::Duration::from_secs(2)), Ok(LISTED));
        assert!(dropped.elapsed() < std::time::Duration::from_millis(800), "listed() missed the wake-up");
        list.join().unwrap();
        assert_eq!(IN_FLIGHT.load(Acquire), in_flight);
        assert!(ON_THEIR_WAY.lock().unwrap().iter().all(|(serial, _)| *serial != copy.serial));
    }

    /// The texels of a placed texture arrive by the copy queue, all levels of
    /// them, and what waits for them is called then; a second asking finds the
    /// first on its way, and a later one is the list's.
    #[test]
    fn a_placed_texture_is_filled_ahead_of_the_lists() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let _serial = serial();
        let Some(host) = crate::host::host() else { return };
        // 256x256 BC7, nine levels.
        let desc = [3u32, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { (0..whole).for_each(|i| at.add(i).write((i * 13 + i / 509) as u8)) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        if !crate::pool::fresh(&copy.texture) {
            return;
        }
        assert!(!there(texture));
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let (told, heard) = std::sync::mpsc::channel();
        let also = told.clone();
        let Some(Taken::Known(same)) = claim(texture, 0, u64::MAX) else { panic!("not known") };
        assert!(Arc::ptr_eq(&job, &same));
        job.then(move || told.send(1).unwrap());
        same.then(move || also.send(2).unwrap());
        send(&job);
        let wait = std::time::Duration::from_secs(20);
        assert_eq!((heard.recv_timeout(wait), heard.recv_timeout(wait)), (Ok(1), Ok(2)));
        assert!(there(texture) && claim(texture, 0, u64::MAX).is_none());
        // Level 0 as the card has it, and as the layout says.
        let layout = crate::resource::texture_memory(texture)
            .and_then(|(_, d)| crate::resource::texture_layout(&d).map(|t| t.planes[0].layout.clone()))
            .unwrap();
        let (pitch, rows) = (1024usize, 64usize);
        let mut expected = vec![0u8; pitch * rows];
        // SAFETY: the memory above.
        let tiled = unsafe { std::slice::from_raw_parts(at, whole) };
        layout.detile(tiled, 0, 0, &mut expected, pitch, pitch * rows).unwrap();
        let back = host.read_back_buffer((pitch * rows) as u64).unwrap();
        let list = host.new_list().unwrap();
        list.close();
        list.reset();
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(98),
                Width: 256,
                Height: 256,
                Depth: 1,
                RowPitch: pitch as u32,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&back) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list, live resources; the mapping spans the buffer.
        unsafe {
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let seen = std::slice::from_raw_parts(data.cast::<u8>(), pitch * rows);
            assert!(seen == expected.as_slice(), "level 0's blocks");
            back.Unmap(0, None);
        }
    }

    #[test]
    fn drain_waits_until_then_callbacks_have_run() {
        use std::sync::atomic::AtomicBool;
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let _serial = serial();
        let Some(_host) = crate::host::host() else { return };
        let desc = [3u32, 0, 0, 0, 128, 0, 128, 0x8_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays for the test.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { std::ptr::write_bytes(at, 0x5a, whole) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        if !crate::pool::fresh(&copy.texture) {
            return;
        }
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        job.then(move || flag.store(true, std::sync::atomic::Ordering::Release));
        send(&job);
        assert!(drain() >= 1);
        assert!(ran.load(std::sync::atomic::Ordering::Acquire), "job.then callback must run before drain() returns");
        assert_eq!(drain(), 0);
    }
}

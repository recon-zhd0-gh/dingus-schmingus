//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`larp run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`larp run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// What class of card the adapter is, by the dedicated memory it reports
/// ([`class_from_dedicated`]): the process-VRAM ceiling the run is kept
/// under ([`ceiling_for`]). Derived from `DXGI_ADAPTER_DESC1`'s
/// `DedicatedVideoMemory` ([`crate::host::Host::dedicated_video_memory`]),
/// never from the GPU's name — the 12-GB-card requirement (process VRAM
/// <= 11 GiB) is a ceiling on the run, not a fact about the card it runs
/// on, so the class says what the ceiling is and the override
/// ([`vram_override`]) says to run under a smaller card's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CardClass {
    /// A 16 GiB-class card: at least 15 GiB dedicated.
    SixteenGiB,
    /// A 12 GiB-class card: at least 11.5 GiB dedicated.
    TwelveGiB,
    /// A 10 GiB-class card: below that.
    TenGiB,
}

/// The class of a card with `dedicated_bytes` of dedicated memory. 0 (a
/// software or unreporting adapter — the host's selection already filters
/// the software and remote flags, but a hybrid-GPU fallback can still
/// report none): the defined fallback is the loosest class, so the ceiling
/// never binds tighter than the system's own budget and today's behavior
/// is kept. Pure, for the tests.
pub(crate) fn class_from_dedicated(dedicated_bytes: u64) -> CardClass {
    if dedicated_bytes == 0 {
        return CardClass::SixteenGiB;
    }
    if dedicated_bytes >= (15 << 30) {
        CardClass::SixteenGiB
    } else if dedicated_bytes >= (23 << 29) {
        // 11.5 GiB.
        CardClass::TwelveGiB
    } else {
        CardClass::TenGiB
    }
}

/// The process-VRAM ceiling for `class`: 12 / 11 / 9 GiB. Pure, for the
/// tests.
pub(crate) fn ceiling_for(class: CardClass) -> u64 {
    match class {
        CardClass::SixteenGiB => 12 << 30,
        CardClass::TwelveGiB => 11 << 30,
        CardClass::TenGiB => 9 << 30,
    }
}

/// The least the `LARP_VRAM_BUDGET_MIB` override takes, in MiB.
const VRAM_BUDGET_MIB_LEAST: u64 = 1024;

/// Parses `LARP_VRAM_BUDGET_MIB` (in the shape of
/// `LARP_HOST_MEM_BUDGET_MIB`) to a ceiling in bytes: whole MiB — a
/// sub-MiB fraction is floored — clamped up to [`VRAM_BUDGET_MIB_LEAST`];
/// 0, non-numeric and past `u64` are rejected (`None`, said with a warn
/// where it is read). Pure, for the tests.
fn parse_vram_budget_mib(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim();
    let mib: f64 = raw.parse().ok()?;
    if !mib.is_finite() || mib <= 0.0 {
        return None;
    }
    // Past what a MiB shift can hold is rejected before the cast (the
    // float-to-int cast saturates, it does not fail).
    if mib > (u64::MAX >> 20) as f64 {
        return None;
    }
    let mib = mib.floor() as u64;
    if mib == 0 {
        return None;
    }
    mib.max(VRAM_BUDGET_MIB_LEAST).checked_shl(20)
}

/// The override in bytes, read once: the ceiling the run is kept under
/// whatever the card is. `None`: unset or nonsense (warned once, ignored).
static VRAM_BUDGET: OnceLock<Option<u64>> = OnceLock::new();

fn vram_override() -> Option<u64> {
    *VRAM_BUDGET.get_or_init(|| {
        let raw = larp_core::bench::env_var("LARP_VRAM_BUDGET_MIB", "VICTORY_VRAM_BUDGET_MIB");
        let Some(bytes) = parse_vram_budget_mib(raw.as_deref()) else {
            if raw.is_some() {
                tracing::warn!("card memory: LARP_VRAM_BUDGET_MIB is not a whole MiB count; ignored");
            }
            return None;
        };
        let dedicated = crate::host::host_if_initialized().map_or(0, |h| h.dedicated_video_memory());
        if dedicated != 0 && bytes > dedicated {
            tracing::warn!(
                "card memory: LARP_VRAM_BUDGET_MIB's {} MB is above the card's {} MB dedicated memory; allowed",
                bytes >> 20,
                dedicated >> 20
            );
        }
        tracing::info!("card memory: budget {} MB (LARP_VRAM_BUDGET_MIB) is the ceiling the run is kept under", bytes >> 20);
        Some(bytes)
    })
}

/// Whether `LARP_VRAM_BUDGET_MIB` sets the ceiling the run is kept under
/// (the benchmark's summary gates the VRAM peak on it only then, so a
/// default run is unchanged).
pub(crate) fn vram_budget_forced() -> bool {
    vram_override().is_some()
}

/// The effective ceiling in bytes for this run: the override where it is
/// set, else [`ceiling_for`] of the selected adapter's class (0 dedicated
/// before a host is made: the loosest class, so the ceiling never binds
/// before the card is known). Never a one-shot `QueryVideoMemoryInfo`
/// budget sample — the system's budget moves by hundreds of MB while a
/// title runs.
pub(crate) fn vram_ceiling() -> u64 {
    vram_override().unwrap_or_else(|| {
        ceiling_for(class_from_dedicated(
            crate::host::host_if_initialized().map_or(0, |h| h.dedicated_video_memory()),
        ))
    })
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower, or
    /// the override's where `LARP_VRAM_BUDGET_MIB` is set (then it forces
    /// the ceiling whatever the system's and the card's are).
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
    /// The effective ceiling the run is kept under ([`vram_ceiling`]): the
    /// override where set, else the card class's. The ladder sheds at it
    /// and re-arms [`REARM_MARGIN`] below it ([`CeilingHysteresis`]); with
    /// no override the consumers of `budget` and `target` are unchanged.
    pub(crate) ceiling: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a sixteenth of
    /// it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        self.budget.saturating_sub((self.budget / 16).max(MARGIN_LEAST))
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The margin below the ceiling at which the card-side shed ladder re-arms
/// after it shed at the ceiling ([`CeilingHysteresis`]): the use must fall
/// this far back before the ladder sheds again, so it cannot oscillate at
/// the ceiling. The same band as the spare heaps' hysteresis
/// ([`SPARE_HYSTERESIS_BYTES`]), whose hold and cooldown constants the
/// governor's are extended rather than replaced.
const REARM_MARGIN: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// The ceiling hysteresis of the card-side shed ladder: sheds once the use
/// passes the ceiling, and re-arms only once the use is [`REARM_MARGIN`]
/// below it — in the band between it holds, so the ladder cannot oscillate
/// at the ceiling. Pure state (a flag), so identical figures reproduce
/// identical shed sequences.
#[derive(Debug, Clone, Copy)]
struct CeilingHysteresis {
    armed: bool,
}

impl CeilingHysteresis {
    /// Armed to start: the first pass over the ceiling sheds at once.
    const fn new() -> Self {
        Self { armed: true }
    }

    /// Updates with this look's `used` against the `ceiling`; `true` where
    /// the ladder may shed now.
    fn update(&mut self, used: u64, ceiling: u64) -> bool {
        if used >= ceiling || used.saturating_add(REARM_MARGIN) <= ceiling {
            self.armed = true;
        } else {
            self.armed = false;
        }
        self.armed
    }
}

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
    spares: usize,
    governor: DynamicGovernor,
    armed: CeilingHysteresis,
}

static LOOK: Mutex<Look> = Mutex::new(Look {
    frame: 0,
    at: None,
    figures: None,
    heaps: 0,
    spares: SPARES_TIGHT,
    governor: DynamicGovernor::new(),
    armed: CeilingHysteresis::new(),
});

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none,
/// or no host is made yet (the frame line's telemetry asks too, and must
/// not make one).
fn look() -> (Option<Figures>, u64) {
    // Before the look is kept: a later caller with a host gets its own.
    let Some(host) = crate::host::host_if_initialized() else {
        return (None, 0);
    };
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    let ceiling = vram_ceiling();
    let forced = vram_override();
    l.figures = host.video_memory().map(|[system, used, ..]| Figures {
        // The override forces the ceiling whatever the system's and the
        // card's are (warned above the dedicated segment); with none, the
        // budget is exactly as it was, so every consumer of `budget` and
        // `target` is bit-identical to before.
        budget: forced.unwrap_or(if asked == 0 { system } else { system.min(asked) }),
        system,
        used,
        ceiling,
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    PLACED_SINCE.store(0, Relaxed);
    let now = Instant::now();
    (l.frame, l.at) = (frame, Some(now));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    if let Some(f) = l.figures {
        // The peak the line and the summary report against the ceiling.
        USED_PEAK.fetch_max(f.used, Relaxed);
    }
    let figures = l.figures;
    let heaps = l.heaps;
    // The ceiling hysteresis gates the spare ladder only where the
    // override is set (the 12-GB-card emulation): the ladder sheds at the
    // ceiling and re-arms [`REARM_MARGIN`] below it, so it cannot
    // oscillate there. Without the override the spare band's own
    // hysteresis runs exactly as before.
    let armed = match (forced.is_some(), figures) {
        (true, Some(f)) => l.armed.update(f.used, f.ceiling),
        _ => true,
    };
    let next_spares = if armed {
        spare_blocks_with_hysteresis(figures, l.spares)
    } else {
        l.spares
    };
    let spares_shed = l.spares.saturating_sub(next_spares);
    l.spares = next_spares;
    let gov_change = if dynamic_vram_enabled() && TEXTURE_DROP_PLACED.load(Relaxed) {
        l.governor.step(figures, now)
    } else {
        None
    };
    drop(l);
    if let Some((old, new, reason)) = gov_change {
        AUTO_TEXTURE_DROP.store(u64::from(new), Relaxed);
        // The step is said to the card-side shed log (the bytes come back
        // as the title streams coarser, so the step itself says 0).
        crate::vram_budget::note(
            crate::vram_budget::Source::TextureDropStep,
            Class::TitleDemand,
            0,
        );
        tracing::info!(
            old_drop = old,
            new_drop = new,
            used_mb = figures.map_or(0, |f| f.used >> 20),
            target_mb = figures.map_or(0, |f| f.target() >> 20),
            budget_mb = figures.map_or(0, |f| f.budget >> 20),
            "card memory: dynamic VRAM texture drop {old} -> {new} ({reason})"
        );
    }
    crate::texheap::keep_spares(next_spares);
    if spares_shed > 0 {
        // The estimate: the drop in the kept count times a heap's bytes
        // (the shim's own release count is not reported back; at most
        // `MAX_SHED_PER_TICK` oldest empty heaps go per tick).
        crate::vram_budget::note(
            crate::vram_budget::Source::HeapSpareRelease,
            Class::Cache,
            (spares_shed as u64) * crate::texheap::block_size(),
        );
    }
    // The host's memory budget's ladder rides the same per-frame look
    // (`crate::host_mem_budget::tick`): throttled, idle it costs one
    // comparison; over its target it sheds on this (presenting) thread.
    crate::host_mem_budget::tick();
    (figures, heaps)
}

/// Maximum empty heaps kept per streamed-texture pool (`<= 768 MiB` at
/// `64 MiB` per block), scaled down dynamically as target headroom shrinks.
pub(crate) const SPARES_ROOM: usize = 12;
/// Minimum empty heaps kept per pool when use exceeds target, headroom is
/// tight, or the system reports no figures.
pub(crate) const SPARES_TIGHT: usize = 2;
/// Hysteresis band required before lowering an already-raised spare count.
const SPARE_HYSTERESIS_BYTES: u64 = 256 << 20;

/// Computes the unbuffered target spare count for `figures` by scaling
/// linearly with half of available target headroom (`<= 768 MiB` per pool).
pub(crate) fn spare_blocks(figures: Option<Figures>) -> usize {
    match figures {
        Some(f) if f.used <= f.target() => {
            let headroom = f.target().saturating_sub(f.used);
            ((headroom / 2 / crate::texheap::block_size()) as usize).clamp(SPARES_TIGHT, SPARES_ROOM)
        }
        _ => SPARES_TIGHT,
    }
}

/// Updates the spare block target with a `256 MiB` hysteresis band before
/// lowering from `current`, while raising immediately when headroom grows.
pub(crate) fn spare_blocks_with_hysteresis(figures: Option<Figures>, current: usize) -> usize {
    let raw = spare_blocks(figures);
    if raw >= current {
        return raw;
    }
    let Some(f) = figures else {
        return SPARES_TIGHT;
    };
    if f.used > f.target() {
        return SPARES_TIGHT;
    }
    let headroom = f.target().saturating_sub(f.used);
    let padded = (((headroom + SPARE_HYSTERESIS_BYTES) / 2 / crate::texheap::block_size()) as usize)
        .clamp(SPARES_TIGHT, SPARES_ROOM);
    if padded < current { padded } else { current }
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// Last available sample for logging. Calling look here could refresh the
/// budget and reset the allocation counters just to produce a report.
pub(crate) fn last_figures() -> Option<Figures> {
    LOOK.try_lock().ok()?.figures
}

/// The texture detail the player asked for (`larp_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/larp` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static USER_TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);
/// Dynamic texture-detail drop managed by [`DynamicGovernor`] (`0..=2`).
static AUTO_TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: AtomicBool = AtomicBool::new(false);

static DYNAMIC_VRAM_ON: OnceLock<bool> = OnceLock::new();

const HARD_OVER_BUDGET_HOLD: Duration = Duration::from_secs(2);
const HARD_OVER_BUDGET_COOLDOWN: Duration = Duration::from_secs(4);
const SOFT_OVER_TARGET_HOLD: Duration = Duration::from_secs(5);
const SOFT_OVER_TARGET_COOLDOWN: Duration = Duration::from_secs(6);
const RECOVERY_HOLD: Duration = Duration::from_secs(15);
const RECOVERY_COOLDOWN: Duration = Duration::from_secs(10);
const RECOVERY_MARGIN_MIN: u64 = 512 << 20;
const RECOVERY_MARGIN_MAX: u64 = 1024 << 20;

/// Pure hysteresis state machine driving [`AUTO_TEXTURE_DROP`] from live DXGI
/// VRAM pressure without stepping the title's stream pool budget mid-world.
#[derive(Debug, Clone, Copy)]
struct DynamicGovernor {
    level: u32,
    over_budget_since: Option<Instant>,
    over_target_since: Option<Instant>,
    under_recovery_since: Option<Instant>,
    last_change: Option<Instant>,
}

impl DynamicGovernor {
    const fn new() -> Self {
        Self {
            level: 0,
            over_budget_since: None,
            over_target_since: None,
            under_recovery_since: None,
            last_change: None,
        }
    }

    fn reset_sustained(&mut self) {
        self.over_budget_since = None;
        self.over_target_since = None;
        self.under_recovery_since = None;
    }

    fn cooldown_elapsed(&self, now: Instant, cooldown: Duration) -> bool {
        self.last_change
            .is_none_or(|last| now.saturating_duration_since(last) >= cooldown)
    }

    fn step(
        &mut self,
        figures: Option<Figures>,
        now: Instant,
    ) -> Option<(u32, u32, &'static str)> {
        let Some(f) = figures.filter(|f| f.budget > 0) else {
            self.reset_sustained();
            return None;
        };

        let target = f.target();
        if f.used > f.budget {
            self.under_recovery_since = None;
            self.over_target_since.get_or_insert(now);
            let since = *self.over_budget_since.get_or_insert(now);
            if self.level < MOST_TEXTURE_DROP
                && now.saturating_duration_since(since) >= HARD_OVER_BUDGET_HOLD
                && self.cooldown_elapsed(now, HARD_OVER_BUDGET_COOLDOWN)
            {
                let old = self.level;
                self.level += 1;
                self.reset_sustained();
                self.last_change = Some(now);
                return Some((old, self.level, "over DXGI budget"));
            }
            return None;
        }

        if f.used > target {
            self.over_budget_since = None;
            self.under_recovery_since = None;
            let since = *self.over_target_since.get_or_insert(now);
            if self.level < MOST_TEXTURE_DROP
                && now.saturating_duration_since(since) >= SOFT_OVER_TARGET_HOLD
                && self.cooldown_elapsed(now, SOFT_OVER_TARGET_COOLDOWN)
            {
                let old = self.level;
                self.level += 1;
                self.reset_sustained();
                self.last_change = Some(now);
                return Some((old, self.level, "sustained over VRAM target"));
            }
            return None;
        }

        self.over_budget_since = None;
        self.over_target_since = None;
        let recovery_margin = (f.budget / 6).clamp(RECOVERY_MARGIN_MIN, RECOVERY_MARGIN_MAX);
        if f.used.saturating_add(recovery_margin) <= f.budget {
            if self.level > 0 {
                let since = *self.under_recovery_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= RECOVERY_HOLD
                    && self.cooldown_elapsed(now, RECOVERY_COOLDOWN)
                {
                    let old = self.level;
                    self.level -= 1;
                    self.under_recovery_since = None;
                    self.last_change = Some(now);
                    return Some((old, self.level, "VRAM headroom recovered"));
                }
            } else {
                self.under_recovery_since = None;
            }
        } else {
            // Neutral band (`<= target`, headroom < recovery_margin): hold steady.
            self.under_recovery_since = None;
        }
        None
    }
}

fn dynamic_vram_flag(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    })
}

/// Whether the dynamic DXGI VRAM pressure governor (`LARP_DYNAMIC_VRAM`) is enabled.
/// Enabled by default when unset; `0` / `false` / `off` / `no` disables it.
pub fn dynamic_vram_enabled() -> bool {
    *DYNAMIC_VRAM_ON.get_or_init(|| {
        let on = dynamic_vram_flag(std::env::var("LARP_DYNAMIC_VRAM").ok().as_deref());
        if !on {
            tracing::info!("card memory: dynamic VRAM pressure governor disabled (LARP_DYNAMIC_VRAM=0)");
        }
        on
    })
}

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if USER_TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

fn combine_texture_drop(user: u64, auto: u64) -> u32 {
    user.max(auto).min(u64::from(MOST_TEXTURE_DROP)) as u32
}

/// The levels below the title's choice; read at every band the title
/// chooses (`max(user, auto)` clamped to `0..=2`).
pub fn texture_drop() -> u32 {
    combine_texture_drop(
        USER_TEXTURE_DROP.load(Relaxed),
        AUTO_TEXTURE_DROP.load(Relaxed),
    )
}

/// Dynamic texture-detail drop currently requested by the VRAM pressure governor (`0..=2`).
pub fn auto_texture_drop() -> u32 {
    AUTO_TEXTURE_DROP
        .load(Relaxed)
        .min(u64::from(MOST_TEXTURE_DROP)) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        larp_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. With no figures, they may.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return true };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    f.used + grown + bytes <= f.target()
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    reserve_placement(&PLACED_SINCE, f.used, f.budget / 10 * 8, bytes)
}

fn reserve_placement(placed: &AtomicU64, used: u64, limit: u64, bytes: u64) -> bool {
    placed.fetch_update(Relaxed, Relaxed, |current| {
        let next = current.checked_add(bytes)?;
        (next <= limit.checked_sub(used)?).then_some(next)
    }).is_ok()
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): on a card whose
/// budget is under [`SHARE_UNDER`]. Sharing saves memory and nothing else,
/// so a card with room keeps a host copy of its own for each resource.
/// `LARP_ALIAS_SHARE=1` or `0` says it for the run, whatever the card.
pub(crate) fn share_pool() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("LARP_ALIAS_SHARE").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None => figures().is_some_and(|f| *BY_BUDGET.get_or_init(|| should_share_for_budget(f.budget))),
    })
}

fn should_share_for_budget(budget: u64) -> bool {
    budget < SHARE_UNDER
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): 10-12 GB cards (~10.5 GiB DXGI budget) share host
/// copies to reclaim ~600-1,170 MiB of duplicate VRAM while 16 GB+ cards
/// keep separate copies.
const SHARE_UNDER: u64 = 12 << 30;

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
/// Textures refused or placed past the ceiling since the last line.
pub(crate) const OOM_TEX: usize = 9;
const COUNTS: usize = 10;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// The peak of the card's own memory in use since the run began (what the
/// line and the summary report against the ceiling).
static USED_PEAK: AtomicU64 = AtomicU64::new(0);
/// Textures refused or placed past the ceiling since the run began
/// (cumulative; the line counts them per interval with [`OOM_TEX`]).
static OOM_TOTAL: AtomicU64 = AtomicU64::new(0);

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// Counts `n` textures refused or placed past the ceiling.
pub(crate) fn add_oom_tex(n: u64) {
    add(OOM_TEX, n);
    OOM_TOTAL.fetch_add(n, Relaxed);
}

/// The textures refused or placed past the ceiling since the run began
/// (the benchmark's summary reports it as `oom_textures`).
pub(crate) fn oom_textures() -> u64 {
    OOM_TOTAL.load(Relaxed)
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all, spare]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB, {spare} of them empty and kept, {} MB in heaps of one texture",
            mb(crate::texheap::block_size()),
            mb(all.saturating_sub(pooled))
        )
    });
    let dyn_note = match auto_texture_drop() {
        0 => String::new(),
        n => format!("; dynamic VRAM texture drop -{n}"),
    };
    let peak = USED_PEAK.load(Relaxed);
    let (shed_events, shed_bytes) = crate::vram_budget::totals();
    let ceiling_note = format!(
        "; the ceiling {} MB: the use peaked {} MB ({}); since the last line: {} textures refused or past it; \
         card-side sheds: {} events, {} MB reclaimed",
        mb(f.ceiling),
        mb(peak),
        if peak > f.ceiling {
            format!("{} MB over it", mb(peak - f.ceiling))
        } else {
            format!("{} MB under it", mb(f.ceiling - peak))
        },
        c[OOM_TEX],
        shed_events,
        mb(shed_bytes),
    );
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB{dyn_note}{ceiling_note}",
        mb(f.target()),
        mb(f.budget),
        if vram_budget_forced() {
            " (LARP_VRAM_BUDGET_MIB)"
        } else if f.budget < f.system {
            " (--card-budget)"
        } else {
            ""
        },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Figures, SHARE_UNDER, SPARES_ROOM, SPARES_TIGHT, should_share_for_budget, spare_blocks,
        spare_blocks_with_hysteresis,
    };

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    fn figures(budget: u64, used: u64) -> Option<Figures> {
        Some(Figures {
            budget,
            system: budget,
            used,
            ceiling: budget,
        })
    }

    #[test]
    fn card_class_and_ceiling_follow_the_dedicated_segment() {
        use super::{CardClass, ceiling_for, class_from_dedicated};
        // The thresholds, and just below and above each.
        assert_eq!(class_from_dedicated(16 * GB), CardClass::SixteenGiB);
        assert_eq!(class_from_dedicated(15 * GB), CardClass::SixteenGiB);
        assert_eq!(class_from_dedicated(15 * GB - 1), CardClass::TwelveGiB);
        assert_eq!(class_from_dedicated(12 * GB), CardClass::TwelveGiB);
        assert_eq!(class_from_dedicated(23 * (GB / 2)), CardClass::TwelveGiB); // 11.5 GiB.
        assert_eq!(class_from_dedicated(23 * (GB / 2) - 1), CardClass::TenGiB);
        assert_eq!(class_from_dedicated(10 * GB), CardClass::TenGiB);
        // 0 (unreported: a software or hybrid-GPU fallback): the defined
        // fallback keeps today's behavior — the loosest class, so the
        // ceiling never binds tighter than the system's own budget.
        assert_eq!(class_from_dedicated(0), CardClass::SixteenGiB);
        // The ceilings are exactly 12 / 11 / 9 GiB.
        assert_eq!(ceiling_for(CardClass::SixteenGiB), 12 * GB);
        assert_eq!(ceiling_for(CardClass::TwelveGiB), 11 * GB);
        assert_eq!(ceiling_for(CardClass::TenGiB), 9 * GB);
    }

    #[test]
    fn the_vram_override_is_whole_mib_clamped_and_nonsense_is_rejected() {
        use super::parse_vram_budget_mib;
        // The 12-GB-card scenario: 11264 MiB is taken as it stands.
        assert_eq!(parse_vram_budget_mib(Some("11264")), Some(11264 * MB));
        assert_eq!(parse_vram_budget_mib(Some(" 11264 ")), Some(11264 * MB));
        // Below 1 GiB is clamped up to it.
        assert_eq!(parse_vram_budget_mib(Some("512")), Some(1024 * MB));
        // A sub-MiB fraction is floored to whole MiB.
        assert_eq!(parse_vram_budget_mib(Some("2048.9")), Some(2048 * MB));
        // Nonsense: unset, 0, fractions that floor to 0, non-numeric,
        // and past `u64` (the shift would overflow) are rejected.
        assert_eq!(parse_vram_budget_mib(None), None);
        assert_eq!(parse_vram_budget_mib(Some("")), None);
        assert_eq!(parse_vram_budget_mib(Some("0")), None);
        assert_eq!(parse_vram_budget_mib(Some("0.5")), None);
        assert_eq!(parse_vram_budget_mib(Some("lots")), None);
        assert_eq!(parse_vram_budget_mib(Some("-11264")), None);
        assert_eq!(parse_vram_budget_mib(Some("18446744073709551615")), None);
    }

    #[test]
    fn the_ceiling_ladder_sheds_at_the_ceiling_and_rearms_a_margin_below() {
        use super::{REARM_MARGIN, CeilingHysteresis};
        let ceiling = 11 * GB;
        let mut armed = CeilingHysteresis::new();
        // At and over the ceiling: it sheds.
        assert!(armed.update(ceiling, ceiling));
        assert!(armed.update(ceiling + 1, ceiling));
        // A hair below the ceiling: it holds — the shed that brought the
        // use here must not re-shed at once (no oscillation).
        assert!(!armed.update(ceiling - 1, ceiling));
        assert!(!armed.update(ceiling - REARM_MARGIN + 1, ceiling));
        // At the re-arm point (ceiling - the margin) and below: re-armed,
        // without oscillation.
        assert!(armed.update(ceiling - REARM_MARGIN, ceiling));
        assert!(armed.update(ceiling - REARM_MARGIN - 1024 * MB, ceiling));
        // Over the ceiling again: it sheds at once.
        assert!(armed.update(ceiling + 1, ceiling));
    }

    #[test]
    fn the_ladder_sheds_ahead_of_a_source_that_fails_at_the_ceiling() {
        // A stub figure source climbing to the emulated 11 GiB ceiling:
        // the armed ladder gives its heaps back at the target the ceiling
        // derives — ahead of the ceiling — and once the use is back in the
        // band below, the ladder holds; a texture refused AT the ceiling
        // (an OOM) never has to be observed. Two identical runs of the
        // figures reproduce identical ladder decisions.
        use super::{REARM_MARGIN, CeilingHysteresis};
        let ceiling = 11 * GB;
        let f = |used: u64| {
            Some(Figures {
                budget: ceiling,
                system: ceiling,
                used,
                ceiling,
            })
        };
        let target = f(0).unwrap().target();
        let run = |used: &[u64]| {
            let mut armed = CeilingHysteresis::new();
            let mut spares = SPARES_ROOM;
            let mut shed_ahead = false;
            let mut oom = 0u64;
            for &u in used {
                let shed = armed.update(u, ceiling);
                spares = if shed {
                    spare_blocks_with_hysteresis(f(u), spares)
                } else {
                    spares
                };
                if u > target && spares < SPARES_ROOM {
                    shed_ahead = true;
                }
                // A texture at the ceiling counts as refused only where the
                // ladder never gave a heap back ahead of it.
                if u >= ceiling && spares == SPARES_ROOM {
                    oom += 1;
                }
            }
            (spares, oom, shed_ahead)
        };
        let seq = [
            target + MB,
            ceiling - 300 * MB,
            ceiling,
            ceiling - MB,
            ceiling - REARM_MARGIN - MB,
        ];
        let (spares, oom, shed_ahead) = run(&seq);
        assert!(
            shed_ahead,
            "the ladder gave heaps back past the target, ahead of the ceiling"
        );
        assert_eq!(spares, SPARES_TIGHT, "the ladder gave its heaps back ahead of the ceiling");
        assert_eq!(oom, 0, "the ladder shed before the ceiling was ever reached");
        assert_eq!((spares, oom, shed_ahead), run(&seq), "identical figures: identical decisions");
    }

    #[test]
    fn spare_count_scales_dynamically_with_headroom_and_caps_at_12() {
        // Large headroom caps at SPARES_ROOM (12 blocks = 768 MiB per pool, never 4 GiB).
        assert_eq!(SPARES_ROOM, 12);
        let f_room = figures(16 * GB, 8 * GB);
        assert_eq!(spare_blocks(f_room), SPARES_ROOM);

        // Partial headroom scales proportionally (half headroom / 64 MiB).
        let target = figures(8 * GB, 0).unwrap().target();
        assert_eq!(spare_blocks(figures(8 * GB, target - 1024 * MB)), 8);
        assert_eq!(spare_blocks(figures(8 * GB, target - 512 * MB)), 4);
        assert_eq!(spare_blocks(figures(8 * GB, target - 256 * MB)), SPARES_TIGHT);
    }

    #[test]
    fn few_heaps_are_kept_once_the_use_passes_the_target_or_without_figures() {
        let target = figures(16 * GB, 0).unwrap().target();
        assert_eq!(spare_blocks(figures(16 * GB, target)), SPARES_TIGHT);
        assert_eq!(spare_blocks(figures(16 * GB, target + 1)), SPARES_TIGHT);
        assert_eq!(spare_blocks(figures(16 * GB, 16 * GB)), SPARES_TIGHT);
        assert_eq!(spare_blocks(None), SPARES_TIGHT);
    }

    #[test]
    fn hysteresis_holds_spares_within_256mib_band_and_lowers_past_it() {
        let target = figures(16 * GB, 0).unwrap().target();
        // Start with 12 spares at ample headroom.
        let mut cur = spare_blocks_with_hysteresis(figures(16 * GB, target - 2048 * MB), SPARES_TIGHT);
        assert_eq!(cur, SPARES_ROOM);

        // Dropping headroom from 1536 MiB to 1400 MiB (< 256 MiB past threshold) holds 12.
        cur = spare_blocks_with_hysteresis(figures(16 * GB, target - 1400 * MB), cur);
        assert_eq!(cur, SPARES_ROOM);

        // Dropping >= 256 MiB below threshold lowers smoothly without bouncing back up.
        cur = spare_blocks_with_hysteresis(figures(16 * GB, target - 1270 * MB), cur);
        assert_eq!(cur, 11);
        cur = spare_blocks_with_hysteresis(figures(16 * GB, target - 1350 * MB), cur);
        assert_eq!(cur, 11);

        // Crossing over target immediately drops to SPARES_TIGHT.
        cur = spare_blocks_with_hysteresis(figures(16 * GB, target + 1), cur);
        assert_eq!(cur, SPARES_TIGHT);
    }

    #[test]
    fn alias_share_threshold_covers_12gb_cards_only() {
        assert_eq!(SHARE_UNDER, 12 * GB);
        assert!(should_share_for_budget(10 * GB + 512 * MB));
        assert!(should_share_for_budget(12 * GB - 1));
        assert!(!should_share_for_budget(12 * GB));
        assert!(!should_share_for_budget(16 * GB));
    }

    /// A host-less look keeps nothing: it returns `(None, 0)` before the
    /// LOOK cache, `PLACED_SINCE` and the counters are touched, so a later
    /// caller with a host (may_place, may_grow, pager::lower_budget) is
    /// never served a poisoned `(None, 0)`, and the frame line's telemetry
    /// never makes a host. The host is made once per process: the test is
    /// gated on none being made, and re-checked after the look (another
    /// test on another thread may make one while this runs).
    #[test]
    fn a_host_less_look_keeps_nothing() {
        use std::sync::atomic::Ordering::Relaxed;
        if crate::host::host_if_initialized().is_some() {
            return;
        }
        let kept = |l: &super::Look| {
            (
                l.frame,
                l.at,
                l.figures.map(|f| (f.budget, f.system, f.used)),
                l.heaps,
                l.spares,
            )
        };
        let before =
            kept(&super::LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let placed = super::PLACED_SINCE.load(Relaxed);
        let looks = super::COUNT[super::LOOKS].load(Relaxed);
        let got = super::look();
        assert!(got.0.is_none() && got.1 == 0, "a host-less look: {got:?}");
        if crate::host::host_if_initialized().is_some() {
            return;
        }
        let after =
            kept(&super::LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        assert_eq!(after, before, "the host-less look kept its look");
        assert_eq!(super::PLACED_SINCE.load(Relaxed), placed);
        assert_eq!(super::COUNT[super::LOOKS].load(Relaxed), looks);
    }

    #[test]
    fn only_one_racing_request_can_take_the_last_bytes() {
        use std::sync::atomic::AtomicU64;
        use std::sync::atomic::Ordering::Relaxed;
        use super::reserve_placement;
        let placed = AtomicU64::new(0);
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        reserve_placement(&placed, 16, 24, 8)
                    })
                })
                .collect();
            workers.into_iter().map(|w| usize::from(w.join().unwrap())).sum::<usize>()
        });
        assert_eq!(winners, 1);
        assert_eq!(placed.load(Relaxed), 8);
        assert!(!reserve_placement(&placed, 25, 24, 0));
        assert!(!reserve_placement(&placed, 0, u64::MAX, u64::MAX));
        assert_eq!(placed.load(Relaxed), 8);
    }

    #[test]
    fn user_and_auto_texture_drop_take_maximum_and_clamp_at_two() {
        use super::{
            AUTO_TEXTURE_DROP, MOST_TEXTURE_DROP, USER_TEXTURE_DROP, ask_texture_drop,
            auto_texture_drop, combine_texture_drop, dynamic_vram_flag, texture_drop,
        };
        use std::sync::atomic::Ordering::Relaxed;

        assert!(dynamic_vram_flag(None));
        assert!(dynamic_vram_flag(Some("1")));
        assert!(!dynamic_vram_flag(Some("0")));
        assert!(!dynamic_vram_flag(Some("off")));

        assert_eq!(combine_texture_drop(0, 0), 0);
        assert_eq!(combine_texture_drop(1, 0), 1);
        assert_eq!(combine_texture_drop(0, 1), 1);
        assert_eq!(combine_texture_drop(1, 2), 2);
        assert_eq!(combine_texture_drop(2, 1), 2);
        assert_eq!(combine_texture_drop(99, 0), MOST_TEXTURE_DROP);
        assert_eq!(combine_texture_drop(0, 99), MOST_TEXTURE_DROP);

        ask_texture_drop(1);
        AUTO_TEXTURE_DROP.store(0, Relaxed);
        assert_eq!(auto_texture_drop(), 0);
        assert_eq!(texture_drop(), 1);
        AUTO_TEXTURE_DROP.store(2, Relaxed);
        assert_eq!(auto_texture_drop(), 2);
        assert_eq!(texture_drop(), 2);
        USER_TEXTURE_DROP.store(0, Relaxed);
        AUTO_TEXTURE_DROP.store(0, Relaxed);
        assert_eq!(texture_drop(), 0);
    }

    #[test]
    fn dynamic_governor_steps_up_over_budget_and_enforces_cooldown_and_cap() {
        use super::{DynamicGovernor, MOST_TEXTURE_DROP};
        use std::time::{Duration, Instant};

        let mut gov = DynamicGovernor::new();
        let t0 = Instant::now();
        let budget = 6535 * MB;
        let over_budget = figures(budget, budget + 100 * MB);

        assert_eq!(gov.step(over_budget, t0), None);
        assert_eq!(gov.step(over_budget, t0 + Duration::from_millis(1999)), None);
        assert_eq!(
            gov.step(over_budget, t0 + Duration::from_secs(2)),
            Some((0, 1, "over DXGI budget"))
        );

        let t1 = t0 + Duration::from_secs(2);
        assert_eq!(gov.step(over_budget, t1 + Duration::from_millis(500)), None);
        assert_eq!(gov.step(over_budget, t1 + Duration::from_secs(3)), None);
        assert_eq!(
            gov.step(over_budget, t1 + Duration::from_secs(4)),
            Some((1, 2, "over DXGI budget"))
        );

        let t2 = t1 + Duration::from_secs(4);
        assert_eq!(gov.step(over_budget, t2 + Duration::from_secs(10)), None);
        assert_eq!(gov.level, MOST_TEXTURE_DROP);
    }

    #[test]
    fn dynamic_governor_holds_neutral_band_and_recovers_only_after_15s_headroom() {
        use super::DynamicGovernor;
        use std::time::{Duration, Instant};

        let mut gov = DynamicGovernor::new();
        let t0 = Instant::now();
        let budget = 8 * GB;
        let target = figures(budget, 0).unwrap().target();
        let neutral = figures(budget, target - 128 * MB);
        let recovered = figures(budget, budget - 1100 * MB);

        assert_eq!(gov.step(figures(budget, budget + MB), t0), None);
        assert_eq!(
            gov.step(figures(budget, budget + MB), t0 + Duration::from_secs(2)),
            Some((0, 1, "over DXGI budget"))
        );
        assert_eq!(gov.step(figures(budget, budget + MB), t0 + Duration::from_secs(3)), None);
        assert_eq!(
            gov.step(figures(budget, budget + MB), t0 + Duration::from_secs(6)),
            Some((1, 2, "over DXGI budget"))
        );

        let t1 = t0 + Duration::from_secs(7);
        assert_eq!(gov.step(neutral, t1), None);
        assert_eq!(gov.step(neutral, t1 + Duration::from_secs(60)), None);
        assert_eq!(gov.level, 2);

        let t2 = t1 + Duration::from_secs(61);
        assert_eq!(gov.step(recovered, t2), None);
        assert_eq!(gov.step(recovered, t2 + Duration::from_secs(14)), None);
        assert_eq!(gov.step(neutral, t2 + Duration::from_secs(14) + Duration::from_millis(500)), None);

        let t3 = t2 + Duration::from_secs(15);
        assert_eq!(gov.step(recovered, t3), None);
        assert_eq!(gov.step(recovered, t3 + Duration::from_secs(14)), None);
        assert_eq!(
            gov.step(recovered, t3 + Duration::from_secs(15)),
            Some((2, 1, "VRAM headroom recovered"))
        );

        let t4 = t3 + Duration::from_secs(30);
        assert_eq!(gov.step(recovered, t4), None);
        assert_eq!(
            gov.step(recovered, t4 + Duration::from_secs(15)),
            Some((1, 0, "VRAM headroom recovered"))
        );
        assert_eq!(gov.level, 0);
        assert_eq!(gov.step(None, t4 + Duration::from_secs(16)), None);
        assert_eq!(gov.step(figures(0, 0), t4 + Duration::from_secs(17)), None);
    }
}

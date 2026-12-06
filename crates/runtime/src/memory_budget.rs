// SPDX-License-Identifier: AGPL-3.0-or-later
//! One app-wide memory budget for heavy work (G74, BRK1; design: notes
//! benchmark-results/memb1-2026-11-26/REPORT.md §4).
//!
//! On a 14 GB laptop whose integrated GPU shares the system memory, each of
//! seven admission rules read the memory *now* and decided alone: the step
//! prefetch saw a non-zero hold budget, a Subject run asked for (a click, or
//! a pending Subject layer computed as a photo opens) saw no check at all,
//! the AI work made ahead saw too little — and the allocations followed the
//! decisions by 1–6 s, so none saw what the others were about to take. The
//! sum hit the watchdog (WMEM21: 9 of 9 Subject clicks 10–20 s after Develop
//! opened).
//!
//! Here every heavy consumer *reserves* its estimated peak before it
//! allocates and holds the [`Reservation`] while it runs. The room a new
//! request sees is
//!
//! `available now − floor − Σ unspent part of the reservations held`,
//!
//! where a reservation's unspent part is its estimate minus what the app has
//! grown by since it started (what it allocated is already out of
//! "available"). The **floor** is max(1.5 GB, 10 % of the physical memory)
//! available: the watchdog's bar.
//!
//! Classes, strict priority:
//! - [`Class::Visible`] (P0): the open photo. Never refused; when short, it
//!   cancels speculative work and reclaims. Its frames are recorded with
//!   [`Broker::hold`] (no decision) so what they will allocate counts.
//! - [`Class::Asked`] (P1): what the photographer asked for — a click on
//!   Subject/Sky, opening the masking tools, and the pending AI layers of
//!   the open photo (render correctness). One exclusive P1 at a time. When
//!   the room misses its estimate it waits briefly for the visible photo's
//!   decode and frames (bounded), then cancels speculative work under way
//!   and waits for it to stop (bounded: `CANCEL_WAIT`; what it holds counts
//!   until it is released), reclaims caches from the
//!   [`ledger`](Broker::register_reclaim) (only buffers nothing else holds),
//!   reads the memory again, and if the room still misses the full estimate
//!   runs its *reduced plan* ([`Plan::Reduced`]) rather than wait. A request
//!   that starts only when it fits ([`Request::only_when_it_fits`]: the AI
//!   mask runs) does not start beyond the room at all: it waits
//!   (`Wait::Memory`) until a plan fits (G74/BRK2).
//! - [`Class::Export`] (P2): exports and batch AI (step 2 wires them; the
//!   rule is here): a new unit does not start while a P1 waits or runs, nor
//!   if it would leave less than the click reserve. A P1 only held after its
//!   answer ([`Broker::settle`]) holds back only P2 work that does not pass
//!   answers ([`Request::passes_answers`]: an export's photos do); such work
//!   starts beside it when it fits, and when it does not, the held answer is
//!   asked to yield ([`Broker::answer_yields`], G74/OBJW4).
//! - [`Class::Speculative`] (P3): step prefetch, multi-view decodes, AI masks
//!   and model loads made ahead, the model fetch. Start only when the room
//!   covers their estimate plus the **click reserve** (what a click on
//!   Subject would need on this machine), not while the visible photo works
//!   or a P1 waits; the first to yield (cancellable).
//!
//! Estimates come from the callers (measured numbers, documented there); a
//! reservation that ran alone records its real peak growth, and the next
//! request with the same label uses max(estimate, last measured) — scaled
//! by the pixels of the two when the request says its estimate scales with
//! a photo's pixels ([`Request::per_pixels`]).
//!
//! Pure logic: the readings, the visible photo's state and the release
//! callbacks come from the caller (the app's `memory_broker`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MB: u64 = 1_000_000;
pub const GB: u64 = 1_000_000_000;

/// The least memory left available: the Lenovo recheck's watchdog bar
/// (WMEM18–21 stop the app below 1.5 GB available).
pub const FLOOR_MIN: u64 = 1_500_000_000;

/// The memory a request never takes from the system: max(1.5 GB, 10 % of
/// the physical memory `total`).
pub fn floor(total: u64) -> u64 {
    (total / 10).max(FLOOR_MIN)
}

/// How close to the floor the available memory may come while a run the
/// photographer asked for holds its grant ([`guard_trips`]): what the app
/// can grow by before a run sees the stop. A Subject run on a 14 GB laptop
/// grew the app by up to 0.9 GB/s (WBRK4 L85_c20: 4164 → 5056 MiB in
/// 1.1 s); the guard reads the memory every 100 ms and ONNX Runtime stops
/// at its next operator (`RunOptions::terminate`, ~0.2 s): ≈ 270 MB
/// (G74/BRK5).
pub const GUARD_MARGIN: u64 = 300 * MB;

/// The run-time guard of a granted run the photographer asked for (G74/BRK5):
/// whether, with the memory `now`, it must stop instead of taking the system
/// below the [`floor`] — its estimate fell short (a first session of a
/// model that optimizes its graph kept 1.0 GB more on x86, WBRK4), or
/// work beside it (the open photo's frames) took the room. The run stops,
/// its reservation records what it grew by ([`Broker::stopped_short`]) and
/// it waits for memory to run again.
pub fn guard_trips(now: &Reading) -> bool {
    now.total > 0 && now.available < floor(now.total).saturating_add(GUARD_MARGIN)
}

/// Share of the physical memory the app's own memory stays within for
/// speculative work: as `memory_pressure::WORK_SHARE` (G76/WG74: the multi
/// view with seven 39–61 MP RAWs at 100 % reached 10.4 GB of 14 GB).
pub const SPECULATIVE_SHARE: f64 = 0.45;

/// How long an asked request (P1) waits at most for the visible photo's
/// decode and frames when the room misses its estimate (MEM20: a click's run
/// beside the new layer's full-resolution frame took a 14 GB laptop to
/// 9.6 GB; the waits measured 1.6–1.8 s).
pub const ASKED_WAITS_FOR_VISIBLE: Duration = Duration::from_secs(5);

/// The same for a pending layer computed as the photo opens: nobody waits on
/// a click, and the photo's first frames are under way then.
pub const PENDING_WAITS_FOR_VISIBLE: Duration = Duration::from_secs(15);

/// How long a P0/P1 request whose plan does not fit beside speculative work
/// it cancelled waits at most for that work to stop: an ONNX Runtime run
/// stops at once (`RunOptions::terminate`), a decode at its next cancel
/// check, a model load only when it ends — Subject's CPU session from the
/// saved optimized graph 4.5–7.3 s, 14.6 s once on a 14 GB laptop
/// (WMEM21). Its reservation counts meanwhile; after this the request runs
/// with what fits (never refused).
pub const CANCEL_WAIT: Duration = Duration::from_secs(20);

/// Priority classes, highest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Visible,
    Asked,
    Export,
    Speculative,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Visible => "P0 visible",
            Class::Asked => "P1 asked",
            Class::Export => "P2 export",
            Class::Speculative => "P3 speculative",
        }
    }
}

/// The memory now: physical `total` (0: unknown), what the system has
/// `available`, the app's own (`app`, None when unknown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub total: u64,
    pub available: u64,
    pub app: Option<u64>,
}

/// What a consumer asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub class: Class,
    /// For the log and the measured-peak correction.
    pub label: &'static str,
    /// Estimated peak growth of the app with the full plan.
    pub need: u64,
    /// Estimated peak growth with the reduced plan, when the work has one.
    pub reduced: Option<u64>,
    /// At most one exclusive request of a class runs at once (P1: one heavy
    /// run; P3: one AI job made ahead), and an exclusive P3 waits for an
    /// exclusive P1 too.
    pub exclusive: bool,
    /// What a P2/P3 request must leave beside its estimate (the click
    /// reserve, `click_reserve`).
    pub reserve: u64,
    /// How long a P1 waits for the visible photo at most.
    pub visible_wait: Duration,
    /// A P1 that starts only when one of its plans fits the room (after the
    /// visible wait, cancelling speculative work and reclaiming); until then
    /// it waits (`Wait::Memory`). Without it a P1 is never refused (G74/BRK2:
    /// a Subject run granted beyond the room took a 14 GB laptop past the
    /// watchdog in 16 of 16 clicks, WBRK1).
    pub fits_only: bool,
    /// Speculative work an asked request may be waiting for (the low-peak
    /// Subject model's fetch): it is not held back by a P1 that waits, and
    /// leaves no click reserve then (G74/BRK2 review: a click waiting for
    /// memory blocked the download that would have let it fit).
    pub serves_asked: bool,
    /// The model this request loads is being loaded by work made ahead
    /// (`after_load_ahead`): with its full plan short it waits for that load
    /// rather than run its reduced plan (`Wait::LoadAhead`).
    pub load_ahead: bool,
    /// Bytes both plans need beyond their corrected estimates (`more`).
    pub more: u64,
    /// The photo pixels its estimate scales with (`per_pixels` /
    /// `per_pixels_above`; 0: it does not): a measured peak corrects later
    /// requests of its label by its bytes per pixel above `fixed_need`, so a
    /// 61 MP photo's peak does not raise a 24 MP photo's estimate to its own,
    /// and a smaller photo's fixed overhead is not multiplied by the pixel
    /// ratio.
    pub pixels: u64,
    /// Fixed bytes in `need` (and `reduced`) that do not scale with `pixels`
    /// (`per_pixels_above`; 0: the whole estimate scales with `pixels`).
    pub fixed_need: u64,
    /// P2 work the photographer started (an export's photos): a P1 that is
    /// only held after its answer (`Broker::settle`) does not hold it back
    /// (`passes_answers`).
    pub passes_answers: bool,
}

impl Request {
    pub fn new(class: Class, label: &'static str, need: u64) -> Self {
        Self {
            class,
            label,
            need,
            reduced: None,
            exclusive: false,
            reserve: 0,
            visible_wait: ASKED_WAITS_FOR_VISIBLE,
            fits_only: false,
            serves_asked: false,
            load_ahead: false,
            more: 0,
            pixels: 0,
            fixed_need: 0,
            passes_answers: false,
        }
    }

    /// P2 work the photographer started and waits for (an export's photos,
    /// G74/OBJW4): a run the photographer asked for that is only held after
    /// its answer (`Broker::settle`: the frame with its mask, the caches a
    /// follow-up click reuses) does not hold it back. It starts beside that
    /// hold when the room, which counts what the hold still expects, covers
    /// it; when it does not, the hold is asked to yield
    /// ([`Broker::answer_yields`]). Work the app makes in the background as
    /// P2 (the open photo's saved thumbnail) still waits for the hold.
    pub fn passes_answers(mut self) -> Self {
        self.passes_answers = true;
        self
    }

    pub fn per_pixels(self, pixels: u64) -> Self {
        self.per_pixels_above(pixels, 0)
    }

    /// Its estimate is `fixed` plus a part that scales with `pixels`: a
    /// measured peak scales only its growth above `fixed` by the pixel ratio,
    /// so a smaller photo's fixed overhead does not inflate a larger photo's
    /// estimate.
    pub fn per_pixels_above(mut self, pixels: u64, fixed: u64) -> Self {
        self.pixels = pixels;
        self.fixed_need = fixed;
        self
    }

    pub fn serves_asked(mut self) -> Self {
        self.serves_asked = true;
        self
    }

    /// A P1 whose model a load made ahead is loading now (G74/AILPB3): it
    /// cannot run before that load ends (the model's loader is held), and
    /// what the load allocates while it builds its session is out of the
    /// room only until it ends. With the full plan short it waits for the
    /// load's end, then takes the loaded model with the room that comes back,
    /// instead of starting on the reduced plan beside the load and loading
    /// the model a second time for it. A full plan that fits starts at once.
    pub fn after_load_ahead(mut self, running: bool) -> Self {
        self.load_ahead = running;
        self
    }

    pub fn only_when_it_fits(mut self) -> Self {
        self.fits_only = true;
        self
    }

    /// Both plans need `bytes` more (a retry after the run-time guard
    /// stopped the run, `Broker::stopped_short`): added after the
    /// measured-peak correction (`Broker::corrected`), so a larger measured
    /// peak does not swallow it (review r3).
    pub fn more(mut self, bytes: u64) -> Self {
        self.more = self.more.saturating_add(bytes);
        self
    }

    pub fn reduced(mut self, reduced: u64) -> Self {
        self.reduced = Some(reduced);
        self
    }

    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    pub fn reserve(mut self, reserve: u64) -> Self {
        self.reserve = reserve;
        self
    }

    pub fn visible_wait(mut self, wait: Duration) -> Self {
        self.visible_wait = wait;
        self
    }
}

/// The plan a granted request runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Full,
    /// The request's reduced plan (`Request::reduced`): the full one does not
    /// fit even after cancelling speculative work and reclaiming.
    Reduced,
}

/// Why a request does not start yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Another exclusive request runs (`Request::exclusive`).
    Exclusive,
    /// The visible photo's decode or a frame of it is under way.
    Visible,
    /// A request the photographer made waits or runs (P2/P3 do not start).
    Asked,
    /// Speculative work cancelled for this request has not stopped yet.
    Stopping,
    /// A load made ahead of the model this request loads is under way, and
    /// only its reduced plan would fit beside it (`Request::after_load_ahead`).
    LoadAhead,
    /// The room is below the request's need (estimate + reserve).
    Memory { room: u64, need: u64 },
}

/// The broker's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Start with `plan` after reclaiming `reclaim` bytes from the ledger.
    Grant {
        plan: Plan,
        reclaim: u64,
    },
    /// Cancel these speculative reservations (their ids) first, then ask
    /// again (`Wait::Stopping` until they are released or `CANCEL_WAIT`).
    Cancel(Vec<u64>),
    Wait(Wait),
}

/// A reservation held, as `decide` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub id: u64,
    pub class: Class,
    pub estimate: u64,
    /// The app's memory when it was granted (None: unknown).
    pub app_at_start: Option<u64>,
    pub exclusive: bool,
    /// Speculative work that stops when asked (`Broker::try_reserve`'s
    /// `cancel`).
    pub cancellable: bool,
    /// How long ago it was cancelled (None: not cancelled). It counts until
    /// it is released: it may still be allocating.
    pub cancelled_for: Option<Duration>,
    /// Its work is answered and it is only held for what follows
    /// (`Broker::settle`).
    pub answered: bool,
}

/// The unspent part of the reservations `held` with the app at `app_now`:
/// Σ estimates minus what the app grew by since they started. Growth is
/// shared between reservations that run at once, so it counts once: at
/// most the growth since the oldest one started, and per reservation at
/// most its own estimate and the growth since its start. Unknown app memory:
/// nothing counts as spent.
pub fn unspent(held: &[Held], app_now: Option<u64>) -> u64 {
    let total: u64 = held.iter().map(|h| h.estimate).sum();
    let Some(now) = app_now else {
        return total;
    };
    let growth = |h: &Held| h.app_at_start.map_or(0, |start| now.saturating_sub(start));
    let per: u64 = held.iter().map(|h| h.estimate.min(growth(h))).sum();
    let since_oldest = held.iter().map(growth).max().unwrap_or(0);
    total.saturating_sub(per.min(since_oldest))
}

/// What the speculative (P3) reservations in `held` have already taken of
/// the app's memory at `app_now`, counted like `unspent` (per reservation at
/// most its estimate, growth shared between them once): work made ahead
/// that ends by itself or is told to stop, so this memory comes back. A
/// batch export counts it as free when it picks its workers: a Subject
/// load made ahead took ~2 GB at the start of a Lenovo export and froze
/// the whole batch to one worker although it ended 15 s later (G74/AILPB5).
/// Unknown app memory: nothing counts as taken.
pub fn spent_by_speculative(held: &[Held], app_now: Option<u64>) -> u64 {
    let Some(now) = app_now else {
        return 0;
    };
    let speculative: Vec<&Held> = held
        .iter()
        .filter(|h| h.class == Class::Speculative)
        .collect();
    let growth = |h: &Held| h.app_at_start.map_or(0, |start| now.saturating_sub(start));
    let per: u64 = speculative.iter().map(|h| h.estimate.min(growth(h))).sum();
    let since_oldest = speculative.iter().map(|h| growth(h)).max().unwrap_or(0);
    per.min(since_oldest)
}

/// What `decide` reads besides the request.
#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    pub held: &'a [Held],
    pub reading: Reading,
    /// The visible photo's decode or a frame of it is under way.
    pub visible_busy: bool,
    /// How long this request has waited already.
    pub waited: Duration,
    /// A P1 request waits for its start (another than this one).
    pub asked_waiting: bool,
    /// Bytes the reclaim ledger could release now.
    pub reclaimable: u64,
}

/// The room for new work: available − floor − unspent reservations.
pub fn room(situation: &Situation) -> u64 {
    let r = situation.reading;
    r.available
        .saturating_sub(floor(r.total))
        .saturating_sub(unspent(situation.held, r.app))
}

/// The room a P1 would see once the export reservations held ended, with
/// what the reclaim ledger can let go (G74/AISUB3): what the exports grew
/// the app by comes back to `available` and their unspent part stops
/// counting; computed before the room is clamped at zero (export holds
/// beyond the memory left do not count twice, review r1). The growth the
/// app shows is shared between reservations (`unspent`): the exports' part
/// is what all held have spent less what the others have spent alone, so
/// growth shared with a visible frame is not credited to both (review r2).
fn room_without_exports(situation: &Situation) -> u64 {
    let r = situation.reading;
    let others: Vec<Held> = situation
        .held
        .iter()
        .filter(|h| h.class != Class::Export)
        .copied()
        .collect();
    let spent = |held: &[Held]| {
        held.iter()
            .fold(0u64, |sum, h| sum.saturating_add(h.estimate))
            .saturating_sub(unspent(held, r.app))
    };
    let others_unspent = unspent(&others, r.app);
    let grown = spent(situation.held).saturating_sub(spent(&others));
    r.available
        .saturating_add(grown)
        .saturating_sub(floor(r.total))
        .saturating_sub(others_unspent)
        .saturating_add(situation.reclaimable)
}

/// The room for speculative work: `room`, and the app within
/// `SPECULATIVE_SHARE` of the physical memory.
fn speculative_room(situation: &Situation) -> u64 {
    let room = room(situation);
    let r = situation.reading;
    match r.app {
        Some(app) => room.min(
            ((r.total as f64 * SPECULATIVE_SHARE) as u64)
                .saturating_sub(app)
                .saturating_sub(unspent(situation.held, r.app)),
        ),
        None => room,
    }
}

/// The broker's rule for `request` in `situation` (module docs).
pub fn decide(request: &Request, situation: &Situation) -> Decision {
    let grant = |plan, reclaim| Decision::Grant { plan, reclaim };
    // Memory not readable: as the admissions before (everything starts).
    if situation.reading.total == 0 {
        return grant(Plan::Full, 0);
    }
    let exclusive_held = |at_most: Class| {
        situation
            .held
            .iter()
            .any(|h| h.exclusive && h.class <= at_most)
    };
    let room = room(situation);
    match request.class {
        Class::Visible | Class::Asked => {
            if request.class == Class::Asked && request.exclusive && exclusive_held(Class::Asked) {
                return Decision::Wait(Wait::Exclusive);
            }
            if room >= request.need {
                return grant(Plan::Full, 0);
            }
            if request.class == Class::Asked
                && situation.visible_busy
                && situation.waited < request.visible_wait
            {
                return Decision::Wait(Wait::Visible);
            }
            // Speculative work under way stops first; it counts until it
            // is released (it may still be allocating), up to CANCEL_WAIT.
            let to_cancel: Vec<u64> = situation
                .held
                .iter()
                .filter(|h| {
                    h.class == Class::Speculative && h.cancellable && h.cancelled_for.is_none()
                })
                .map(|h| h.id)
                .collect();
            if !to_cancel.is_empty() {
                return Decision::Cancel(to_cancel);
            }
            if situation.held.iter().any(|h| {
                h.class == Class::Speculative && h.cancelled_for.is_some_and(|d| d < CANCEL_WAIT)
            }) {
                return Decision::Wait(Wait::Stopping);
            }
            let short = request.need - room;
            if situation.reclaimable >= short {
                return grant(Plan::Full, short);
            }
            if let Some(reduced) = request.reduced {
                let short = reduced.saturating_sub(room);
                if situation.reclaimable >= short || !request.fits_only {
                    // It could not run before the load ends anyway.
                    if request.load_ahead {
                        return Decision::Wait(Wait::LoadAhead);
                    }
                    return grant(Plan::Reduced, short.min(situation.reclaimable));
                }
            }
            if request.fits_only {
                // Not started: waits until one of its plans fits.
                let need = request.reduced.unwrap_or(request.need).min(request.need);
                return Decision::Wait(Wait::Memory {
                    room: room.saturating_add(situation.reclaimable),
                    need,
                });
            }
            // No reduced plan: it runs as it is (never refused), with
            // everything the ledger can give.
            grant(Plan::Full, situation.reclaimable)
        }
        Class::Export => {
            // Also a P1 held after its answer (`Broker::settle`), unless this
            // work passes answers: an export's photo starts beside the
            // hold when the room (which counts what the hold still expects)
            // covers it (G74/OBJW4: the next photo waited the whole 15 s
            // hold after an object click with room to spare). Where
            // masking computations and exports take turns, the click waits
            // only for the export's photos in flight, so the next photo
            // waiting here lets it run first (G74/AISUB1).
            let asked_holds = situation
                .held
                .iter()
                .any(|h| h.class == Class::Asked && !(request.passes_answers && h.answered));
            if situation.asked_waiting || asked_holds {
                return Decision::Wait(Wait::Asked);
            }
            let need = request.need.saturating_add(request.reserve);
            if room < need {
                return Decision::Wait(Wait::Memory { room, need });
            }
            grant(Plan::Full, 0)
        }
        Class::Speculative => {
            // Also a P1 held after its answer (`Broker::settle`).
            let asked_runs = situation.held.iter().any(|h| h.class == Class::Asked);
            let beside_waiting = request.serves_asked && situation.asked_waiting;
            if asked_runs || (situation.asked_waiting && !beside_waiting) {
                return Decision::Wait(Wait::Asked);
            }
            if request.exclusive && exclusive_held(Class::Speculative) {
                return Decision::Wait(Wait::Exclusive);
            }
            if situation.visible_busy {
                return Decision::Wait(Wait::Visible);
            }
            // Beside a waiting click it is that click's prerequisite: the
            // click's own room, without the app's speculative share or the
            // click reserve.
            let room = if beside_waiting {
                room
            } else {
                speculative_room(situation)
            };
            let reserve = if beside_waiting { 0 } else { request.reserve };
            let need = request.need.saturating_add(reserve);
            if room < need {
                // The waiting click's prerequisite may let the ledger go,
                // as the click itself would (review r3).
                let short = need - room;
                if beside_waiting && situation.reclaimable >= short {
                    return grant(Plan::Full, short);
                }
                return Decision::Wait(Wait::Memory { room, need });
            }
            grant(Plan::Full, 0)
        }
    }
}

/// The reclaim ledger's entries to release, lowest `order` first, for
/// `short` bytes: `entries` are (order, bytes held now); the indices taken,
/// until their bytes cover `short` (entries holding nothing are skipped).
pub fn reclaim_plan(entries: &[(u8, u64)], short: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| entries[i].0);
    let mut taken = Vec::new();
    let mut freed = 0u64;
    for i in order {
        if freed >= short {
            break;
        }
        if entries[i].1 == 0 {
            continue;
        }
        freed = freed.saturating_add(entries[i].1);
        taken.push(i);
    }
    taken
}

type Callback = Arc<dyn Fn() + Send + Sync>;
type Bytes = Arc<dyn Fn() -> u64 + Send + Sync>;

struct Entry {
    held: Held,
    label: &'static str,
    plan: Plan,
    cancel: Option<Callback>,
    /// When a P0/P1 request cancelled it.
    cancelled_at: Option<Instant>,
    /// Largest growth of the app seen since its start (`Broker::observe`).
    peak_growth: u64,
    /// Sum of estimates held at the `Broker::observe` sample that recorded
    /// `peak_growth` (initialized to `held.estimate` while `peak_growth == 0`).
    held_estimate_at_peak: u64,
    /// No other reservation was held at any time while it ran.
    alone: bool,
    /// `Request::pixels`.
    pixels: u64,
    /// `Request::fixed_need`.
    fixed_need: u64,
}

impl Entry {
    /// As `decide` sees it now.
    fn snapshot(&self) -> Held {
        Held {
            cancelled_for: self.cancelled_at.map(|at| at.elapsed()),
            ..self.held
        }
    }
}

struct LedgerEntry {
    name: &'static str,
    order: u8,
    bytes: Bytes,
    release: Callback,
}

struct MeasuredPeak {
    label: &'static str,
    plan: Plan,
    peak_growth: u64,
    pixels: u64,
    fixed_need: u64,
}

/// A waiting request of the photographer (P1), as its last attempt through
/// [`Broker::try_reserve_waiting`] saw it (`Broker::asked_short`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskedShort {
    /// The wait it belongs to ([`AskedWaiting::id`]): kept until that guard
    /// drops.
    pub waiter: u64,
    /// Its last attempt missed the room for its smallest plan.
    pub short: bool,
    /// Its smallest plan's need (after the measured-peak correction).
    pub need: u64,
    /// The room it saw, with what the reclaim ledger could let go.
    pub room: u64,
    /// The room it would have seen without the export reservations held
    /// then ([`Class::Export`]): what each counts in the room (its unspent
    /// part, or what the app grew by for it) comes back with its release.
    pub room_without_exports: u64,
    /// Whether one of its attempts short of room in this wait saw it fit
    /// without the export reservations held then (G74/AISUB3): its next
    /// attempt, made right after a photo released, may already see that
    /// photo gone but not its memory back yet.
    pub fitted: bool,
    /// When it was seen last.
    pub at: Instant,
}

impl AskedShort {
    /// Whether it fits once the exports' work held then has ended.
    pub fn fits_without_exports(&self) -> bool {
        self.room_without_exports >= self.need
    }

    /// Whether it waits short of room now: its last attempt was short and
    /// recent (a P1 waiting asks again every quarter second).
    pub fn waits_for_room(&self) -> bool {
        self.short && self.at.elapsed() < ASKED_SHORT_SEEN
    }
}

/// How long a P1 attempt short of room counts after it was made: a P1
/// waiting asks again every quarter second, so an older one gave up or was
/// granted.
const ASKED_SHORT_SEEN: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Inner {
    next_id: u64,
    /// Incremented whenever `held` changes (membership or estimate), so a
    /// sampler reading memory outside the broker lock can reject stale samples.
    epoch: u64,
    held: Vec<Entry>,
    /// P1 requests waiting for their start (`Broker::waiting_asked`).
    asked_waiting: u32,
    /// The id of the next `AskedWaiting`.
    next_waiter: u64,
    /// The last attempt of each waiting P1 request that tried through
    /// `try_reserve_waiting`, until its guard drops.
    asked_short: Vec<AskedShort>,
    /// Last measured peak growth per (label, plan, pixel-scaled?), with the
    /// pixels and fixed base its request scaled with (pixels == 0: none).
    measured: Vec<MeasuredPeak>,
    ledger: Vec<LedgerEntry>,
    /// How often P2 work that passes answers was short of room beside a P1
    /// held after its answer (`Broker::answer_yields`).
    answer_yields: u64,
}

impl Inner {
    /// Notes `decision` for `request` with `held`: P2 work that passes
    /// answers and waits for room beside a P1 held after its answer asks
    /// that hold to yield (`Broker::answer_yields`).
    fn note_answer_yield(&mut self, request: &Request, held: &[Held], decision: &Decision) {
        if request.class == Class::Export
            && request.passes_answers
            && matches!(decision, Decision::Wait(Wait::Memory { .. }))
            && held.iter().any(|h| h.class == Class::Asked && h.answered)
        {
            self.answer_yields = self.answer_yields.wrapping_add(1);
        }
    }

    fn held_estimate_sum(&self) -> u64 {
        self.held
            .iter()
            .fold(0u64, |acc, e| acc.saturating_add(e.held.estimate))
    }

    fn observe(&mut self, app_now: u64) {
        let held_sum = self.held_estimate_sum();
        for entry in &mut self.held {
            if let Some(start) = entry.held.app_at_start {
                let growth = app_now.saturating_sub(start);
                if growth > entry.peak_growth {
                    entry.peak_growth = growth;
                    entry.held_estimate_at_peak = held_sum;
                }
            }
        }
    }
}

/// The broker: reservations held, the reclaim ledger and measured peaks.
pub struct Broker {
    inner: Mutex<Option<Inner>>,
}

/// A granted request: its memory counts as reserved until dropped.
#[must_use = "the reservation is released when dropped"]
pub struct Reservation {
    broker: &'static Broker,
    id: u64,
    plan: Plan,
    estimate: u64,
    label: &'static str,
    class: Class,
    started: Instant,
}

impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reservation")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("plan", &self.plan)
            .field("estimate", &self.estimate)
            .finish()
    }
}

/// What a release reports (for the log): how long it was held, its estimate
/// and the peak growth seen, and whether it ran alone (only then the peak is
/// its own and kept for the next estimate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Released {
    pub label: &'static str,
    pub class: Class,
    pub plan: Plan,
    pub held_for: Duration,
    pub estimate: u64,
    pub peak_growth: u64,
    /// Sum of estimates held at the `Broker::observe` sample that recorded
    /// `peak_growth` (equals `estimate` when `peak_growth == 0` or it ran
    /// `alone`).
    pub held_estimate_at_peak: u64,
    pub alone: bool,
}

/// A granted request with what was done for it.
#[derive(Debug)]
pub struct Granted {
    pub reservation: Reservation,
    /// Ledger entries released for it, with the bytes they held.
    pub reclaimed: Vec<(&'static str, u64)>,
    /// The need it was decided on (with the measured-peak correction).
    pub need: u64,
    /// The room it saw.
    pub room: u64,
}

impl Reservation {
    /// Its entry among the reservations held (`Broker::held`).
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn plan(&self) -> Plan {
        self.plan
    }

    pub fn estimate(&self) -> u64 {
        self.estimate
    }

    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn class(&self) -> Class {
        self.class
    }

    pub fn held_for(&self) -> Duration {
        self.started.elapsed()
    }
}

/// Called with what a reservation came to when it is released.
pub type ReleaseLog = fn(&Released);

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(released) = self.broker.release(self.id, self.started) {
            (self.broker.on_release())(&released);
        }
    }
}

/// Counts a P1 request as waiting while it lives (`Broker::waiting_asked`).
pub struct AskedWaiting {
    broker: &'static Broker,
    id: u64,
}

impl AskedWaiting {
    /// This wait, as `AskedShort::waiter` names it.
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for AskedWaiting {
    fn drop(&mut self) {
        self.broker.with(|inner| {
            inner.asked_waiting = inner.asked_waiting.saturating_sub(1);
            inner.asked_short.retain(|short| short.waiter != self.id);
        });
    }
}

static RELEASE_LOG: Mutex<Option<ReleaseLog>> = Mutex::new(None);

impl Default for Broker {
    fn default() -> Self {
        Self::new()
    }
}

impl Broker {
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(Inner::default))
    }

    /// Where releases are reported (the app logs them); process-wide.
    pub fn set_release_log(log: ReleaseLog) {
        *RELEASE_LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
    }

    fn on_release(&self) -> ReleaseLog {
        RELEASE_LOG
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unwrap_or(|_| {})
    }

    /// Adds a reclaim ledger entry: memory the app holds that can be let go
    /// when P0/P1 need room, released lowest `order` first. `bytes` tells
    /// what it holds now, `release` lets it go.
    pub fn register_reclaim(
        &self,
        name: &'static str,
        order: u8,
        bytes: impl Fn() -> u64 + Send + Sync + 'static,
        release: impl Fn() + Send + Sync + 'static,
    ) {
        self.with(|inner| {
            inner.ledger.retain(|e| e.name != name);
            inner.ledger.push(LedgerEntry {
                name,
                order,
                bytes: Arc::new(bytes),
                release: Arc::new(release),
            });
        });
    }

    /// A P1 request counts as waiting while the returned guard lives: P2/P3
    /// requests do not start meanwhile.
    pub fn waiting_asked(&'static self) -> AskedWaiting {
        let id = self.with(|inner| {
            inner.asked_waiting += 1;
            inner.next_waiter += 1;
            inner.next_waiter
        });
        AskedWaiting { broker: self, id }
    }

    /// The last attempt of each waiting P1 request that tried through
    /// [`try_reserve_waiting`](Self::try_reserve_waiting), until its guard
    /// drops: an export's next photo waits for one that waits for room
    /// ([`AskedShort::waits_for_room`]) rather than take the memory its
    /// photos in flight give back, if it fits then ([`AskedShort::fitted`],
    /// G74/AISUB3).
    pub fn asked_short(&self) -> Vec<AskedShort> {
        self.with(|inner| inner.asked_short.clone())
    }

    /// Whether any reservation is held (the app samples its memory then).
    pub fn holding(&self) -> bool {
        self.with(|inner| !inner.held.is_empty())
    }

    /// Returns the current reservation epoch if any reservation is held, so a
    /// sampler reading memory outside the broker lock can detect whether the
    /// held set changed before applying the sample.
    pub fn sample_epoch(&self) -> Option<u64> {
        self.with(|inner| (!inner.held.is_empty()).then_some(inner.epoch))
    }

    /// Notes the app's memory now for the peaks of the reservations held,
    /// recording the combined estimate held at the same sample when a new
    /// peak is reached.
    pub fn observe(&self, app_now: u64) {
        self.with(|inner| inner.observe(app_now));
    }

    /// Like [`observe`](Self::observe), but ignores the sample if the held
    /// reservations changed since `epoch` was read (preventing a sample
    /// captured before a release or grant from being applied to changed
    /// reservations). Returns `true` if the sample matched `epoch` or nothing
    /// is held.
    pub fn observe_epoch(&self, app_now: u64, epoch: u64) -> bool {
        self.with(|inner| {
            if inner.held.is_empty() {
                return true;
            }
            if inner.epoch != epoch {
                return false;
            }
            inner.observe(app_now);
            true
        })
    }

    /// The reservations held, as `decide` sees them.
    pub fn held(&self) -> Vec<Held> {
        self.with(|inner| inner.held.iter().map(Entry::snapshot).collect())
    }

    /// Whether a request of the photographer (a P1) runs, waits or is held
    /// after its answer (`settle`): background work that is not reserved
    /// here (a 1:1 preview's write, an idle compile, the open photo's saved
    /// thumbnail) holds back meanwhile.
    pub fn asked_active(&self) -> bool {
        self.with(|inner| {
            inner.asked_waiting > 0 || inner.held.iter().any(|e| e.held.class == Class::Asked)
        })
    }

    /// Whether a request of the photographer (a P1) runs and is not yet
    /// answered (`settle`): an export keeps to few CPUs meanwhile, so a
    /// click computing on the processor answers about as fast as alone
    /// (G74/OBJW7). One that waits for room computes nothing yet; one held
    /// after its answer only keeps memory.
    pub fn asked_computing(&self) -> bool {
        self.with(|inner| {
            inner
                .held
                .iter()
                .any(|e| e.held.class == Class::Asked && !e.held.answered)
        })
    }

    /// How often P2 work that passes answers ([`Request::passes_answers`]:
    /// an export's photo) was refused for room beside a P1 held after its
    /// answer (`settle`). A hold after an answer that sees it change yields:
    /// it ends and gives back what it counted, so the photo is not held
    /// back by caches kept for a follow-up click that may never come
    /// (G74/OBJW4).
    pub fn answer_yields(&self) -> u64 {
        self.with(|inner| inner.answer_yields)
    }

    /// `reservation`'s work is answered but what follows it still runs under
    /// it (an AI mask's frame, G74/BRK3): it stays counted and keeps
    /// speculative work and P2 work that does not pass answers back
    /// ([`Request::passes_answers`]: an export's photos start beside it when
    /// they fit, G74/OBJW4), but no longer holds back another
    /// exclusive request of its class (a second selection of the same
    /// photo the webview waits for before it shows either), and counts only
    /// `still_to_come` beyond what the app grew by since it started (with
    /// the app at `app_now`): the work's own peak is over.
    pub fn settle(&self, reservation: &Reservation, still_to_come: u64, app_now: Option<u64>) {
        self.with(|inner| {
            if let Some(e) = inner.held.iter_mut().find(|e| e.held.id == reservation.id) {
                e.held.exclusive = false;
                e.held.answered = true;
                let grown = match (e.held.app_at_start, app_now) {
                    (Some(start), Some(now)) => now.saturating_sub(start),
                    _ => 0,
                };
                e.held.estimate = grown.saturating_add(still_to_come);
                inner.epoch = inner.epoch.wrapping_add(1);
            }
        });
    }

    /// `reservation`'s run was stopped by the run-time guard ([`guard_trips`])
    /// with the app at `app_now`: what its retry needs beyond its own
    /// estimate — what the run grew by beyond its estimate, plus
    /// [`GUARD_MARGIN`]. The caller adds it to that one request's retries
    /// ([`Request::more`]), each stop's on top of the last, so a run that
    /// does not fit waits for memory instead of starting and stopping
    /// again; nothing is kept for later requests (review r2: a passing
    /// squeeze by another program must not raise every later click), and
    /// it is added to the retry's own estimate, which counts no longer what
    /// the stopped run loaded and cached (the model, the warped image;
    /// review r1). Its release records no measured peak.
    pub fn stopped_short(&self, reservation: &Reservation, app_now: Option<u64>) -> u64 {
        self.with(|inner| {
            let Some(e) = inner.held.iter_mut().find(|e| e.held.id == reservation.id) else {
                return GUARD_MARGIN;
            };
            let grown = match (e.held.app_at_start, app_now) {
                (Some(start), Some(now)) => now.saturating_sub(start),
                _ => 0,
            }
            .max(e.peak_growth);
            e.alone = false;
            inner.epoch = inner.epoch.wrapping_add(1);
            grown
                .saturating_sub(reservation.estimate)
                .saturating_add(GUARD_MARGIN)
        })
    }

    /// Cancels the speculative work held that can stop (P3: the run-time
    /// guard of a run the photographer asked for, [`guard_trips`]); it counts
    /// until it is released, as for a grant. Returns how many were told.
    pub fn cancel_speculative(&self) -> usize {
        let now = Instant::now();
        let cancels: Vec<Callback> = self.with(|inner| {
            inner
                .held
                .iter_mut()
                .filter(|e| {
                    e.held.class == Class::Speculative
                        && e.held.cancellable
                        && e.cancelled_at.is_none()
                })
                .filter_map(|e| {
                    e.cancelled_at = Some(now);
                    e.cancel.clone()
                })
                .collect()
        });
        for cancel in &cancels {
            cancel();
        }
        cancels.len()
    }

    /// The estimate for `label` with `plan`: `estimate`, or the last peak
    /// measured for it when larger.
    pub fn corrected(&self, label: &'static str, plan: Plan, estimate: u64) -> u64 {
        self.corrected_for_base(label, plan, estimate, 0, 0)
    }

    /// [`corrected`](Self::corrected) for a request whose estimate scales
    /// with `pixels` ([`Request::per_pixels`]): a peak measured for another
    /// photo's pixels counts by its bytes per pixel.
    pub fn corrected_for(
        &self,
        label: &'static str,
        plan: Plan,
        estimate: u64,
        pixels: u64,
    ) -> u64 {
        self.corrected_for_base(label, plan, estimate, pixels, 0)
    }

    /// [`corrected_for`](Self::corrected_for) for a request whose estimate is
    /// `fixed` plus a part scaling with `pixels` ([`Request::per_pixels_above`]):
    /// only the measured growth above the recorded `fixed_need` scales by the
    /// pixel ratio, and pixel-scaled and non-scaled entries on the same label
    /// never cross-contaminate each other.
    pub fn corrected_for_base(
        &self,
        label: &'static str,
        plan: Plan,
        estimate: u64,
        pixels: u64,
        fixed: u64,
    ) -> u64 {
        self.with(|inner| {
            inner
                .measured
                .iter()
                .find(|m| m.label == label && m.plan == plan && (pixels > 0) == (m.pixels > 0))
                .map_or(estimate, |m| {
                    let projected = if pixels > 0 {
                        let variable = m.peak_growth.saturating_sub(m.fixed_need);
                        let scaled = (u128::from(variable) * u128::from(pixels)
                            / u128::from(m.pixels))
                        .min(u128::from(u64::MAX)) as u64;
                        fixed.saturating_add(scaled)
                    } else {
                        m.peak_growth
                    };
                    estimate.max(projected)
                })
        })
    }

    /// The full plan's need for `request` after the measured-peak correction
    /// and `request.more`.
    pub fn corrected_need(&self, request: &Request) -> u64 {
        self.corrected_for_base(
            request.label,
            Plan::Full,
            request.need,
            request.pixels,
            request.fixed_need,
        )
        .saturating_add(request.more)
    }

    /// Decides `request` with the memory `read` gives now (`decide`): when
    /// it says to cancel speculative work, cancels it and answers
    /// `Wait::Stopping` (ask again); when granted, releases what the
    /// decision says from the ledger, reads the memory again and, if the
    /// full plan's room is still not there, takes the reduced plan; records
    /// the reservation. `waited`: how long it has waited; `cancel`: how to
    /// stop it, for speculative work (P0/P1 call it when they need its room).
    pub fn try_reserve(
        &'static self,
        request: Request,
        read: &dyn Fn() -> Reading,
        visible_busy: bool,
        waited: Duration,
        cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Granted, Wait> {
        self.try_reserve_for(request, None, read, visible_busy, waited, cancel)
    }

    /// [`try_reserve`](Self::try_reserve) for a P1 request that waits under
    /// `waiting`: its attempt is kept for that wait ([`asked_short`](Self::asked_short)).
    pub fn try_reserve_waiting(
        &'static self,
        request: Request,
        waiting: &AskedWaiting,
        read: &dyn Fn() -> Reading,
        visible_busy: bool,
        waited: Duration,
        cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Granted, Wait> {
        self.try_reserve_for(
            request,
            Some(waiting.id),
            read,
            visible_busy,
            waited,
            cancel,
        )
    }

    fn try_reserve_for(
        &'static self,
        request: Request,
        waiter: Option<u64>,
        read: &dyn Fn() -> Reading,
        visible_busy: bool,
        waited: Duration,
        cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Granted, Wait> {
        let mut request = request;
        request.need = self.corrected_need(&request);
        if let Some(reduced) = request.reduced {
            request.reduced = Some(
                self.corrected_for_base(
                    request.label,
                    Plan::Reduced,
                    reduced,
                    request.pixels,
                    request.fixed_need,
                )
                .saturating_add(request.more),
            );
        }
        let reading = read();
        let decided = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let inner = guard.get_or_insert_with(Inner::default);
            let held: Vec<Held> = inner.held.iter().map(Entry::snapshot).collect();
            let ledger_bytes: Vec<(u8, u64)> = inner
                .ledger
                .iter()
                .map(|e| (e.order, (e.bytes)()))
                .collect();
            let situation = Situation {
                held: &held,
                reading,
                visible_busy,
                waited,
                asked_waiting: inner.asked_waiting > u32::from(request.class == Class::Asked),
                reclaimable: ledger_bytes.iter().map(|(_, b)| b).sum(),
            };
            let room = room(&situation);
            let decision = decide(&request, &situation);
            inner.note_answer_yield(&request, &held, &decision);
            if let Some(waiter) = waiter.filter(|_| request.class == Class::Asked) {
                let smallest = request.reduced.unwrap_or(request.need).min(request.need);
                let seen = room.saturating_add(situation.reclaimable);
                let short = !matches!(decision, Decision::Grant { .. }) && seen < smallest;
                let room_without_exports = room_without_exports(&situation);
                let fits = short && room_without_exports >= smallest;
                let previous = inner
                    .asked_short
                    .iter()
                    .position(|entry| entry.waiter == waiter)
                    .map(|at| inner.asked_short.remove(at));
                inner.asked_short.push(AskedShort {
                    waiter,
                    short,
                    need: smallest,
                    room: seen,
                    room_without_exports,
                    fitted: fits || previous.is_some_and(|p| p.fitted),
                    at: Instant::now(),
                });
            }
            match decision {
                Decision::Wait(wait) => return Err(wait),
                Decision::Cancel(ids) => {
                    let now = Instant::now();
                    let cancels: Vec<Callback> = inner
                        .held
                        .iter_mut()
                        .filter(|e| ids.contains(&e.held.id))
                        .filter_map(|e| {
                            e.cancelled_at = Some(now);
                            e.cancel.clone()
                        })
                        .collect();
                    Err(cancels)
                }
                Decision::Grant { plan, reclaim } => {
                    let releases: Vec<(&'static str, u64, Callback)> = if reclaim > 0 {
                        reclaim_plan(&ledger_bytes, reclaim)
                            .into_iter()
                            .map(|i| {
                                let e = &inner.ledger[i];
                                (e.name, ledger_bytes[i].1, e.release.clone())
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let reservation = self.record_grant(inner, request, plan, reading.app, cancel);
                    Ok((reservation, room, releases))
                }
            }
        };
        // Outside the broker's lock: the callbacks take other locks.
        let (mut reservation, room, releases) = match decided {
            Ok(granted) => granted,
            Err(cancels) => {
                for cancel in cancels {
                    cancel();
                }
                return Err(Wait::Stopping);
            }
        };
        let mut reclaimed = Vec::new();
        for (name, bytes, release) in releases {
            release();
            reclaimed.push((name, bytes));
        }
        // What the ledger promised may not all come back (a buffer another
        // holder took meanwhile): the full plan only if its room is there,
        // and a request that starts only when it fits not at all if even its
        // reduced plan's room is not.
        let now = if reclaimed.is_empty() {
            None
        } else {
            Some(read()).filter(|now| now.total > 0)
        };
        if let Some(now) = now {
            let others: Vec<Held> = self.with(|inner| {
                inner
                    .held
                    .iter()
                    .filter(|e| e.held.id != reservation.id)
                    .map(Entry::snapshot)
                    .collect()
            });
            let room_now = now
                .available
                .saturating_sub(floor(now.total))
                .saturating_sub(unspent(&others, now.app));
            if reservation.plan == Plan::Full
                && room_now < request.need
                && request.reduced.is_some()
                && request.load_ahead
            {
                // Only the reduced plan's room came back: it waits for the
                // load made ahead as `decide` has it (G74/AILPB3).
                self.withdraw(reservation);
                return Err(Wait::LoadAhead);
            }
            if reservation.plan == Plan::Full
                && room_now < request.need
                && let Some(reduced) = request.reduced
            {
                self.with(|inner| {
                    if let Some(e) = inner.held.iter_mut().find(|e| e.held.id == reservation.id) {
                        e.plan = Plan::Reduced;
                        e.held.estimate = reduced;
                        if e.peak_growth == 0 {
                            e.held_estimate_at_peak = reduced;
                        }
                        inner.epoch = inner.epoch.wrapping_add(1);
                    }
                });
                reservation.plan = Plan::Reduced;
                reservation.estimate = reduced;
            }
            if request.fits_only && room_now < reservation.estimate {
                let need = reservation.estimate;
                self.withdraw(reservation);
                return Err(Wait::Memory {
                    room: room_now,
                    need,
                });
            }
        }
        Ok(Granted {
            reservation,
            reclaimed,
            need: request.need,
            room,
        })
    }

    /// Decides related export costs against one reading, then records all of
    /// them together. The photo and a stage can release their separate
    /// reservations at different times. No hold changes when they do not fit.
    pub fn try_reserve_exports<const N: usize>(
        &'static self,
        requests: [Option<Request>; N],
        read: &dyn Fn() -> Reading,
    ) -> Result<[Option<Granted>; N], Wait> {
        self.reserve_exports(requests, read, false)
    }

    /// Records all costs of a photo that starts alone after waiting even
    /// when the available memory stays short, like `hold_request`.
    pub fn hold_exports<const N: usize>(
        &'static self,
        requests: [Option<Request>; N],
        read: &dyn Fn() -> Reading,
    ) -> [Option<Granted>; N] {
        self.reserve_exports(requests, read, true)
            .expect("holds do not wait")
    }

    fn reserve_exports<const N: usize>(
        &'static self,
        requests: [Option<Request>; N],
        read: &dyn Fn() -> Reading,
        hold: bool,
    ) -> Result<[Option<Granted>; N], Wait> {
        let requests = requests.map(|request| {
            request.map(|mut request| {
                assert_eq!(request.class, Class::Export);
                request.need = self.corrected_need(&request);
                request
            })
        });
        let reading = read();
        self.with(|inner| {
            let held: Vec<_> = inner.held.iter().map(Entry::snapshot).collect();
            let situation = Situation {
                held: &held,
                reading,
                visible_busy: false,
                waited: Duration::ZERO,
                asked_waiting: inner.asked_waiting > 0,
                reclaimable: 0,
            };
            let combined = Request {
                need: requests.iter().flatten().fold(0u64, |sum, request| {
                    sum.saturating_add(request.need)
                        .saturating_add(request.reserve)
                }),
                // They pass answers together or not at all.
                passes_answers: requests.iter().flatten().all(|r| r.passes_answers),
                ..Request::new(Class::Export, "export", 0)
            };
            if !hold {
                let decision = decide(&combined, &situation);
                inner.note_answer_yield(&combined, &held, &decision);
                if let Decision::Wait(wait) = decision {
                    return Err(wait);
                }
            }
            let room = room(&situation);
            Ok(requests.map(|request| {
                request.map(|request| Granted {
                    reservation: self.record_grant(inner, request, Plan::Full, reading.app, None),
                    reclaimed: Vec::new(),
                    need: request.need,
                    room,
                })
            }))
        })
    }

    fn record_grant(
        &'static self,
        inner: &mut Inner,
        request: Request,
        plan: Plan,
        app_at_start: Option<u64>,
        cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Reservation {
        let estimate = match plan {
            Plan::Full => request.need,
            Plan::Reduced => request.reduced.unwrap_or(request.need),
        };
        inner.next_id += 1;
        let id = inner.next_id;
        let alone = inner.held.is_empty();
        for other in &mut inner.held {
            other.alone = false;
        }
        inner.held.push(Entry {
            held: Held {
                id,
                class: request.class,
                estimate,
                app_at_start,
                exclusive: request.exclusive,
                cancellable: cancel.is_some(),
                cancelled_for: None,
                answered: false,
            },
            label: request.label,
            plan,
            cancel,
            cancelled_at: None,
            peak_growth: 0,
            held_estimate_at_peak: estimate,
            alone,
            pixels: request.pixels,
            fixed_need: request.fixed_need,
        });
        inner.epoch = inner.epoch.wrapping_add(1);
        Reservation {
            broker: self,
            id,
            plan,
            estimate,
            label: request.label,
            class: request.class,
            started: Instant::now(),
        }
    }

    /// Records `estimate` as held for visible work (P0: the open photo's
    /// frame) without deciding anything: it never waits, and what it will
    /// allocate counts for the requests decided while it runs (G74/BRK2: the
    /// new layer's full-resolution frame a Subject click starts grew a 14 GB
    /// laptop by 1.9 GB beside the run, unseen by the broker, WBRK1).
    pub fn hold(
        &'static self,
        class: Class,
        label: &'static str,
        estimate: u64,
        app_now: Option<u64>,
    ) -> Reservation {
        self.hold_entry(class, label, estimate, app_now, 0, 0)
    }

    /// [`hold`](Self::hold) for a [`Request`] that starts without a grant
    /// (an export's only photo in flight after its bounded wait): applies
    /// the measured-peak correction and keeps `request.pixels` and
    /// `request.fixed_need`, so a peak measured while it runs alone scales
    /// like a granted request's.
    pub fn hold_request(&'static self, request: Request, app_now: Option<u64>) -> Reservation {
        let estimate = self.corrected_need(&request);
        self.hold_entry(
            request.class,
            request.label,
            estimate,
            app_now,
            request.pixels,
            request.fixed_need,
        )
    }

    fn hold_entry(
        &'static self,
        class: Class,
        label: &'static str,
        estimate: u64,
        app_now: Option<u64>,
        pixels: u64,
        fixed_need: u64,
    ) -> Reservation {
        let request = Request {
            pixels,
            fixed_need,
            ..Request::new(class, label, estimate)
        };
        self.with(|inner| self.record_grant(inner, request, Plan::Full, app_now, None))
    }

    /// Takes back a grant that is not started after all, without a release
    /// report or a measured peak.
    fn withdraw(&self, reservation: Reservation) {
        let id = reservation.id;
        std::mem::forget(reservation);
        self.with(|inner| {
            inner.held.retain(|e| e.held.id != id);
            inner.epoch = inner.epoch.wrapping_add(1);
        });
    }

    fn release(&self, id: u64, started: Instant) -> Option<Released> {
        self.with(|inner| {
            let at = inner.held.iter().position(|e| e.held.id == id)?;
            let entry = inner.held.remove(at);
            inner.epoch = inner.epoch.wrapping_add(1);
            if entry.alone && entry.held.app_at_start.is_some() && entry.peak_growth > 0 {
                let scaled = entry.pixels > 0;
                inner.measured.retain(|m| {
                    !(m.label == entry.label && m.plan == entry.plan && (m.pixels > 0) == scaled)
                });
                inner.measured.push(MeasuredPeak {
                    label: entry.label,
                    plan: entry.plan,
                    peak_growth: entry.peak_growth,
                    pixels: entry.pixels,
                    fixed_need: entry.fixed_need,
                });
            }
            Some(Released {
                label: entry.label,
                class: entry.held.class,
                plan: entry.plan,
                held_for: started.elapsed(),
                estimate: entry.held.estimate,
                peak_growth: entry.peak_growth,
                held_estimate_at_peak: entry.held_estimate_at_peak,
                alone: entry.alone,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    /// The Lenovo of WMEM21 (14 GB visible as 15859 MB).
    const LENOVO: u64 = 15_859 * MB;

    fn reading(available: u64, app: u64) -> Reading {
        Reading {
            total: LENOVO,
            available,
            app: Some(app),
        }
    }

    fn situation<'a>(held: &'a [Held], reading: Reading) -> Situation<'a> {
        Situation {
            held,
            reading,
            visible_busy: false,
            waited: Duration::ZERO,
            asked_waiting: false,
            reclaimable: 0,
        }
    }

    fn held(id: u64, class: Class, estimate: u64, app_at_start: u64) -> Held {
        Held {
            id,
            class,
            estimate,
            app_at_start: Some(app_at_start),
            exclusive: false,
            cancellable: false,
            cancelled_for: None,
            answered: false,
        }
    }

    #[test]
    fn the_floor_is_the_watchdog_bar_or_a_tenth() {
        assert_eq!(floor(LENOVO), 1_585_900_000);
        assert_eq!(floor(8 * GB), FLOOR_MIN);
        assert_eq!(floor(24 * GB), 2_400_000_000);
    }

    #[test]
    fn a_reservation_counts_only_what_it_has_not_taken_yet() {
        let h = [held(1, Class::Speculative, 2 * GB, 3 * GB)];
        assert_eq!(unspent(&h, Some(3 * GB)), 2 * GB);
        assert_eq!(unspent(&h, Some(3 * GB + 500 * MB)), 1500 * MB);
        assert_eq!(unspent(&h, Some(6 * GB)), 0);
        // The app shrank meanwhile (a cache let go): nothing spent.
        assert_eq!(unspent(&h, Some(2 * GB)), 2 * GB);
        // Memory unknown: all of it.
        assert_eq!(unspent(&h, None), 2 * GB);
    }

    #[test]
    fn growth_shared_by_two_reservations_counts_once() {
        // Both started at 3 GB, the app grew by 1 GB: 1 GB spent, not 2.
        let h = [
            held(1, Class::Speculative, 2 * GB, 3 * GB),
            held(2, Class::Asked, 2 * GB, 3 * GB),
        ];
        assert_eq!(unspent(&h, Some(4 * GB)), 3 * GB);
    }

    #[test]
    fn only_what_speculative_work_has_taken_comes_back() {
        // G74/AILPB3M e1 on the Lenovo: the Subject load made ahead was
        // granted 2017 MB with the app at 2233 MB; at the export's start
        // the app was ~4650 MB: all 2017 MB of it are taken and come back.
        let ahead = held(1, Class::Speculative, 2017 * MB, 2233 * MB);
        assert_eq!(spent_by_speculative(&[ahead], Some(4650 * MB)), 2017 * MB);
        // Just started: only what it took so far.
        assert_eq!(spent_by_speculative(&[ahead], Some(2733 * MB)), 500 * MB);
        // A run the photographer asked for and photos of an export do not
        // end on their own: they never count.
        let click = held(2, Class::Asked, 3492 * MB, 2233 * MB);
        let photo = held(3, Class::Export, 1100 * MB, 2233 * MB);
        assert_eq!(spent_by_speculative(&[click, photo], Some(6 * GB)), 0);
        assert_eq!(
            spent_by_speculative(&[ahead, click, photo], Some(4650 * MB)),
            2017 * MB
        );
        // Growth two speculative jobs share counts once.
        let decode = held(4, Class::Speculative, 2440 * MB, 2233 * MB);
        assert_eq!(
            spent_by_speculative(&[ahead, decode], Some(3233 * MB)),
            1000 * MB
        );
        // App memory unknown: nothing.
        assert_eq!(spent_by_speculative(&[ahead], None), 0);
    }

    #[test]
    fn speculative_work_leaves_the_click_reserve() {
        // MEMB1 §5: 4-up open on the Lenovo with a browser open, 4.9 GB
        // available at the Develop click, app 2.8 GB: a 30 MP neighbour's
        // decode (1.2 GB) plus the 3.0 GB click reserve does not fit.
        let decode = Request::new(Class::Speculative, "decode", 1200 * MB).reserve(3 * GB);
        let none: [Held; 0] = [];
        assert_eq!(
            decide(&decode, &situation(&none, reading(4900 * MB, 2800 * MB))),
            Decision::Wait(Wait::Memory {
                room: 4900 * MB - floor(LENOVO),
                need: 4200 * MB
            })
        );
        // 8.5 GB available (the batch after memory was freed): it starts.
        assert!(matches!(
            decide(&decode, &situation(&none, reading(8500 * MB, 2800 * MB))),
            Decision::Grant {
                plan: Plan::Full,
                ..
            }
        ));
    }

    #[test]
    fn speculative_work_stays_within_the_apps_share() {
        let decode = Request::new(Class::Speculative, "decode", 1200 * MB);
        let none: [Held; 0] = [];
        // Plenty available but the app at 6.5 GB of 15.9 (share 7.1 GB).
        assert!(matches!(
            decide(&decode, &situation(&none, reading(9 * GB, 6500 * MB))),
            Decision::Wait(Wait::Memory { .. })
        ));
    }

    #[test]
    fn speculative_work_waits_for_the_visible_photo_and_for_the_photographer() {
        let job = Request::new(Class::Speculative, "subject ahead", 4700 * MB).exclusive();
        let none: [Held; 0] = [];
        let mut s = situation(&none, reading(12 * GB, 2 * GB));
        s.visible_busy = true;
        assert_eq!(decide(&job, &s), Decision::Wait(Wait::Visible));
        s.visible_busy = false;
        s.asked_waiting = true;
        assert_eq!(decide(&job, &s), Decision::Wait(Wait::Asked));
        let click = [Held {
            exclusive: true,
            ..held(1, Class::Asked, 2 * GB, 2 * GB)
        }];
        let s = situation(&click, reading(12 * GB, 2 * GB));
        assert_eq!(decide(&job, &s), Decision::Wait(Wait::Asked));
    }

    #[test]
    fn one_exclusive_job_made_ahead_at_a_time() {
        let sky = Request::new(Class::Speculative, "sky ahead", 1200 * MB).exclusive();
        let subject = [Held {
            exclusive: true,
            ..held(1, Class::Speculative, 3700 * MB, GB)
        }];
        assert_eq!(
            decide(&sky, &situation(&subject, reading(20 * GB, GB))),
            Decision::Wait(Wait::Exclusive)
        );
        // A non-exclusive one (the model fetch) only needs the room.
        let fetch = Request::new(Class::Speculative, "fetch", 700 * MB);
        assert!(matches!(
            decide(&fetch, &situation(&subject, reading(20 * GB, GB))),
            Decision::Grant { .. }
        ));
    }

    #[test]
    fn a_click_with_room_starts_at_once() {
        let click = Request::new(Class::Asked, "subject", 2600 * MB).exclusive();
        let none: [Held; 0] = [];
        assert_eq!(
            decide(&click, &situation(&none, reading(8 * GB, 3 * GB))),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 0
            }
        );
    }

    #[test]
    fn a_short_click_waits_for_the_visible_photo_but_not_for_long() {
        let click = Request::new(Class::Asked, "subject", 4 * GB)
            .reduced(3 * GB)
            .exclusive();
        let none: [Held; 0] = [];
        let mut s = situation(&none, reading(4 * GB, 3 * GB));
        s.visible_busy = true;
        assert_eq!(decide(&click, &s), Decision::Wait(Wait::Visible));
        s.waited = ASKED_WAITS_FOR_VISIBLE;
        assert!(matches!(decide(&click, &s), Decision::Grant { .. }));
    }

    #[test]
    fn a_click_cancels_speculative_work_and_waits_for_it_to_stop() {
        // A neighbour's decode reserved 1.2 GB and took 0.2 GB so far.
        let decode = |cancelled_for| {
            [Held {
                cancellable: true,
                cancelled_for,
                ..held(7, Class::Speculative, 1200 * MB, 3 * GB)
            }]
        };
        let click = Request::new(Class::Asked, "subject", 2600 * MB).exclusive();
        // Room beside the decode (1.0 GB of it unspent): 5.2 − 1.586 − 1.0
        // = 2.614 GB ≥ 2.6: fits without cancelling.
        let r = reading(5200 * MB, 3200 * MB);
        assert!(matches!(
            decide(&click, &situation(&decode(None), r)),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 0
            }
        ));
        // 4.8 GB available: 2.214 GB room, short; the decode is cancelled
        // first, and the click waits until it stops.
        let r = reading(4800 * MB, 3200 * MB);
        assert_eq!(
            decide(&click, &situation(&decode(None), r)),
            Decision::Cancel(vec![7])
        );
        let stopping = decode(Some(Duration::from_millis(300)));
        assert_eq!(
            decide(&click, &situation(&stopping, r)),
            Decision::Wait(Wait::Stopping)
        );
        // Released: its room is free for real.
        let none: [Held; 0] = [];
        assert!(matches!(
            decide(&click, &situation(&none, reading(4800 * MB, 3400 * MB))),
            Decision::Grant {
                plan: Plan::Full,
                ..
            }
        ));
        // Still not stopped after CANCEL_WAIT (a model load): it counts and
        // the click plans without it.
        let stuck = decode(Some(CANCEL_WAIT));
        assert!(matches!(
            decide(&click, &situation(&stuck, r)),
            Decision::Grant { .. }
        ));
    }

    /// G74/AILPB3 (Lenovo 680M, AILPBM e1/e2): a Subject click during an
    /// export while the low-peak graph's build made ahead was loading got its
    /// reduced plan beside the load after 7.7-10.9 s, then waited for the
    /// load anyway (the loader is held), loaded the model again without its
    /// arena and ran 25 s instead of 17.5 s. It waits for the load instead.
    #[test]
    fn a_click_waits_for_its_model_loaded_ahead_rather_than_run_reduced() {
        let click = Request::new(Class::Asked, "AI subject click", 3492 * MB)
            .reduced(2392 * MB)
            .exclusive()
            .only_when_it_fits();
        // The load made ahead: non-cancellable speculative work.
        let load = [held(1, Class::Speculative, 1962 * MB, 3000 * MB)];
        // AILPBM e1 at the grant: room 2421 MB (4010 available).
        let r = reading(4010 * MB, 5489 * MB);
        let s = situation(&load, r);
        assert_eq!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Reduced,
                reclaim: 0
            }
        );
        assert_eq!(
            decide(&click.after_load_ahead(true), &s),
            Decision::Wait(Wait::LoadAhead)
        );
        // Not delayed when the full plan fits beside the load.
        let roomy = reading(6000 * MB, 5489 * MB);
        assert_eq!(
            decide(&click.after_load_ahead(true), &situation(&load, roomy)),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 0
            }
        );
        // Reclaiming covers the full plan: it starts with it.
        let mut s = situation(&load, r);
        s.reclaimable = 1100 * MB;
        assert_eq!(
            decide(&click.after_load_ahead(true), &s),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 1_067_900_000
            }
        );
        // Neither plan fits: it waits for memory as before (the
        // photographer is told).
        let short = reading(3000 * MB, 5489 * MB);
        assert!(matches!(
            decide(&click.after_load_ahead(true), &situation(&load, short)),
            Decision::Wait(Wait::Memory { .. })
        ));
        // The load ended: the model is loaded, the click asks without it
        // (−1000 MB) and the load's transient is back in `available`
        // (AILPBM e1: 5561 MB 2 s later): the full plan.
        let after = reading(5561 * MB, 4282 * MB);
        let loaded = Request::new(Class::Asked, "AI subject click", 2492 * MB)
            .reduced(1392 * MB)
            .exclusive()
            .only_when_it_fits()
            .after_load_ahead(false);
        assert_eq!(
            decide(&loaded, &situation(&[], after)),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 0
            }
        );
    }

    #[test]
    fn a_click_reclaims_then_falls_back_to_its_reduced_plan() {
        let click = Request::new(Class::Asked, "subject", 3 * GB)
            .reduced(2 * GB)
            .exclusive();
        let none: [Held; 0] = [];
        // Room 4.0 − 1.586 = 2.414 GB: 0.586 GB short of the full plan.
        let mut s = situation(&none, reading(4 * GB, 3 * GB));
        s.reclaimable = GB;
        assert_eq!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 585_900_000
            }
        );
        // Not enough to reclaim: the reduced plan, which fits as it is.
        s.reclaimable = 100 * MB;
        assert_eq!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Reduced,
                reclaim: 0
            }
        );
        // Even the reduced plan is short: it still runs, reclaiming all.
        let mut s = situation(&none, reading(3 * GB, 3 * GB));
        s.reclaimable = 100 * MB;
        assert_eq!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Reduced,
                reclaim: 100 * MB
            }
        );
    }

    #[test]
    fn the_photographer_is_never_refused() {
        let click = Request::new(Class::Asked, "sky", 1200 * MB).exclusive();
        let none: [Held; 0] = [];
        let mut s = situation(&none, reading(0, 3 * GB));
        s.visible_busy = true;
        s.waited = Duration::from_secs(60);
        assert!(matches!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Full,
                ..
            }
        ));
        let visible = Request::new(Class::Visible, "decode", 4 * GB);
        assert!(matches!(
            decide(&visible, &situation(&none, reading(0, 3 * GB))),
            Decision::Grant { .. }
        ));
    }

    #[test]
    fn one_heavy_asked_run_at_a_time() {
        let running = [Held {
            exclusive: true,
            ..held(1, Class::Asked, 2 * GB, 3 * GB)
        }];
        let sky = Request::new(Class::Asked, "sky", 800 * MB).exclusive();
        assert_eq!(
            decide(&sky, &situation(&running, reading(20 * GB, 3 * GB))),
            Decision::Wait(Wait::Exclusive)
        );
    }

    #[test]
    fn exports_yield_to_the_photographer_and_leave_the_reserve() {
        let photo = Request::new(Class::Export, "export", 2 * GB).reserve(3 * GB);
        let none: [Held; 0] = [];
        let mut s = situation(&none, reading(20 * GB, 3 * GB));
        s.asked_waiting = true;
        assert_eq!(decide(&photo, &s), Decision::Wait(Wait::Asked));
        assert!(matches!(
            decide(&photo, &situation(&none, reading(6 * GB, 3 * GB))),
            Decision::Wait(Wait::Memory { .. })
        ));
        assert!(matches!(
            decide(&photo, &situation(&none, reading(7 * GB, 3 * GB))),
            Decision::Grant { .. }
        ));
    }

    #[test]
    fn unknown_memory_admits_as_before() {
        let job = Request::new(Class::Speculative, "decode", u64::MAX);
        let none: [Held; 0] = [];
        let r = Reading {
            total: 0,
            available: 0,
            app: None,
        };
        assert!(matches!(
            decide(&job, &situation(&none, r)),
            Decision::Grant { .. }
        ));
    }

    #[test]
    fn the_ledger_lets_go_lowest_order_first_until_enough() {
        // held decodes 0.9 GB, caches 0.5 GB, idle models 0.4 GB.
        let entries = [(2, 400 * MB), (0, 900 * MB), (1, 500 * MB)];
        assert_eq!(reclaim_plan(&entries, 800 * MB), vec![1]);
        assert_eq!(reclaim_plan(&entries, 1000 * MB), vec![1, 2]);
        assert_eq!(reclaim_plan(&entries, 5 * GB), vec![1, 2, 0]);
        assert!(reclaim_plan(&entries, 0).is_empty());
        // Empty entries are skipped.
        assert_eq!(reclaim_plan(&[(0, 0), (1, 300 * MB)], 100 * MB), vec![1]);
    }

    // The stateful broker, each test with its own (leaked) instance.
    fn broker() -> &'static Broker {
        Box::leak(Box::new(Broker::new()))
    }

    /// G74/AISUB3: a P1 that waits under a guard tells, per wait, whether
    /// its last attempt was short of room, its smallest plan's need, the
    /// room it saw and the room it would see without the export reservations
    /// held (computed before clamping at zero, review r1; growth shared with
    /// other holds credited once, review r2); once an attempt short of room
    /// saw it fit without them it stays `fitted` for that wait (an attempt
    /// right after a photo released may not see that memory back yet,
    /// review r1); it is kept until that guard drops, also when another
    /// request is granted or two requests share a label (review r2).
    #[test]
    fn a_waiting_click_tells_what_it_needs_beside_the_exports() {
        let b = broker();
        let r = reading(6 * GB, 3 * GB);
        let photo = b
            .try_reserve(
                Request::new(Class::Export, "photo", 1100 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room for it");
        let click = Request::new(Class::Asked, "subject click", 4700 * MB)
            .reduced(3600 * MB)
            .exclusive()
            .only_when_it_fits();
        let waiting = b.waiting_asked();
        assert!(b.asked_short().is_empty(), "no attempt yet");
        let attempt = |request, waiting: &AskedWaiting, r: Reading| {
            b.try_reserve_waiting(
                request,
                waiting,
                &|| r,
                false,
                Duration::from_secs(10),
                None,
            )
        };
        let of = |waiting: &AskedWaiting| {
            *b.asked_short()
                .iter()
                .find(|s| s.waiter == waiting.id())
                .expect("its attempt is kept")
        };
        assert!(matches!(
            attempt(click, &waiting, r),
            Err(Wait::Memory { .. })
        ));
        let short = of(&waiting);
        assert!(short.short && short.waits_for_room());
        assert_eq!(short.need, 3600 * MB, "its reduced plan");
        assert_eq!(short.room, 6 * GB - floor(LENOVO) - 1100 * MB);
        assert_eq!(short.room_without_exports, 6 * GB - floor(LENOVO));
        assert!(short.fits_without_exports() && short.fitted);
        // Another wait with the same label, which does not fit even with
        // the photo's memory back, is told apart.
        let other = b.waiting_asked();
        let big = Request::new(Class::Asked, "subject click", 6 * GB)
            .exclusive()
            .only_when_it_fits();
        assert!(matches!(attempt(big, &other, r), Err(Wait::Memory { .. })));
        assert!(!of(&other).fitted);
        assert!(of(&waiting).fitted);
        // The photo ended, its memory is not back in the reading yet: the
        // click's attempt does not fit now, but it fitted in this wait.
        drop(photo);
        let lagging = reading(6 * GB - 1100 * MB, 3 * GB);
        assert!(matches!(
            attempt(click, &waiting, lagging),
            Err(Wait::Memory { .. })
        ));
        let after = of(&waiting);
        assert!(!after.fits_without_exports());
        assert!(after.fitted);
        // Granted: no longer short; the other's entry stays, also after this
        // grant; each goes with its guard.
        let granted = attempt(click, &waiting, r).expect("its reduced plan fits");
        assert_eq!(granted.reservation.plan(), Plan::Reduced);
        assert!(!of(&waiting).short);
        assert!(of(&other).waits_for_room());
        drop(waiting);
        assert_eq!(b.asked_short().len(), 1);
        drop(other);
        assert!(b.asked_short().is_empty());
        // Without a guard nothing is kept.
        assert!(
            b.try_reserve(big, &|| r, false, Duration::ZERO, None)
                .is_err()
        );
        assert!(b.asked_short().is_empty());
        drop(granted);

        // Export holds beyond the memory left count once: 2 GB above the
        // floor beside 3 GB held but not grown into leaves 2 GB without them.
        let b = broker();
        let r = reading(floor(LENOVO) + 2 * GB, 3 * GB);
        let held = b.hold(Class::Export, "photo", 3 * GB, Some(3 * GB));
        let waiting = b.waiting_asked();
        let click = Request::new(Class::Asked, "subject click", 2500 * MB).only_when_it_fits();
        assert!(matches!(
            b.try_reserve_waiting(click, &waiting, &|| r, false, Duration::from_secs(10), None),
            Err(Wait::Memory { .. })
        ));
        let short = b.asked_short()[0];
        assert_eq!(short.room, 0);
        assert_eq!(short.room_without_exports, 2 * GB);
        assert!(!short.fitted);
        drop((held, waiting));

        // Growth shared with a visible frame is credited once: 4 GB above
        // the floor, a 1 GB frame and a 1 GB export photo that grew the app
        // by 1 GB together give at most the 4 GB back.
        let b = broker();
        let r = reading(floor(LENOVO) + 4 * GB, 4 * GB);
        let frame = b.hold(Class::Visible, "frame", GB, Some(3 * GB));
        let photo = b.hold(Class::Export, "photo", GB, Some(3 * GB));
        let waiting = b.waiting_asked();
        let click = Request::new(Class::Asked, "subject click", 4500 * MB).only_when_it_fits();
        assert!(matches!(
            b.try_reserve_waiting(click, &waiting, &|| r, false, Duration::from_secs(10), None),
            Err(Wait::Memory { .. })
        ));
        let short = b.asked_short()[0];
        assert_eq!(short.room_without_exports, 4 * GB);
        assert!(!short.fitted);
        drop((frame, photo, waiting));
    }

    #[test]
    fn a_reservation_counts_until_dropped() {
        let b = broker();
        let r = reading(8 * GB, 3 * GB);
        let first = b
            .try_reserve(
                Request::new(Class::Speculative, "a", 2 * GB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room for it");
        assert_eq!(b.held().len(), 1);
        // 8 − 1.586 − 2 = 4.41 GB left, but the app's share (7.14 GB) has
        // only 7.14 − 3 − 2 = 2.14 GB: a second 4 GB one waits.
        let second = Request::new(Class::Speculative, "b", 4 * GB);
        assert!(matches!(
            b.try_reserve(second, &|| r, false, Duration::ZERO, None),
            Err(Wait::Memory { .. })
        ));
        drop(first);
        assert!(b.held().is_empty());
        assert!(
            b.try_reserve(second, &|| r, false, Duration::ZERO, None)
                .is_ok()
        );
    }

    #[test]
    fn a_click_cancels_preempts_and_reclaims_through_the_broker() {
        let b = broker();
        static CANCELLED: AtomicUsize = AtomicUsize::new(0);
        static HELD_DECODES: AtomicU64 = AtomicU64::new(900 * MB);
        static AVAILABLE: AtomicU64 = AtomicU64::new(5 * GB);
        b.register_reclaim(
            "held decodes",
            0,
            || HELD_DECODES.load(Ordering::SeqCst),
            || {
                // Letting them go gives their memory back.
                AVAILABLE.fetch_add(HELD_DECODES.swap(0, Ordering::SeqCst), Ordering::SeqCst);
            },
        );
        let r = || reading(AVAILABLE.load(Ordering::SeqCst), 3 * GB);
        let prefetch = b
            .try_reserve(
                Request::new(Class::Speculative, "prefetch", 1200 * MB),
                &r,
                false,
                Duration::ZERO,
                Some(Arc::new(|| {
                    CANCELLED.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .expect("room");
        let click = Request::new(Class::Asked, "subject click", 3500 * MB)
            .reduced(2 * GB)
            .exclusive();
        // Room beside the prefetch: 5 − 1.586 − 1.2 = 2.2 GB < 3.5: the
        // prefetch is cancelled, and the click waits for it to stop.
        assert_eq!(
            b.try_reserve(click, &r, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Stopping
        );
        assert_eq!(CANCELLED.load(Ordering::SeqCst), 1);
        assert_eq!(
            b.try_reserve(click, &r, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Stopping
        );
        assert_eq!(CANCELLED.load(Ordering::SeqCst), 1, "cancelled once");
        drop(prefetch);
        // Stopped: 3.414 GB room, 86 MB short: the held decodes go.
        let granted = b
            .try_reserve(click, &r, false, Duration::ZERO, None)
            .expect("never refused");
        assert_eq!(granted.reclaimed, vec![("held decodes", 900 * MB)]);
        assert_eq!(HELD_DECODES.load(Ordering::SeqCst), 0);
        assert_eq!(granted.reservation.plan(), Plan::Full);
        // A second click waits for the first; speculative work too.
        assert_eq!(
            b.try_reserve(
                Request::new(Class::Asked, "sky click", 800 * MB).exclusive(),
                &|| reading(20 * GB, 3 * GB),
                false,
                Duration::ZERO,
                None
            )
            .unwrap_err(),
            Wait::Exclusive
        );
        assert_eq!(
            b.try_reserve(
                Request::new(Class::Speculative, "decode", MB),
                &|| reading(20 * GB, 3 * GB),
                false,
                Duration::ZERO,
                None
            )
            .unwrap_err(),
            Wait::Asked
        );
        assert!(b.asked_active());
        drop(granted);
        assert!(!b.asked_active());
    }

    #[test]
    fn a_reclaim_that_does_not_come_back_falls_back_to_the_reduced_plan() {
        let b = broker();
        static PROMISED: AtomicU64 = AtomicU64::new(GB);
        // A cache that says it holds 1 GB, but its buffers are shared:
        // releasing it frees nothing.
        b.register_reclaim(
            "shared cache",
            1,
            || PROMISED.load(Ordering::SeqCst),
            || PROMISED.store(0, Ordering::SeqCst),
        );
        let r = || reading(4 * GB, 3 * GB);
        let granted = b
            .try_reserve(
                Request::new(Class::Asked, "subject click", 3 * GB)
                    .reduced(2 * GB)
                    .exclusive(),
                &r,
                false,
                Duration::ZERO,
                None,
            )
            .expect("never refused");
        assert_eq!(granted.reclaimed, vec![("shared cache", GB)]);
        assert_eq!(granted.reservation.plan(), Plan::Reduced);
        assert_eq!(granted.reservation.estimate(), 2 * GB);
    }

    /// G74/AILPB3 review r1: while its model's load made ahead runs, a click
    /// whose reclaim brings back only the reduced plan's room waits for the
    /// load rather than keep the reduced plan, and holds nothing meanwhile.
    #[test]
    fn a_reclaim_short_of_the_full_plan_waits_for_a_load_made_ahead() {
        let b = broker();
        static PROMISED: AtomicU64 = AtomicU64::new(GB);
        b.register_reclaim(
            "shared cache",
            1,
            || PROMISED.load(Ordering::SeqCst),
            || PROMISED.store(0, Ordering::SeqCst),
        );
        let r = || reading(4 * GB, 3 * GB);
        let click = Request::new(Class::Asked, "subject click", 3 * GB)
            .reduced(2 * GB)
            .exclusive()
            .after_load_ahead(true);
        assert_eq!(
            b.try_reserve(click, &r, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::LoadAhead
        );
        assert!(b.held().is_empty());
    }

    #[test]
    fn a_waiting_click_holds_speculative_work_back() {
        let b = broker();
        let waiting = b.waiting_asked();
        let spec = Request::new(Class::Speculative, "decode", MB);
        assert_eq!(
            b.try_reserve(
                spec,
                &|| reading(20 * GB, 3 * GB),
                false,
                Duration::ZERO,
                None
            )
            .unwrap_err(),
            Wait::Asked
        );
        drop(waiting);
        assert!(
            b.try_reserve(
                spec,
                &|| reading(20 * GB, 3 * GB),
                false,
                Duration::ZERO,
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn a_peak_measured_alone_raises_the_next_estimate() {
        let b = broker();
        let r = reading(20 * GB, 3 * GB);
        let req = Request::new(Class::Speculative, "subject ahead", 2 * GB);
        let run = b
            .try_reserve(req, &|| r, false, Duration::ZERO, None)
            .unwrap();
        b.observe(3 * GB + 2600 * MB);
        b.observe(3 * GB + 1000 * MB);
        drop(run);
        assert_eq!(b.corrected("subject ahead", Plan::Full, 2 * GB), 2600 * MB);
        // Never lowered by a smaller measurement.
        assert_eq!(b.corrected("subject ahead", Plan::Full, 3 * GB), 3 * GB);
        // Two at once: neither peak is its own, nothing recorded.
        let a = b
            .try_reserve(
                Request::new(Class::Speculative, "x", MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        let c = b
            .try_reserve(
                Request::new(Class::Speculative, "y", MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        b.observe(9 * GB);
        drop(a);
        drop(c);
        assert_eq!(b.corrected("x", Plan::Full, MB), MB);
        assert_eq!(b.corrected("y", Plan::Full, MB), MB);
    }

    /// MEMNR1: the colour noise view's build after a final frame (P3, not
    /// held back by the frames, 80 B/px of a 24 MP photo) and the object
    /// encoding the masking tools ask for (P1, starts only when it fits,
    /// 2088 MB). The frames never wait for either (holds); the encoding
    /// cancels the build when the room misses it and starts once the build
    /// let go; a build asked for while the encoding runs waits for it.
    #[test]
    fn a_view_pass_yields_to_the_photographer_and_never_holds_a_frame_back() {
        let b = broker();
        let app = Arc::new(AtomicU64::new(3 * GB));
        let available = Arc::new(AtomicU64::new(FLOOR_MIN + 3500 * MB));
        let read = {
            let (app, available) = (app.clone(), available.clone());
            move || reading(available.load(Ordering::SeqCst), app.load(Ordering::SeqCst))
        };
        let pixels = 6000 * 4000;
        let pass = || {
            Request::new(
                Class::Speculative,
                "colour noise view render input",
                80 * pixels,
            )
            .per_pixels(pixels)
        };
        let cancelled = Arc::new(AtomicUsize::new(0));
        let flag = cancelled.clone();
        let cancel: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            flag.fetch_add(1, Ordering::SeqCst);
        });
        // The frame is under way and holds its growth; the build follows it.
        let frame = b.hold(Class::Visible, "visible frame", 500 * MB, Some(3 * GB));
        let build = b
            .try_reserve(pass(), &read, false, Duration::ZERO, Some(cancel.clone()))
            .expect("room for the frame and the build");
        // A second frame never waits for the build.
        let second = b.hold(Class::Visible, "visible frame", 500 * MB, Some(3 * GB));
        let encoding = Request::new(Class::Asked, "AI object encoding", 2088 * MB)
            .exclusive()
            .only_when_it_fits();
        // The build's unspent part counts: the encoding does not fit beside
        // it and cancels it first.
        assert_eq!(
            b.try_reserve(encoding, &read, true, Duration::from_secs(6), None)
                .unwrap_err(),
            Wait::Stopping
        );
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        drop(build);
        drop((frame, second));
        let encoding = b
            .try_reserve(encoding, &read, false, Duration::from_secs(6), None)
            .expect("granted once the build let go");
        // A build asked for meanwhile waits for the photographer's request.
        assert_eq!(
            b.try_reserve(pass(), &read, false, Duration::ZERO, Some(cancel))
                .unwrap_err(),
            Wait::Asked
        );
        drop(encoding);
    }

    /// A request whose estimate scales with a photo's pixels is corrected by
    /// a measured peak's bytes per pixel: a 61 MP photo's peak raises a
    /// 24 MP photo's estimate by its share only (MEMNR1).
    #[test]
    fn a_peak_per_pixel_corrects_by_its_bytes_per_pixel() {
        let b = broker();
        let r = reading(20 * GB, 3 * GB);
        let big = 61 * MB;
        let run = b
            .try_reserve(
                Request::new(Class::Speculative, "view pass", 40 * big).per_pixels(big),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        // 50 bytes per pixel measured.
        b.observe(3 * GB + 50 * big);
        drop(run);
        let small = 24 * MB;
        assert_eq!(
            b.corrected_for("view pass", Plan::Full, 40 * small, small),
            50 * small
        );
        // Larger estimates stay.
        assert_eq!(
            b.corrected_for("view pass", Plan::Full, 60 * small, small),
            60 * small
        );
        let next = b
            .try_reserve(
                Request::new(Class::Speculative, "view pass", 40 * small).per_pixels(small),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        assert_eq!(next.reservation.estimate(), 50 * small);
    }
    /// WBRK4 L85_c20_r1 (Lenovo, 15859 MB): the click's reduced plan was
    /// granted 2563 MB with a room of 2636 MB; its first session grew the
    /// app by 2.9 GB in 9 s and took the available memory to 1294 MiB, the
    /// watchdog. The guard stops it before the floor, the stop raises the
    /// estimate beyond what it grew by, the retry waits for memory and runs
    /// when the room is there.
    #[test]
    fn a_run_that_comes_near_the_floor_stops_and_waits_for_memory_to_run_again() {
        let b = broker();
        let floor = floor(LENOVO);
        let request = Request::new(Class::Asked, "AI subject click", 3013 * MB)
            .reduced(2563 * MB)
            .exclusive()
            .only_when_it_fits();
        let start = reading(floor + 2636 * MB, 3481 * MB);
        let run = b
            .try_reserve(request, &|| start, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        assert_eq!(run.plan(), Plan::Reduced);
        // Within its estimate and above the floor + margin: it goes on.
        let mid = reading(floor + 1000 * MB, 3481 * MB + 1636 * MB);
        assert!(!guard_trips(&mid));
        b.observe(mid.app.unwrap());
        // Past its estimate, the available memory within the margin of the
        // floor: it stops.
        let near = reading(floor + GUARD_MARGIN - 50 * MB, 3481 * MB + 2700 * MB);
        assert!(guard_trips(&near));
        assert!(guard_trips(&reading(floor - MB, 0)));
        // Unknown memory: no stop.
        assert!(!guard_trips(&Reading {
            total: 0,
            available: 0,
            app: None
        }));
        let short = b.stopped_short(&run, near.app);
        // It grew 2700 MB of 2563 estimated: 137 MB beyond, + the margin.
        assert_eq!(short, 137 * MB + GUARD_MARGIN);
        drop(run);
        // Its release recorded no measured peak, and nothing is kept for
        // later requests (review r2).
        assert_eq!(
            b.corrected("AI subject click", Plan::Reduced, 2563 * MB),
            2563 * MB
        );
        // Its retry in the same room with the same cold estimate waits (no
        // plan fits) instead of running into the floor again.
        let again = b.try_reserve(
            request.more(short),
            &|| start,
            false,
            Duration::from_secs(1),
            None,
        );
        assert!(matches!(again, Err(Wait::Memory { need, .. }) if need == 2563 * MB + short));
        // The retry finds the model loaded and the warped image cached
        // (review r1): its own estimate is the run's alone, 1100 MB, and
        // the correction comes on top of that, not of the cold grant.
        let warm = Request::new(Class::Asked, "AI subject click", 1400 * MB)
            .reduced(1100 * MB)
            .exclusive()
            .only_when_it_fits();
        let freed = reading(floor + 1100 * MB + short + 10 * MB, 3481 * MB + 1613 * MB);
        let later = b
            .try_reserve(
                warm.more(short),
                &|| freed,
                false,
                Duration::from_secs(60),
                None,
            )
            .unwrap();
        assert_eq!(later.reservation.plan(), Plan::Reduced);
        assert_eq!(later.reservation.estimate(), 1100 * MB + short);
        // A second stop within its estimate (others took the room) still
        // adds the margin for the next retry: no endless start and stop.
        let again = b.stopped_short(&later.reservation, Some(3481 * MB + 1613 * MB + 100 * MB));
        assert_eq!(again, GUARD_MARGIN);
        drop(later);
        // A later click is estimated as before.
        assert_eq!(
            b.corrected("AI subject click", Plan::Full, 1400 * MB),
            1400 * MB
        );
    }

    /// A peak measured earlier (a Sky mask that grew 1200 MB alone) does not
    /// swallow a retry's backoff: the backoff comes on top of the
    /// corrected estimate (review r3).
    #[test]
    fn a_retry_backoff_comes_on_top_of_a_measured_peak() {
        let b = broker();
        let floor = floor(LENOVO);
        let first = b
            .try_reserve(
                Request::new(Class::Asked, "AI sky click", 800 * MB),
                &|| reading(floor + 4 * GB, 3 * GB),
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        b.observe(3 * GB + 1200 * MB);
        drop(first);
        assert_eq!(b.corrected("AI sky click", Plan::Full, 800 * MB), 1200 * MB);
        let retry = Request::new(Class::Asked, "AI sky click", 800 * MB)
            .only_when_it_fits()
            .more(GUARD_MARGIN);
        let room = reading(floor + 1300 * MB, 3 * GB);
        assert_eq!(
            b.try_reserve(retry, &|| room, false, Duration::from_secs(1), None)
                .map(|g| g.reservation.estimate()),
            Err(Wait::Memory {
                room: 1300 * MB,
                need: 1200 * MB + GUARD_MARGIN
            })
        );
        let freed = reading(floor + 1600 * MB, 3 * GB);
        let granted = b
            .try_reserve(retry, &|| freed, false, Duration::from_secs(2), None)
            .unwrap();
        assert_eq!(granted.reservation.estimate(), 1200 * MB + GUARD_MARGIN);
    }

    #[test]
    fn the_guard_cancels_speculative_work_that_can_stop() {
        let b = broker();
        let r = reading(20 * GB, 3 * GB);
        let told = Arc::new(AtomicUsize::new(0));
        let t = told.clone();
        let ahead = b
            .try_reserve(
                Request::new(Class::Speculative, "AI subject ahead", GB),
                &|| r,
                false,
                Duration::ZERO,
                Some(Arc::new(move || {
                    t.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .unwrap();
        let frame = b.hold(Class::Visible, "visible frame", GB, Some(3 * GB));
        assert_eq!(b.cancel_speculative(), 1);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        // Told once; it counts until it is released.
        assert_eq!(b.cancel_speculative(), 0);
        assert!(b.held().iter().any(|h| h.cancelled_for.is_some()));
        drop((ahead, frame));
    }

    /// A pending layer that waits for memory (WBRK4 at ~7 GB: "waiting for
    /// memory…", room 1.25–2.86 GB of 3717 MB) runs as soon as the room is
    /// there, also after a long wait: the wait has no time limit.
    #[test]
    fn a_waiting_pending_layer_runs_when_memory_frees() {
        let b = broker();
        let floor = floor(LENOVO);
        let request = Request::new(Class::Asked, "AI subject pending layer", 3717 * MB)
            .reduced(3717 * MB)
            .exclusive()
            .visible_wait(PENDING_WAITS_FOR_VISIBLE)
            .only_when_it_fits();
        let short = reading(floor + 2855 * MB, 3700 * MB);
        for waited in [0, 15, 75, 600] {
            assert_eq!(
                b.try_reserve(request, &|| short, false, Duration::from_secs(waited), None)
                    .map(|g| g.reservation.plan()),
                Err(Wait::Memory {
                    room: 2855 * MB,
                    need: 3717 * MB
                })
            );
        }
        let freed = reading(floor + 3800 * MB, 3700 * MB);
        let granted = b
            .try_reserve(request, &|| freed, false, Duration::from_secs(601), None)
            .unwrap();
        assert_eq!(granted.reservation.plan(), Plan::Full);
        assert_eq!(granted.room, 3800 * MB);
    }

    #[test]
    fn a_mask_run_that_does_not_fit_waits_instead_of_running_beyond_the_room() {
        // WBRK1 L7_c10_r1 (Lenovo, ~7 GB available at start): after the new
        // layer's frame, 2312 MB available, app 4728 MB: room 726 MB. The
        // reduced plan (warp cached: model 1000 + run 650 MB) does not fit.
        let click = Request::new(Class::Asked, "subject click", 2400 * MB)
            .reduced(1650 * MB)
            .exclusive()
            .only_when_it_fits();
        let none: [Held; 0] = [];
        let r = reading(2312 * MB, 4728 * MB);
        let room = 2312 * MB - floor(LENOVO);
        assert_eq!(
            decide(&click, &situation(&none, r)),
            Decision::Wait(Wait::Memory {
                room,
                need: 1650 * MB
            })
        );
        // The visible photo's frame first, as before.
        let mut s = situation(&none, r);
        s.visible_busy = true;
        assert_eq!(decide(&click, &s), Decision::Wait(Wait::Visible));
        // What the ledger can give counts: enough for the reduced plan, it
        // starts with it, reclaiming only what it needs.
        let mut s = situation(&none, r);
        s.reclaimable = GB;
        assert_eq!(
            decide(&click, &s),
            Decision::Grant {
                plan: Plan::Reduced,
                reclaim: 1650 * MB - room
            }
        );
        // Not enough with the ledger either: it still waits, and says how
        // much it would have.
        s.reclaimable = 100 * MB;
        assert_eq!(
            decide(&click, &s),
            Decision::Wait(Wait::Memory {
                room: room + 100 * MB,
                need: 1650 * MB
            })
        );
        // Room for it later (memory freed): it starts.
        assert!(matches!(
            decide(&click, &situation(&none, reading(3500 * MB, 4728 * MB))),
            Decision::Grant {
                plan: Plan::Reduced,
                reclaim: 0
            }
        ));
        // The same request without the rule runs as before (never refused).
        let mut old = click;
        old.fits_only = false;
        assert!(matches!(
            decide(&old, &situation(&none, r)),
            Decision::Grant {
                plan: Plan::Reduced,
                ..
            }
        ));
    }

    #[test]
    fn a_visible_frame_held_counts_for_a_click_beside_it() {
        // WBRK1 L85_c10_r1: the click came as its new layer's frame started
        // (app 3504 MB, 5651 MB available); the frame then grew the app by
        // ~1.9 GB beside the run. Held, the frame leaves room 2125 MB: the
        // full plan (3013 MB) does not start beside it.
        let b = broker();
        let r = || reading(5651 * MB, 3504 * MB);
        let frame = b.hold(Class::Visible, "visible frame", 1940 * MB, Some(3504 * MB));
        let click = Request::new(Class::Asked, "subject click", 3013 * MB)
            .reduced(2263 * MB)
            .exclusive()
            .only_when_it_fits();
        assert_eq!(
            b.try_reserve(click, &r, true, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Visible
        );
        // After the visible wait, still short: waits for memory, holds
        // nothing.
        assert!(matches!(
            b.try_reserve(click, &r, false, ASKED_WAITS_FOR_VISIBLE, None)
                .unwrap_err(),
            Wait::Memory { .. }
        ));
        assert_eq!(b.held().len(), 1);
        // The frame ended, its warp cached (the click's own estimate
        // without it): model + reduced run 1650 MB fit 3751 − 1586.
        drop(frame);
        let after = || reading(3751 * MB, 5404 * MB);
        let granted = b
            .try_reserve(
                Request::new(Class::Asked, "subject click", 2400 * MB)
                    .reduced(1650 * MB)
                    .exclusive()
                    .only_when_it_fits(),
                &after,
                false,
                Duration::ZERO,
                None,
            )
            .expect("fits now");
        assert_eq!(granted.reservation.plan(), Plan::Reduced);
    }

    #[test]
    fn a_reclaim_that_does_not_come_back_withdraws_a_run_that_must_fit() {
        let b = broker();
        static PROMISED: AtomicU64 = AtomicU64::new(GB);
        b.register_reclaim(
            "shared cache",
            1,
            || PROMISED.load(Ordering::SeqCst),
            || PROMISED.store(0, Ordering::SeqCst),
        );
        // Room 3.0 − 1.586 = 1.414 GB, reduced 2 GB: 0.586 GB short, the
        // ledger promises 1 GB but frees nothing.
        let r = || reading(3 * GB, 3 * GB);
        let wait = b
            .try_reserve(
                Request::new(Class::Asked, "subject click", 3 * GB)
                    .reduced(2 * GB)
                    .exclusive()
                    .only_when_it_fits(),
                &r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap_err();
        assert_eq!(
            wait,
            Wait::Memory {
                room: 3 * GB - floor(LENOVO),
                need: 2 * GB
            }
        );
        assert!(b.held().is_empty(), "nothing held for a run not started");
        assert!(!b.asked_active());
    }
    #[test]
    fn the_model_fetch_a_waiting_click_needs_runs_beside_it() {
        let none: [Held; 0] = [];
        let fetch = Request::new(Class::Speculative, "fetch", 700 * MB)
            .reserve(3 * GB)
            .serves_asked();
        let decode = Request::new(Class::Speculative, "decode", 700 * MB).reserve(3 * GB);
        let mut s = situation(&none, reading(3 * GB, 3 * GB));
        s.asked_waiting = true;
        // Room 1.41 GB: the fetch (no reserve beside the waiting click)
        // starts, other speculative work still waits for the click.
        assert!(matches!(decide(&fetch, &s), Decision::Grant { .. }));
        assert_eq!(decide(&decode, &s), Decision::Wait(Wait::Asked));
        // Review r2: the app at 6.6 GB of 15.86 (its speculative share
        // leaves 537 MB), 4 GB available: the fetch still starts.
        let mut s = situation(&none, reading(4 * GB, 6600 * MB));
        s.asked_waiting = true;
        assert!(matches!(decide(&fetch, &s), Decision::Grant { .. }));
        // Review r3: 2.2 GB available (room 614 MB), 2 GB of decodes the
        // ledger can let go: the fetch starts, reclaiming what it lacks.
        let mut s = situation(&none, reading(2200 * MB, 6600 * MB));
        s.asked_waiting = true;
        s.reclaimable = 2 * GB;
        assert_eq!(
            decide(&fetch, &s),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 700 * MB - (2200 * MB - floor(LENOVO))
            }
        );
        s.reclaimable = 0;
        assert!(matches!(
            decide(&fetch, &s),
            Decision::Wait(Wait::Memory { .. })
        ));
        // Not while an asked run holds its reservation.
        let click = [Held {
            exclusive: true,
            ..held(1, Class::Asked, GB, 3 * GB)
        }];
        assert_eq!(
            decide(&fetch, &situation(&click, reading(20 * GB, 3 * GB))),
            Decision::Wait(Wait::Asked)
        );
    }

    /// G74/BRK3: an AI mask answered and held while its frame renders
    /// keeps speculative work back and counts only what is still to come
    /// (the frame), so a second selection of the same photo (the webview
    /// applies a migrated photo's Subject and Sky together) starts beside
    /// it where the two whole estimates would not fit.
    #[test]
    fn a_settled_answer_counts_but_lets_the_next_request_start() {
        let b: &'static Broker = Box::leak(Box::new(Broker::new()));
        let start = reading(6 * GB, 3 * GB);
        let subject = b
            .try_reserve(
                Request::new(Class::Asked, "subject", 3 * GB).exclusive(),
                &|| start,
                false,
                Duration::ZERO,
                None,
            )
            .expect("fits");
        let sky = || Request::new(Class::Asked, "sky", 1500 * MB).exclusive();
        assert_eq!(
            b.try_reserve(sky(), &|| start, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Exclusive
        );
        // Answered: the app kept 1.6 GB of it (model, warp), the frame of
        // 1 GB is still to come.
        let r = reading(4400 * MB, 4600 * MB);
        assert!(b.asked_computing(), "computing until its answer");
        b.settle(&subject.reservation, GB, r.app);
        assert!(b.asked_active(), "held after its answer");
        assert!(!b.asked_computing(), "answered");
        // Room 4.4 − 1.59 − 1 (the frame) = 1.81 GB ≥ 1.5: Sky starts. With
        // Subject's whole 3 GB still counted (1.4 GB unspent) it would not.
        let second = b
            .try_reserve(sky(), &|| r, false, Duration::ZERO, None)
            .expect("starts");
        drop(second);
        // Speculative work and exports still wait for it.
        for class in [Class::Speculative, Class::Export] {
            assert_eq!(
                b.try_reserve(
                    Request::new(class, "decode", MB),
                    &|| r,
                    false,
                    Duration::ZERO,
                    None
                )
                .unwrap_err(),
                Wait::Asked
            );
        }
        drop(subject);
        assert!(!b.asked_active());
    }

    /// G74/OBJW7: only the photographer's request counts as computing, not
    /// an export's or speculative work, and no longer once it is released.
    #[test]
    fn only_an_unanswered_asked_request_computes() {
        let b: &'static Broker = Box::leak(Box::new(Broker::new()));
        let r = reading(8 * GB, GB);
        let others: Vec<_> = [Class::Export, Class::Speculative]
            .into_iter()
            .map(|class| {
                b.try_reserve(
                    Request::new(class, "work", MB),
                    &|| r,
                    false,
                    Duration::ZERO,
                    None,
                )
                .expect("fits")
            })
            .collect();
        assert!(!b.asked_computing(), "export and speculative work");
        let click = b
            .try_reserve(
                Request::new(Class::Asked, "click", MB).exclusive(),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .expect("fits");
        assert!(b.asked_computing());
        drop(click);
        assert!(!b.asked_computing(), "released");
        drop(others);
    }

    /// G74/OBJW4: an export's photo (it passes answers) is not held back by
    /// a click only held after its answer: with room it starts beside the
    /// hold at once; short of room it waits and asks the hold to yield. The
    /// click still comes first while it runs or waits, and the open
    /// photo's saved thumbnail (P2 that does not pass answers) still waits
    /// for the hold. Lenovo, OBJW1Q2 pair1: the next photo (1108 MB) waited
    /// 22.5 s for the 15 s hold with 3456 MB free.
    #[test]
    fn an_export_photo_passes_a_held_answer_and_asks_it_to_yield_when_short() {
        let b: &'static Broker = Box::leak(Box::new(Broker::new()));
        let start = reading(5 * GB, 3 * GB);
        let click = b
            .try_reserve(
                Request::new(Class::Asked, "AI object selection", 2092 * MB)
                    .exclusive()
                    .only_when_it_fits(),
                &|| start,
                false,
                Duration::ZERO,
                None,
            )
            .expect("fits");
        let photo = || Request::new(Class::Export, "export of a photo", 1108 * MB).passes_answers();
        let thumbnail = Request::new(Class::Export, "saved thumbnail of the open photo", MB);
        let try_photo = |r: Reading| b.try_reserve(photo(), &|| r, false, Duration::ZERO, None);
        // While the click runs, the photo waits for it and asks nothing.
        assert_eq!(try_photo(start).unwrap_err(), Wait::Asked);
        assert_eq!(b.answer_yields(), 0);

        // Answered: the app kept 1.2 GB (model, encoding, warp), 0.5 GB
        // (the frame with the mask) is still to come. Room 3.8 − 1.59 − 0.5
        // = 1.71 GB ≥ 1.108 GB: the photo starts at once beside the hold.
        let answered = reading(3800 * MB, 4200 * MB);
        b.settle(&click.reservation, 500 * MB, answered.app);
        assert!(b.asked_active(), "still held after its answer");
        let granted = try_photo(answered).expect("an export's photo passes the held answer");
        assert_eq!(b.answer_yields(), 0, "it fit: the hold keeps its caches");
        drop(granted);
        // Background P2 work still waits for the hold.
        assert_eq!(
            b.try_reserve(thumbnail, &|| answered, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Asked
        );
        assert_eq!(b.answer_yields(), 0);

        // Short of room (2.9 − 1.59 − 0.5 = 0.81 GB): it waits for memory
        // and asks the hold to yield, each attempt.
        let short = reading(2900 * MB, 4200 * MB);
        assert!(matches!(try_photo(short).unwrap_err(), Wait::Memory { .. }));
        assert_eq!(b.answer_yields(), 1);
        // The same through the joint grant of a photo and its Subject part.
        let subject =
            Request::new(Class::Export, "AI Subject selection in an export", MB).passes_answers();
        assert!(matches!(
            b.try_reserve_exports([Some(photo()), Some(subject)], &|| short)
                .unwrap_err(),
            Wait::Memory { .. }
        ));
        assert_eq!(b.answer_yields(), 2);

        // A second click that waits comes first again, and asks nothing.
        let waiting = b.waiting_asked();
        assert_eq!(try_photo(answered).unwrap_err(), Wait::Asked);
        drop(waiting);
        assert_eq!(b.answer_yields(), 2);
        drop(click);
        // Without a held answer a short photo asks no hold to yield.
        assert!(matches!(
            try_photo(reading(2000 * MB, 3 * GB)).unwrap_err(),
            Wait::Memory { .. }
        ));
        assert_eq!(b.answer_yields(), 2);
    }

    fn release_report(reservation: Reservation) -> Released {
        let report = reservation
            .broker
            .release(reservation.id, reservation.started)
            .expect("reservation still held");
        std::mem::forget(reservation);
        report
    }

    /// G74/MEMEST1: when reservations overlap (two export photos side by side,
    /// as in WQA12), `peak_growth` measures the whole process's growth, so
    /// `Released::held_estimate_at_peak` records the sum of estimates held at
    /// the exact `observe` sample where `peak_growth` was reached (a later
    /// overlapping reservation does not hide an earlier overrun), while
    /// `inner.measured` stays untouched.
    #[test]
    fn a_concurrent_release_reports_the_estimates_held_at_the_peak() {
        let b = broker();
        let r = reading(20 * GB, 2_500 * MB);

        // Alone: held_estimate_at_peak equals its own estimate.
        let solo = b
            .try_reserve(
                Request::new(Class::Export, "export of a photo", 1_148 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        b.observe(2_500 * MB + 592 * MB);
        let solo_rel = release_report(solo);
        assert!(solo_rel.alone);
        assert_eq!(solo_rel.estimate, 1_148 * MB);
        assert_eq!(solo_rel.held_estimate_at_peak, 1_148 * MB);
        assert_eq!(solo_rel.peak_growth, 592 * MB);

        // WQA12: two photos (1758 MB and 1778 MB) are both held when the app
        // peaks at +3025 MB -> both record 3536 MB held at peak.
        let p1 = b
            .try_reserve(
                Request::new(Class::Export, "export of a photo", 1_758 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        let p2 = b
            .try_reserve(
                Request::new(Class::Export, "export of a photo", 1_778 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        b.observe(2_500 * MB + 3_025 * MB);
        let p2_rel = release_report(p2);
        assert!(!p2_rel.alone);
        assert_eq!(p2_rel.estimate, 1_778 * MB);
        assert_eq!(p2_rel.held_estimate_at_peak, (1_758 + 1_778) * MB);
        assert_eq!(p2_rel.peak_growth, 3_025 * MB);
        let p1_rel = release_report(p1);
        assert!(!p1_rel.alone);
        assert_eq!(p1_rel.estimate, 1_758 * MB);
        assert_eq!(p1_rel.held_estimate_at_peak, (1_758 + 1_778) * MB);
        assert_eq!(p1_rel.peak_growth, 3_025 * MB);

        // Overrun before a neighbour starts: a 1100 MB photo peaks at +1300 MB
        // while alone, then a second 1100 MB photo starts later while growth is
        // lower. held_estimate_at_peak stays 1100 MB (catches the overrun).
        let early = b
            .try_reserve(
                Request::new(Class::Export, "export of a photo", 1_100 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        b.observe(2_500 * MB + 1_300 * MB);
        let later = b
            .try_reserve(
                Request::new(Class::Export, "export of a photo", 1_100 * MB),
                &|| r,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        b.observe(2_500 * MB + 1_000 * MB);
        let early_rel = release_report(early);
        assert!(!early_rel.alone);
        assert_eq!(early_rel.peak_growth, 1_300 * MB);
        assert_eq!(early_rel.held_estimate_at_peak, 1_100 * MB);
        drop(later);

        // Overlapped growth never fed back into estimate correction.
        assert_eq!(
            b.corrected("export of a photo", Plan::Full, 1_100 * MB),
            1_100 * MB
        );
    }

    /// G74/MEMEST1: requests with a fixed base plus a per-pixel share
    /// (`per_pixels_above`) scale only the growth above the fixed base, so a
    /// smaller photo within its estimate does not inflate a larger photo's
    /// estimate, while a genuine per-pixel overshoot scales accurately;
    /// pixel-scaled and non-scaled entries on the same label stay separate,
    /// and `hold_request` preserves pixel scaling.
    #[test]
    fn a_fixed_base_is_not_scaled_with_a_smaller_photos_pixels() {
        let b = broker();
        let r = reading(20 * GB, 3 * GB);
        let fixed = 500 * MB;
        let small = 24 * MB;
        let medium = 45 * MB;
        let big = 61 * MB;
        let req = |px: u64| {
            Request::new(Class::Export, "export of a photo", fixed + 25 * px)
                .per_pixels_above(px, fixed)
        };

        // 24 MP photo peaks at 1088 MB (under its 1100 MB estimate): 61 MP
        // stays at 500 + 25 * 61 = 2025 MB instead of 1088 * 61 / 24 = 2765 MB.
        let run = b
            .try_reserve(req(small), &|| r, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        b.observe(3 * GB + 1_088 * MB);
        drop(run);
        assert_eq!(b.corrected_need(&req(big)), fixed + 25 * big);

        // Genuine overshoot on 24 MP: 500 + 35 * 24 = 1340 MB -> 61 MP scales
        // to 500 + 35 * 61 = 2635 MB, and 12 MP scales to 500 + 35 * 12 = 920 MB.
        let run = b
            .try_reserve(req(small), &|| r, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        b.observe(3 * GB + fixed + 35 * small);
        drop(run);
        assert_eq!(b.corrected_need(&req(big)), fixed + 35 * big);
        assert_eq!(b.corrected_need(&req(12 * MB)), fixed + 35 * (12 * MB));

        // A held request (`hold_request`) preserves its pixels and fixed base:
        // a 45 MP photo held alone peaking at 1182 MB (under 1625 MB) resets
        // the last pixel-scaled measurement and does not raise 24 MP to 1182 MB.
        let held = b.hold_request(req(medium), r.app);
        assert_eq!(held.estimate(), fixed + 35 * medium);
        b.observe(3 * GB + 1_182 * MB);
        drop(held);
        assert_eq!(b.corrected_need(&req(small)), fixed + 25 * small);

        // A non-scaled request with the same label (unknown header dimensions)
        // does not cross-contaminate pixel-scaled requests.
        let unknown = Request::new(Class::Export, "export of a photo", 2 * GB);
        let run = b
            .try_reserve(unknown, &|| r, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        b.observe(3 * GB + 1_600 * MB);
        drop(run);
        assert_eq!(b.corrected_need(&req(small)), fixed + 25 * small);
        assert_eq!(
            b.corrected_need(&Request::new(
                Class::Export,
                "export of a photo",
                1_200 * MB
            )),
            1_600 * MB
        );
    }

    #[test]
    fn observe_epoch_rejects_stale_samples_when_reservations_change() {
        let b = broker();
        assert_eq!(b.sample_epoch(), None);

        let r_high = reading(20 * GB, 10 * GB);
        let req_a = Request::new(Class::Export, "job a", 1_000 * MB);
        let a = b
            .try_reserve(req_a, &|| r_high, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        let epoch_a = b.sample_epoch().expect("epoch while A is held");

        // A releases and B starts at lower memory before the stale 10 GB sample
        // is applied.
        drop(a);
        let r_low = reading(20 * GB, 2 * GB);
        let req_b = Request::new(Class::Export, "job b", 1_000 * MB);
        let b_res = b
            .try_reserve(req_b, &|| r_low, false, Duration::ZERO, None)
            .unwrap()
            .reservation;
        assert!(!b.observe_epoch(10 * GB, epoch_a));

        // A fresh sample with the current epoch applies normally.
        let epoch_b = b.sample_epoch().expect("epoch while B is held");
        assert!(b.observe_epoch(3_200 * MB, epoch_b));
        drop(b_res);
        assert_eq!(b.corrected_need(&req_b), 1_200 * MB);

        // If another reservation joins while a sample is in flight, the stale
        // epoch is also rejected so held_estimate_at_peak is not skewed.
        let c = b
            .try_reserve(
                Request::new(Class::Export, "job c", 1_000 * MB),
                &|| r_low,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        let epoch_c = b.sample_epoch().expect("epoch while C is held");
        let d = b
            .try_reserve(
                Request::new(Class::Export, "job d", 2_000 * MB),
                &|| r_low,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap()
            .reservation;
        assert!(!b.observe_epoch(4 * GB, epoch_c));

        // Releasing neighbor D while C survives must also invalidate the epoch
        // so a sample captured while both ran is not paired with C's alone sum.
        let epoch_cd = b.sample_epoch().expect("epoch while C and D are held");
        drop(d);
        assert!(!b.observe_epoch(4 * GB, epoch_cd));

        // Settling C changes its estimate without changing membership; the
        // pre-settle epoch must be rejected.
        let epoch_c_only = b.sample_epoch().expect("epoch while C is held");
        b.settle(&c, 750 * MB, Some(2_500 * MB));
        assert_eq!(b.held()[0].estimate, 1_250 * MB);
        assert!(!b.observe_epoch(4 * GB, epoch_c_only));

        drop(c);
        assert_eq!(b.sample_epoch(), None);
    }
}

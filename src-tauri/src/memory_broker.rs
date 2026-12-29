// SPDX-License-Identifier: AGPL-3.0-or-later
//! The app's memory budget (G74/BRK1): the broker of
//! `rawtonic_runtime::memory_budget` fed with this process's readings, the
//! open photo's state and the reclaim ledger's holders.
//!
//! Step 1 (this module's users): AI mask runs asked for (a click, the
//! masking tools, pending Subject/Sky layers of the open photo) and made
//! ahead, their model loads, the low-peak Subject model's background fetch,
//! the step prefetch's decodes, the multi view's background decodes, the
//! open photo's frames and saved thumbnail, and the colour noise view's
//! render input (`color_noise_view`, G74/MEMNR1). Step 2 (a later change)
//! adds exports (`Class::Export`, the rule is in the broker), AI Denoise,
//! Super Resolution, inpainting and depth: they call [`reserve`] the same
//! way.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rawtonic_runtime::memory_budget::{Broker, Class, Granted, MB, Plan, Request, Wait};
use tauri::Manager;

/// The app's broker.
pub(crate) static BROKER: Broker = Broker::new();

/// How often a waiting request asks again.
const POLL: Duration = Duration::from_millis(250);

/// How often the app's memory is read for the peaks of the reservations held.
const SAMPLE: Duration = Duration::from_millis(250);

/// What a P3 request leaves for a click on Subject on a machine where the
/// click's run is the low-peak CPU plan's (≤ 16 GiB, AI on the CPU or on a
/// GPU that shares the system memory): the model (1.0 GB), its first run
/// (+1.36 GB, x86) and the photo's warped image (≈ 0.6 GB for 51 MP) →
/// 3.0 GB; 2.0 GB with the model loaded (notes: benchmark-results/
/// memb1-2026-11-26 §4, mem21-2026-11-26). Elsewhere none: macOS with Core
/// ML and larger machines were not short in any measurement, and a click
/// there reclaims held decodes first.
pub(crate) fn click_reserve(app: &tauri::AppHandle) -> u64 {
    let total = crate::memory_pressure::total_memory();
    let shares_memory = cfg!(not(target_os = "macos")) || rawtonic_onnx::models_run_on_cpu_only();
    if total == 0 || total > rawtonic_segment::LOW_PEAK_SUBJECT_MAX_MEMORY || !shares_memory {
        return 0;
    }
    let ai_state = app.state::<crate::state::ai::AiState>();
    let loaded = crate::state::lock::lock_recover(&ai_state.models)
        .as_ref()
        .is_some_and(|models| models.subject_model.is_some());
    if loaded { 2000 * MB } else { 3000 * MB }
}

/// What a settled frame of the open photo's full decode may add, per pixel
/// of the photo: the Lenovo's new-layer frame of a 51 MP RAF (8256x6192, a
/// Subject click's own frame) grew the app by 1877–2130 MB in 8 of 8 runs,
/// the first Develop frame by 1.3–2.5 GB (WBRK1, notes: benchmark-results/
/// brk2-2026-11-27): 2130 MB / 51.1 MP → 42 bytes. The frame with a
/// pending layer's mask, building the caches again after the answer of a
/// 50 MP CR2 (8688x5792), grew it by 2251–2410 MB in 4 of 4 runs (WBRK5,
/// G74/BRK6), and the system's available memory fell by up to 4469 MB from
/// the layer's grant through that frame, 2465 MB beyond the 2004 MB the
/// layer keeps at its answer (`ai_commands`: model, warp and what the run
/// keeps): 2465 MB / 50.3 MP → 49 bytes, rounded up. Most frames reuse
/// their caches and add nothing; the hold lasts only while the frame runs.
pub(crate) const FRAME_BYTES_PER_PIXEL: u64 = 50;

/// Settled frames of the open photo's full decode started so far, and the
/// newest start number among those that ended ([`VisibleFrame`]): an AI
/// mask's answer is held until a frame started after it has ended.
static FRAMES_STARTED: AtomicU64 = AtomicU64::new(0);
static FRAMES_ENDED_UP_TO: AtomicU64 = AtomicU64::new(0);

/// The open photo's frame caches (its full-resolution transform, the
/// reduced preview bases, the warp) were let go since its last settled
/// frame (`DevelopSession::release_rebuildable`, a new source): the next
/// settled frame builds them again — 2.4–3.7 GB at 50 MP right after a
/// Subject mask on a 14 GB laptop, where the frame before had built them
/// once (WBRK2 pending-layer runs, notes: benchmark-results/
/// brk3-2026-11-27).
///
/// Releases of the frame caches so far, and the newest release a rendered
/// frame built them again after: they are gone while the second is behind
/// the first (one atomic each, so a frame under way at a release never
/// clears it, review r2/r3).
static FRAME_CACHE_RELEASES: AtomicU64 = AtomicU64::new(1);
static FRAME_CACHES_BUILT_AFTER: AtomicU64 = AtomicU64::new(0);

/// The newest release a preview base of the open photo was built from its
/// full decode after ([`note_frame_base_built`], not served from a cache):
/// a frame builds the caches again only when a base was built since the
/// release it saw. A frame served from the photo's kept base builds
/// nothing: on the Lenovo such a frame (13–17 ms) right after an idle
/// compile had let the caches go marked them built, the pending layer's
/// grant left the frame out (3003 instead of 3717 MB) and the frame with
/// the mask rebuilt them after the answer: the watchdog in 3 of 4 runs at
/// 7 GB (G74/BRK4, notes: benchmark-results/wbrk3-2026-11-27).
static FRAME_BASE_BUILT_AFTER: AtomicU64 = AtomicU64::new(0);

/// Releases of the frame caches so far, for a base build starting now
/// ([`note_frame_base_built`]).
pub(crate) fn frame_cache_releases() -> u64 {
    FRAME_CACHE_RELEASES.load(Ordering::SeqCst)
}

/// Notes that a preview base of the open photo was built from its full
/// decode, by a build that started with `releases` (`frame_cache_releases`
/// then): a release during the build is not covered. Also for a base found
/// in the reusable bases, which every release empties (the next photo's
/// base built ahead of a step).
pub(crate) fn note_frame_base_built(releases: u64) {
    FRAME_BASE_BUILT_AFTER.fetch_max(releases, Ordering::SeqCst);
}

/// Notes that the open photo's frame caches were let go.
pub(crate) fn note_frame_caches_dropped() {
    FRAME_CACHE_RELEASES.fetch_add(1, Ordering::SeqCst);
}

/// Answers held after their answer that count the frame with their mask
/// ([`hold_after_answer`]): a second selection of the photo answered with
/// it (a migrated photo's Subject and Sky) does not count it again.
static FRAMES_COUNTED_BY_ANSWERS: AtomicU64 = AtomicU64::new(0);

/// Whether a held answer already counts the frame with its mask.
pub(crate) fn frame_counted_by_an_answer() -> bool {
    FRAMES_COUNTED_BY_ANSWERS.load(Ordering::SeqCst) > 0
}

/// Whether the open photo's next settled frame builds its caches again.
pub(crate) fn frame_caches_dropped() -> bool {
    FRAME_CACHES_BUILT_AFTER.load(Ordering::SeqCst) < FRAME_CACHE_RELEASES.load(Ordering::SeqCst)
}

/// A settled frame of the open photo's full decode while it runs: its hold
/// in the broker, and when it ends rendered ([`VisibleFrame::rendered`]),
/// that the frame caches are built (a cancelled or failed frame says
/// nothing, review r1).
pub(crate) struct VisibleFrame {
    _hold: rawtonic_runtime::memory_budget::Reservation,
    started: u64,
    /// `FRAME_CACHE_RELEASES` at its start.
    releases: u64,
    rendered: bool,
}

impl VisibleFrame {
    /// The frame was rendered.
    pub(crate) fn rendered(&mut self) {
        self.rendered = true;
    }
}

impl Drop for VisibleFrame {
    fn drop(&mut self) {
        if self.rendered {
            // Its base built (or found built) after the newest release it
            // saw at its start, by it or by an earlier frame.
            if FRAME_BASE_BUILT_AFTER.load(Ordering::SeqCst) >= self.releases {
                FRAME_CACHES_BUILT_AFTER.fetch_max(self.releases, Ordering::SeqCst);
            }
            FRAMES_ENDED_UP_TO.fetch_max(self.started, Ordering::SeqCst);
        }
    }
}

/// Holds a settled frame's possible growth (`FRAME_BYTES_PER_PIXEL` ×
/// `pixels`) in the broker while it runs, so a Subject click that comes as
/// its new layer's frame starts does not take the same memory (G74/BRK2).
pub(crate) fn hold_visible_frame(pixels: u64) -> VisibleFrame {
    VisibleFrame {
        _hold: BROKER.hold(
            Class::Visible,
            "visible frame",
            pixels.saturating_mul(FRAME_BYTES_PER_PIXEL),
            crate::memory_pressure::reading().app,
        ),
        started: FRAMES_STARTED.fetch_add(1, Ordering::SeqCst) + 1,
        releases: FRAME_CACHE_RELEASES.load(Ordering::SeqCst),
        rendered: false,
    }
}

/// The longest an AI mask's reservation is held after its answer
/// ([`hold_after_answer`]): the frame with the mask took 2.6–3.1 s at 50 MP
/// on a Radeon 680M laptop when it built its caches again (WBRK2).
pub(crate) const AFTER_ANSWER_HOLD: Duration = Duration::from_secs(15);

/// Whether a frame started after `started_before` (`frames_started()` then)
/// has ended and the open photo is quiet again.
fn frame_after_settled(started_before: u64) -> bool {
    FRAMES_ENDED_UP_TO.load(Ordering::SeqCst) > started_before && !visible_busy()
}

/// What happens after an AI mask the photographer asked for is answered,
/// under the grant of its run (G74/BRK3, BRK4): the webview puts the mask in
/// its layer, the frame with the mask renders (and, when the photo's caches
/// were let go, builds them again: its base and the colour noise view's
/// render input) and the recipe and its thumbnail are saved. When the
/// run's reservation and its AI turn ended at the answer, idle shader
/// compiles started at once and let the open photo's frame caches go
/// (`memory_pressure::release_rebuildable_memory`), so the frame built them
/// again beside the model still loaded and the saved thumbnail's own
/// full-resolution warp: +2.4–3.7 GB, the Lenovo's watchdog in 2 of 2
/// pending-layer runs at 7 GB available (WBRK2).
///
/// Every answer that goes into a layer comes here (one mechanism for all:
/// Subject and Sky clicks and pending layers, object selections, Landscape
/// and People), with its run's `reservation`, or None where the run held
/// none (Landscape, People, a cached mask): then a hold of what is still to
/// come is taken. Either way it counts only what the app grew by since and
/// the frame when the caches are gone (once for a batch: a second selection
/// answered with it does not count it again), is not exclusive (another
/// selection of the photo may start beside it) and keeps speculative work,
/// the open photo's saved thumbnail and idle compiles back
/// (`memory_pressure::guard_idle_compiles` reads `asked_active`); an
/// export's photo is not held back by it (`Request::passes_answers`): it
/// starts beside it when the room (with the frame still counted) covers
/// it; when not, a hold that counts no frame yields, and one that counts
/// the frame keeps the photo from starting without its grant as a running
/// click does (G74/OBJW4: an export's next photo waited the whole 15 s
/// hold after an object click with room to spare, 22.5 s on the Lenovo).
/// It is held on a task until a frame started after the answer has ended,
/// the photo is quiet (`ai_ahead::QUIET`) and no colour noise build of it
/// is wanted or running, at most [`AFTER_ANSWER_HOLD`], until the photo is
/// left, or (counting no frame) until an export's photo is refused for
/// room beside it (`Broker::answer_yields`).
/// `asked`: the photo the mask is for (None: the open one); when another
/// photo is open by now, the webview drops the answer and nothing is held
/// (review r1).
pub(crate) fn after_answer(
    app: &tauri::AppHandle,
    asked: Option<&str>,
    reservation: Option<rawtonic_runtime::memory_budget::Reservation>,
    label: &'static str,
) {
    let Some(loaded) = crate::state::lock::lock_recover(
        &app.state::<crate::app_state::AppState>()
            .source
            .original_image,
    )
    .clone()
    .filter(|loaded| asked.is_none_or(|asked| loaded.path == asked)) else {
        return;
    };
    let pixels = u64::from(loaded.image.width()) * u64::from(loaded.image.height());
    let held = answer_hold(
        reservation,
        label,
        pixels,
        crate::memory_pressure::reading().app,
    );
    let develop_app = app.clone();
    let gone_app = app.clone();
    let (path, image) = (loaded.path, loaded.image);
    let yields_at = BROKER.answer_yields();
    hold_after_answer(
        held.reservation,
        held.counts_frame,
        move || {
            develop_app
                .state::<crate::state::develop::DevelopSession>()
                .color_noise_view
                .building()
        },
        move || {
            !crate::state::lock::lock_recover(
                &gone_app
                    .state::<crate::app_state::AppState>()
                    .source
                    .original_image,
            )
            .as_ref()
            .is_some_and(|now| now.path == path && Arc::ptr_eq(&now.image, &image))
        },
        move || BROKER.answer_yields() != yields_at,
    );
}

/// What an answer holds after it ([`after_answer`]).
struct AnswerHold {
    reservation: rawtonic_runtime::memory_budget::Reservation,
    /// It counts the frame with its mask (`frame_counted_by_an_answer`).
    counts_frame: bool,
}

/// `reservation` settled to what the app grew by since its start (with the
/// app at `app_now`) and what is still to come, or a new hold of that for an
/// answer without one: the frame building the caches again when they are
/// gone (`FRAME_BYTES_PER_PIXEL` × `pixels`), unless a held answer counts
/// it already.
fn answer_hold(
    reservation: Option<rawtonic_runtime::memory_budget::Reservation>,
    label: &'static str,
    pixels: u64,
    app_now: Option<u64>,
) -> AnswerHold {
    let counts_frame = frame_caches_dropped() && !frame_counted_by_an_answer();
    let still_to_come = if counts_frame {
        pixels.saturating_mul(FRAME_BYTES_PER_PIXEL)
    } else {
        0
    };
    let reservation = match reservation {
        Some(reservation) => {
            BROKER.settle(&reservation, still_to_come, app_now);
            reservation
        }
        None => {
            // Held after its answer like a settled run's (an export's photo
            // passes it).
            let held = BROKER.hold(Class::Asked, label, still_to_come, app_now);
            BROKER.settle(&held, still_to_come, app_now);
            held
        }
    };
    AnswerHold {
        reservation,
        counts_frame,
    }
}

/// Holds `held` (a reservation, or in tests anything) on a task until a
/// frame started after now has ended, the photo is quiet and `building`
/// says no more of its caches are being built, at most
/// [`AFTER_ANSWER_HOLD`], until `gone` says the photo was left, or, when it
/// does not count the frame, until `yields` says an export's photo was
/// refused for room beside it (`Broker::answer_yields`, G74/OBJW4: then it
/// only keeps background work back for a follow-up click, and the photo
/// must not wait for that; one that counts the frame keeps that room for
/// the frame, which starts without a grant, review r1)
/// (`counts_frame`: `held` counts the frame,
/// `frame_counted_by_an_answer` says so meanwhile).
fn hold_after_answer<T: HeldAnswer>(
    held: T,
    counts_frame: bool,
    building: impl Fn() -> bool + Send + 'static,
    gone: impl Fn() -> bool + Send + 'static,
    yields: impl Fn() -> bool + Send + 'static,
) {
    let started_before = FRAMES_STARTED.load(Ordering::SeqCst);
    let start = Instant::now();
    if counts_frame {
        FRAMES_COUNTED_BY_ANSWERS.fetch_add(1, Ordering::SeqCst);
    }
    tauri::async_runtime::spawn(async move {
        let why = loop {
            if frame_after_settled(started_before) && !building() {
                break "the frame with the mask settled";
            }
            if gone() {
                break "the photo was left";
            }
            if !counts_frame && yields() {
                break "an export's photo waits for its room";
            }
            if start.elapsed() >= AFTER_ANSWER_HOLD {
                break "time limit";
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        log::info!(
            "memory broker: {} held {} ms after its answer ({why}); {}",
            held.label(),
            start.elapsed().as_millis(),
            crate::memory_pressure::memory_line()
        );
        drop(held);
        if counts_frame {
            FRAMES_COUNTED_BY_ANSWERS.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

/// What [`hold_after_answer`] holds: its label for the log.
trait HeldAnswer: Send + 'static {
    fn label(&self) -> &'static str;
}

impl HeldAnswer for rawtonic_runtime::memory_budget::Reservation {
    fn label(&self) -> &'static str {
        rawtonic_runtime::memory_budget::Reservation::label(self)
    }
}

/// Bytes per pixel a saved thumbnail of the open photo may add while it
/// renders from the full decode: its retouched copy and warp and the render
/// from them. The thumbnails that rendered from the decode after a
/// pending layer's or a click's answer peaked at +1561–2021 MB (the
/// broker's samples of the app) for 50.3–51.1 MP in 4 of 4 runs (WBRK5),
/// and one took the Lenovo below the floor from a grant of 24 bytes per
/// pixel (1207 MB, room 1543 MB; G74/BRK6): 2021 MB / 50.3 MP → 40 bytes,
/// rounded up.
pub(crate) const THUMBNAIL_BYTES_PER_PIXEL: u64 = 42;

/// Extra full-resolution RAW decode overhead when an open photo's saved
/// thumbnail cannot reuse `original_image` (for example right after Negative
/// was toggled and no replacement decode arrived). Added on top of
/// `THUMBNAIL_BYTES_PER_PIXEL` (`42 + 20 = 62` B/px). In warm headless Metal
/// runs on synthetic uncompressed Bayer DNGs after a normal thumbnail
/// (3.1–50.3 MP, G64/NGA4), the fallback grew by ~120–145 MiB fixed plus
/// 19–20 B/px: 62 B/px covered every 12.6 MP and 50.3 MP run and was 23 MiB
/// short once at 3.1 MP. A ~0.9 GiB fixed cold cost also occurred on the
/// process's first normal GPU render; whether app-start prewarm finishes
/// before the first save has not been measured.
pub(crate) const THUMBNAIL_DECODE_BYTES_PER_PIXEL: u64 = AI_DENOISE_DECODE_BYTES_PER_PIXEL;

/// What became of a saved thumbnail of the open photo asking to render
/// from its full decode ([`admit_open_photo_thumbnail`]).
pub(crate) enum ThumbnailAdmission {
    /// It renders now, counted in the budget, alone.
    Admitted(
        rawtonic_runtime::memory_budget::Reservation,
        std::sync::MutexGuard<'static, ()>,
    ),
    /// A newer save of the photo renders it instead.
    Superseded,
    /// The photo is no longer the open one: it renders as any other
    /// photo's (its preview, not the decode).
    Left,
}

/// One saved thumbnail of the open photo renders from its full decode at a
/// time.
static THUMBNAIL_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Admits a saved thumbnail of the open photo (`pixels` of its full decode)
/// to render from that decode: one at a time, not while the open photo's
/// decode or a frame of it is under way, and as export-class work
/// (`Class::Export`) of `THUMBNAIL_BYTES_PER_PIXEL`: not while a request of
/// the photographer runs, waits or is held after its answer, and only with
/// room for it. Beside the frame with a new mask the frame's and the
/// thumbnail's full-resolution warps came to +2.4–3.7 GB (WBRK2); one after
/// the other the peak is the larger one. It waits as long as it takes
/// (review r1: a time limit started the warp beside the work it waited
/// for), until a newer save supersedes it or the photo is left.
pub(crate) fn admit_open_photo_thumbnail(
    pixels: u64,
    cached_base: impl Fn() -> Option<u64>,
    mut needs_full_decode: impl FnMut() -> bool,
    superseded: impl Fn() -> bool,
    left: impl Fn() -> bool,
) -> ThumbnailAdmission {
    let start = Instant::now();
    loop {
        if superseded() {
            return ThumbnailAdmission::Superseded;
        }
        if left() {
            return ThumbnailAdmission::Left;
        }
        if !visible_busy() {
            let turn = match THUMBNAIL_TURN.try_lock() {
                Ok(turn) => Some(turn),
                Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => None,
            };
            // Asked at each attempt with the turn (the sidecar is read):
            // the Library's thumbnails may push the cached base out
            // meanwhile, or the replacement open-photo decode may have landed.
            if let Some(turn) = turn
                && let Ok(granted) = BROKER.try_reserve(
                    open_photo_thumbnail_request(pixels, cached_base(), needs_full_decode()),
                    &crate::memory_pressure::reading,
                    false,
                    start.elapsed(),
                    None,
                )
            {
                if start.elapsed() >= Duration::from_millis(100) {
                    log_grant(&granted, start.elapsed());
                }
                ensure_sampler();
                return ThumbnailAdmission::Admitted(granted.reservation, turn);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The budget's request of a saved thumbnail of the open photo rendering
/// from its full decode of `pixels` ([`admit_open_photo_thumbnail`]), from a
/// full-RAW fallback decode when `needs_full_decode` is set, or from the base
/// of `cached_base` pixels its last render cached: no full-resolution copy
/// (+0 MB in 4 of 4 such renders in WBRK5), but the flip, straighten and crop
/// of that base, counted at the same bytes per pixel of the base (review r3:
/// a tight crop keeps it at up to full resolution). Either takes its turn
/// after the frame and the photographer's requests.
fn open_photo_thumbnail_request(
    pixels: u64,
    cached_base: Option<u64>,
    needs_full_decode: bool,
) -> Request {
    // Labels of their own: the broker corrects an estimate by its label's
    // measured peaks, and a rebuild's must not raise a cached render's
    // (review r2).
    if let Some(base) = cached_base {
        Request::new(
            Class::Export,
            "saved thumbnail of the open photo from its cached base",
            base.min(pixels).saturating_mul(THUMBNAIL_BYTES_PER_PIXEL),
        )
    } else if needs_full_decode {
        Request::new(
            Class::Export,
            "saved thumbnail of the open photo with full decode",
            pixels.saturating_mul(THUMBNAIL_BYTES_PER_PIXEL + THUMBNAIL_DECODE_BYTES_PER_PIXEL),
        )
    } else {
        Request::new(
            Class::Export,
            "saved thumbnail of the open photo",
            pixels.saturating_mul(THUMBNAIL_BYTES_PER_PIXEL),
        )
    }
}

/// The pixels of the photo at `path` as its header gives them (a RAW's
/// frame, another image's dimensions), without decoding it: what the
/// budget's per-pixel estimates of an export, an AI Denoise decode or a fill
/// scale with. None when the header cannot tell (or the file is an offline
/// cloud placeholder: it is not read for this).
pub(crate) fn photo_pixels(path: &std::path::Path) -> Option<u64> {
    if rawtonic_fs::is_cloud_placeholder(path) {
        return None;
    }
    let (width, height) = if crate::formats::is_raw_file(path) {
        // Mapped without read-ahead: only the header is read.
        let source = rawler::rawsource::RawSource::new_lazy(path).ok()?;
        rawtonic_rawdecode::source_frame::frame(&source, 0)?.size()
    } else {
        image::image_dimensions(path).ok()?
    };
    Some(u64::from(width) * u64::from(height)).filter(|&pixels| pixels > 0)
}

/// What a photo of an export may add while it is exported, with one recipe
/// and the export processor made: its decode, the render and the encode,
/// `EXPORT_PHOTO_BYTES` and `EXPORT_BYTES_PER_PIXEL` per pixel of its
/// source. The app's headless exports on the Mac mini M4 Pro (notes:
/// benchmark-results/memnr2-2026-11-30) grew it beyond the processor
/// (`EXPORT_PROCESSOR_BYTES`) by 962 / 1268 / 1527 MB for one 24 / 45.7 /
/// 61.2 MP photo alone (≈ 600 MB + 15 bytes per pixel) and by 771 / 1222 /
/// 1614 MB for each of four side by side (≈ 230 MB + 23 bytes per pixel),
/// JPEG and 16-bit TIFF alike: 500 MB + 25 bytes per pixel is 14–30 %
/// above the largest of each size.
pub(crate) const EXPORT_PHOTO_BYTES: u64 = 500 * MB;
pub(crate) const EXPORT_BYTES_PER_PIXEL: u64 = 25;

/// What each further recipe of the photo adds per source pixel (its own
/// encode and file after the shared main pass): a 16-bit TIFF beside a JPEG
/// added nothing measurable at 24 MP and 380 MB (6.2 bytes per pixel) at
/// 61.2 MP → 8.
pub(crate) const EXPORT_RECIPE_BYTES_PER_PIXEL: u64 = 8;

/// What 2× Super Resolution adds per source pixel (its tiles and the four
/// times larger image): +16–19 bytes per pixel over the same export without
/// it at 24 and 45.7 MP → 25.
pub(crate) const SUPER_RESOLUTION_BYTES_PER_PIXEL: u64 = 25;

/// What an export's GPU processor takes while it is made (its textures and
/// pipelines), held at an export's start when it is not kept from an
/// earlier run (`hold_export_processor`): a headless export of a 0.5 MP
/// JPEG grew the app by 341 MB in all → 400 MB.
pub(crate) const EXPORT_PROCESSOR_BYTES: u64 = 400 * MB;

/// What AI Denoise adds per source pixel to a decode that runs it (the
/// mosaic network's input, output and tiles): +14.8 bytes per pixel between
/// 24 and 61.2 MP over the same export without it in a first run, +188 MB
/// (7.8 bytes per pixel) for a second 24 MP photo after it → 20.
pub(crate) const AI_DENOISE_BYTES_PER_PIXEL: u64 = 20;

/// What AI Denoise's first run in the app adds besides (the network's
/// working memory, kept while its denoiser stays loaded, until
/// `ai_denoise::unload` drops it; a reloaded denoiser is a new instance and
/// counts its first run again): Full quality (the mixed-precision Core ML network on Apple
/// silicon) 6.5 GB beyond the same export without it at 24, 45.7 and 61.2
/// MP on the Mac mini, and Develop's decode with it 8.4 / 9.2 GB in all at
/// 24 / 61.2 MP (with `AI_DENOISE_DECODE_BYTES_PER_PIXEL`) → 7.5 GB; Fast
/// quality (ONNX Runtime) 1.1–1.2 GB beyond the export, Develop's decode
/// 1.76 GB in all at 24 MP → 1.5 GB. The X-Trans network has a figure of
/// its own off macOS ([`Network::XTrans`]).
///
/// Elsewhere Full is MatchFilter on ONNX Runtime, which needs far less
/// (WINMEM1): Develop's decode of a 24.3 MP NEF with it grew the app by
/// 3452 MB at its peak on the Linux CPU runtime (the broker's sampled peak),
/// and a 24 MP Full run took a 15 GB Windows laptop from 2.7 to 5.9 GiB
/// private (WINRAM1, ≈ 3.4 GB); less the decode's per-pixel parts (40
/// bytes per pixel, 0.97 GB) that leaves ≈ 2.5 GB → 3.0 GB. It takes that
/// again for every run, not only the first ([`keeps_first_run`]).
#[cfg(target_os = "macos")]
pub(crate) const AI_DENOISE_FIRST_RUN_FULL_BYTES: u64 = 7_500 * MB;
#[cfg(not(target_os = "macos"))]
pub(crate) const AI_DENOISE_FIRST_RUN_FULL_BYTES: u64 = 3_000 * MB;
pub(crate) const AI_DENOISE_FIRST_RUN_FAST_BYTES: u64 = 1_500 * MB;

/// What the X-Trans network takes beyond the decode's per-pixel parts in
/// every run, first or not (it keeps nothing of a run for the next): a 24 MP
/// X-Trans RAF in Develop grew the app by 0.87–0.99 GB on the Linux CPU
/// runtime (WINMEM1X, 10 first and 10 second runs) and by 0.91–1.17 GB on
/// CUDA (WINMEM1C, 4 runs; 1.17 GB in the first run of the session its GPU
/// check handed over), against the 0.94 GB of its 40 bytes per pixel (+0.23
/// GB at most) → 300 MB. Before, it
/// was counted with the recipe's quality: 2.4 or 3.9 GB for one run.
const AI_DENOISE_EVERY_RUN_XTRANS_BYTES: u64 = 300 * MB;

/// What the Fast network takes again in a later run, beyond its per-pixel
/// part, after its first run's working memory was kept: on ONNX Runtime's
/// CPU provider Develop's later runs of a 24.3 MP NEF grew the app by
/// 1106–1139 MB against a 973 MB hold (+13–17%); with the extra 200 MB
/// the validation held 1173 MB and measured 1105 MB.
/// Source in the private notes repository (see CLAUDE.local.md):
/// notes: benchmark-results/winmem1c-2026-12-07/REPORT.md. With CUDA they stayed
/// within the per-pixel parts (0.90–0.96 GB, WINMEM1C). macOS unchanged
/// (not measured there).
#[cfg(not(target_os = "macos"))]
const AI_DENOISE_LATER_RUN_FAST_BYTES: u64 = 200 * MB;
#[cfg(target_os = "macos")]
const AI_DENOISE_LATER_RUN_FAST_BYTES: u64 = 0;

/// The AI Denoise network a decode runs, for its memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Network {
    /// Full quality: Core ML on macOS, MatchFilter on ONNX Runtime elsewhere.
    Full,
    /// The loaded Full ONNX model is on CUDA. Its CPU fallback adds a
    /// separate hold before inference (`counting_ai_denoise`).
    FullCuda,
    Fast,
    /// The X-Trans network (an X-Trans photo, AI Denoise from version 6),
    /// off macOS; on macOS it is still counted as the recipe's quality (not
    /// measured there).
    XTrans,
}

impl Network {
    /// The recipe's quality (`fast`), or the X-Trans network when it alone
    /// denoises the photo (`xtrans_only`) off macOS.
    pub(crate) fn of(xtrans_only: bool, fast: bool) -> Self {
        Self::of_on(cfg!(target_os = "macos"), xtrans_only, fast)
    }

    fn of_on(macos: bool, xtrans_only: bool, fast: bool) -> Self {
        match (xtrans_only && !macos, fast) {
            (true, _) => Network::XTrans,
            (false, true) => Network::Fast,
            (false, false) => Network::Full,
        }
    }

    /// The network `denoise` runs: [`Network::of`] with `xtrans_only` from
    /// its denoiser (one for a photo whose sensor is not known ahead holds
    /// both networks and counts as the recipe's quality).
    pub(crate) fn of_denoise(
        denoise: &rawtonic_rawdecode::mosaic_denoise::MosaicDenoise,
        fast: bool,
    ) -> Self {
        let identity = denoise.denoiser.result_identity();
        Self::of(
            identity.starts_with(rawtonic_denoise::XTRANS_MODEL_ID),
            fast,
        )
    }

    /// A photo can use the smaller Full plan once its Bayer provider is known.
    pub(crate) fn for_loaded_denoiser(
        denoise: &rawtonic_rawdecode::mosaic_denoise::MosaicDenoise,
        fast: bool,
    ) -> Self {
        let network = Self::of_denoise(denoise, fast);
        if network == Self::Full && denoise.denoiser.uses_cuda() {
            Self::FullCuda
        } else {
            network
        }
    }

    /// Its first run's working memory ([`keeps_first_run`]).
    fn first_run_bytes(self) -> u64 {
        match self {
            Network::Full => AI_DENOISE_FIRST_RUN_FULL_BYTES,
            Network::Fast => AI_DENOISE_FIRST_RUN_FAST_BYTES,
            Network::FullCuda | Network::XTrans => 0,
        }
    }

    /// What a later run takes again beyond its per-pixel part once its
    /// first run's working memory is kept (`warm`).
    fn later_run_bytes(self) -> u64 {
        match self {
            Network::Fast => AI_DENOISE_LATER_RUN_FAST_BYTES,
            Network::Full | Network::FullCuda | Network::XTrans => 0,
        }
    }

    /// What every run takes beyond its per-pixel part, first or not.
    fn every_run_bytes(self) -> u64 {
        match self {
            // The RTX 3080 measurements in docs/testing/GPU_MEMORY.md
            // include Develop decode. Its per-pixel parts count 960 MB
            // at 24 MP; keep 200 MB for provider/allocator variation.
            // notes: benchmark-results/g74gpu-2026-12-08/REPORT.md
            Network::FullCuda => 200 * MB,
            Network::Full | Network::Fast => 0,
            Network::XTrans => AI_DENOISE_EVERY_RUN_XTRANS_BYTES,
        }
    }
}

/// What the decode itself adds per pixel of the open photo when AI Denoise
/// runs in it (Develop's hold counts the whole decode: no other reservation
/// counts the open photo's decode): its full-resolution buffers, ≈ 15 bytes
/// per pixel beside the network's measured part → 20.
pub(crate) const AI_DENOISE_DECODE_BYTES_PER_PIXEL: u64 = 20;

/// What the budget saw of a loaded denoiser (`AiState::denoisers`, by its
/// instance; [`counting_ai_denoise`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// Its network ran: its first run's working memory is taken, and stays
    /// (until the denoiser is unloaded: its entry goes with it). Only for
    /// a network that keeps it ([`keeps_first_run`]).
    Ran,
    /// A decode found its result in AI Denoise's disk cache: the network did
    /// not run. Develop's decode leaves its first run out (browsing cached
    /// photos must not hold it each time); an export's photos still count it
    /// (a later photo may miss the cache, G74/MEMNR3), but one alone starts
    /// without it ([`export_requests`]). When the network does run, a
    /// decode whose estimate left the first run out holds it then.
    Cached,
}

/// The denoisers seen, as weak references (a denoiser for a photo whose
/// sensor is not known ahead, `SensorDenoisers`, is a new instance per
/// decode: its entry goes when it does, and its address cannot be taken
/// by another while the entry lives).
#[allow(clippy::type_complexity)]
static SEEN_DENOISERS: std::sync::Mutex<
    Vec<(
        std::sync::Weak<dyn rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser>,
        Seen,
    )>,
> = std::sync::Mutex::new(Vec::new());

type Denoiser = Arc<dyn rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser>;

fn seen(denoiser: &Denoiser) -> Option<Seen> {
    let mut all = crate::state::lock::lock_recover(&SEEN_DENOISERS);
    all.retain(|(weak, _)| weak.strong_count() > 0);
    all.iter()
        .find(|(weak, _)| std::ptr::addr_eq(weak.as_ptr(), Arc::as_ptr(denoiser)))
        .map(|&(_, seen)| seen)
}

fn note_seen(denoiser: &Denoiser, now: Seen) {
    let mut all = crate::state::lock::lock_recover(&SEEN_DENOISERS);
    all.retain(|(weak, _)| weak.strong_count() > 0);
    match all
        .iter_mut()
        .find(|(weak, _)| std::ptr::addr_eq(weak.as_ptr(), Arc::as_ptr(denoiser)))
    {
        // A network that ran stays run.
        Some((_, seen)) => {
            if *seen != Seen::Ran {
                *seen = now;
            }
        }
        None => all.push((Arc::downgrade(denoiser), now)),
    }
}

/// Whether Develop's estimate of a decode with `denoise` leaves its first
/// run out: its network ran, or a decode found its result cached (`Seen`).
pub(crate) fn ai_denoise_warm(denoise: &rawtonic_rawdecode::mosaic_denoise::MosaicDenoise) -> bool {
    seen(&denoise.denoiser).is_some()
}

/// Whether `denoise`'s network ran this session (its first run's working
/// memory is taken and stays): only then an export photo's estimate leaves
/// the first run out (G74/MEMNR3; a cached result says nothing about the
/// next photo's).
pub(crate) fn ai_denoise_ran(denoise: &rawtonic_rawdecode::mosaic_denoise::MosaicDenoise) -> bool {
    denoiser_ran(&denoise.denoiser)
}

/// Whether `denoiser`'s network ran this session (`ai_denoise_ran`).
pub(crate) fn denoiser_ran(denoiser: &Denoiser) -> bool {
    seen(denoiser) == Some(Seen::Ran)
}

/// Whether AI Denoise's `network` keeps its first run's working
/// memory for its next runs, so a network that ran or found its result
/// cached is noted (`Seen`) and later estimates leave the first run out
/// (one that does not is never noted: every estimate counts it). Full on
/// macOS (Core ML) does. Elsewhere Full is MatchFilter on ONNX Runtime,
/// which takes it again for every run (WINMEM1X, Linux CPU, a 24.3 MP NEF
/// in Develop, 5 runs each: the first run grew the app by 3.74–3.84 GB, the
/// next one in the same process, the network loaded, by 3.75–4.04 GB
/// again, falling back to the start between). Fast's later runs there grew
/// it by 1.10–1.14 GB against the 0.97 GB of its per-pixel parts, so it
/// still counts as keeping it, with what a later run takes again
/// (`AI_DENOISE_LATER_RUN_FAST_BYTES`), not 1.5 GB more each time.
/// The X-Trans network has no first run of its own to keep
/// (`AI_DENOISE_EVERY_RUN_XTRANS_BYTES`).
fn keeps_first_run(macos: bool, network: Network) -> bool {
    match network {
        Network::Full => macos,
        Network::Fast => true,
        Network::FullCuda | Network::XTrans => false,
    }
}

/// Watches a decode's AI Denoise for the budget ([`counting_ai_denoise`]).
struct DenoiseWatch {
    denoiser: Denoiser,
    applied: Arc<AtomicBool>,
    ran: AtomicBool,
    /// Its network keeps its first run's working memory
    /// ([`keeps_first_run`]): only then a run or a cache hit is noted (`Seen`).
    keeps_first_run: bool,
    /// Its estimate left the first run out: held when the network runs
    /// after all, unless another decode's run took it first.
    hold_first_run: Option<(Class, u64)>,
    held: std::sync::Mutex<Option<rawtonic_runtime::memory_budget::Reservation>>,
}

impl DenoiseWatch {
    fn network_runs(&self) {
        if self.ran.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some((class, bytes)) = self.hold_first_run
            && seen(&self.denoiser) != Some(Seen::Ran)
        {
            *crate::state::lock::lock_recover(&self.held) =
                Some(held_for(class, "AI Denoise's first run", bytes));
        }
        if self.keeps_first_run {
            note_seen(&self.denoiser, Seen::Ran);
        }
    }
}

impl Drop for DenoiseWatch {
    fn drop(&mut self) {
        // Developed without its network: the result was cached. A network
        // that takes its first run's working memory again for every run is
        // not noted: each decode's estimate counts it before the network
        // starts (WINMEM1X review r1), browsing cached photos included.
        if self.keeps_first_run
            && self.applied.load(Ordering::SeqCst)
            && !self.ran.load(Ordering::SeqCst)
        {
            note_seen(&self.denoiser, Seen::Cached);
        }
    }
}

/// `denoise` (AI Denoise's `network`) for a decode: the budget learns
/// when its network runs (its first progress report) or that the decode
/// found its result cached. Unless the decode's estimate counted the first
/// run (`first_run_counted`), the first run is held as `class` work (it
/// never waits) until the decode ends when the network runs and had not
/// run before. Its earlier progress reports still arrive.
pub(crate) fn counting_ai_denoise(
    denoise: rawtonic_rawdecode::mosaic_denoise::MosaicDenoise,
    network: Network,
    class: Class,
    first_run_counted: bool,
) -> rawtonic_rawdecode::mosaic_denoise::MosaicDenoise {
    counting_ai_denoise_keeping(
        denoise,
        network,
        class,
        first_run_counted,
        keeps_first_run(cfg!(target_os = "macos"), network),
    )
}

/// `counting_ai_denoise` with whether the network keeps its first run's
/// working memory (`keeps_first_run`) given.
fn counting_ai_denoise_keeping(
    mut denoise: rawtonic_rawdecode::mosaic_denoise::MosaicDenoise,
    network: Network,
    class: Class,
    first_run_counted: bool,
    keeps_first_run: bool,
) -> rawtonic_rawdecode::mosaic_denoise::MosaicDenoise {
    let first_run = network.first_run_bytes();
    let hold_first_run = (!first_run_counted && first_run > 0).then_some((class, first_run));
    let watch = Arc::new(DenoiseWatch {
        denoiser: Arc::clone(&denoise.denoiser),
        applied: Arc::clone(&denoise.applied),
        ran: AtomicBool::new(false),
        keeps_first_run,
        hold_first_run,
        held: std::sync::Mutex::new(None),
    });
    let told = denoise.progress.take();
    if network == Network::FullCuda {
        let hold = std::sync::OnceLock::new();
        denoise.before_cpu = Some(Arc::new(move || {
            hold.get_or_init(|| {
                held_for(
                    class,
                    "AI Denoise Full CPU fallback",
                    AI_DENOISE_FIRST_RUN_FULL_BYTES,
                )
            });
        }));
    }
    denoise.progress = Some(Arc::new(move |done, total| {
        watch.network_runs();
        if let Some(told) = &told {
            told(done, total);
        }
    }));
    denoise
}

/// What AI Denoise's `network` adds to a decode of `pixels`: its first
/// run's working memory unless it is left out (`warm`, `ai_denoise_warm`:
/// then what a later run takes again), what it takes in every run and its
/// per-pixel part. Two first-run photos of an export side by side grew the
/// app by 9.1 GB, one alone by 8.1 GB: a second one beside the first is
/// counted with the first run again (an overestimate on the safe side).
fn ai_denoise_bytes(pixels: u64, network: Network, warm: bool) -> u64 {
    let first = if warm {
        network.later_run_bytes()
    } else {
        network.first_run_bytes()
    };
    first
        .saturating_add(network.every_run_bytes())
        .saturating_add(pixels.saturating_mul(AI_DENOISE_BYTES_PER_PIXEL))
}

/// What loading the Fast network adds in a fresh process (G74/AIMEM9, Linux,
/// 3 runs each: RSS at the setup's peak, ONNX Runtime's own start included):
/// 624 MB with CUDA (+294 MB VRAM, not counted here) and 114 MB on the CPU;
/// a reload 48–94 MB. One figure per provider with room for spread.
const FAST_DENOISE_LOAD_CUDA_BYTES: u64 = 750 * MB;
const FAST_DENOISE_LOAD_CPU_BYTES: u64 = 150 * MB;

/// What loading the Full network (MatchFilter on ONNX Runtime, every
/// platform but macOS) adds in a fresh process, measured as the Fast one
/// (WINMEM1, Linux, 3 runs each, the provider's verdict already saved):
/// 671 MB with CUDA and 124 MB on the CPU (the same probe gave Fast 625
/// and 115 MB, as AIMEM9). One figure per provider with room for spread.
const FULL_DENOISE_LOAD_CUDA_BYTES: u64 = 800 * MB;
const FULL_DENOISE_LOAD_CPU_BYTES: u64 = 150 * MB;

/// What loading the X-Trans network adds in a fresh process, measured as
/// the Full one (WINMEM1C, Linux, 3 runs each, the verdict saved): 642 MB
/// with CUDA and 137 MB on the CPU, below the 750/150 MB holds.
/// Source in the private notes repository (see CLAUDE.local.md):
/// notes: benchmark-results/winmem1c-2026-12-07/REPORT.md. It stays loaded with its
/// denoiser (the app ~0.3 GB above its start after a CPU run, WINMEM1X).
const XTRANS_DENOISE_LOAD_CUDA_BYTES: u64 = 750 * MB;
const XTRANS_DENOISE_LOAD_CPU_BYTES: u64 = 150 * MB;

/// The AI Denoise network a load reserves for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DenoiseLoad {
    // Only the ONNX loader builds it, and macOS loads Full through Core ML.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Full,
    /// Full, whose first load also runs the GPU check (GPUCHK1: the check
    /// before the first run, inside the load): the check's own figure,
    /// 3.1-3.5 GB measured beside the 0.8 GB of the load.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    FullChecked,
    Fast,
    XTrans,
}

/// What a network's load reserves. macOS keeps none (AIMEM4: the session
/// stayed inside the allowance; Core ML loads Full there); elsewhere
/// `cpu_only` (models kept on the CPU by policy) picks the CPU figure, else
/// the one for CUDA, the upper bound while the provider is not yet chosen.
fn denoise_load_bytes(network: DenoiseLoad, macos: bool, cpu_only: bool) -> u64 {
    match (macos, network, cpu_only) {
        (true, _, _) => 0,
        (false, DenoiseLoad::Fast, true) => FAST_DENOISE_LOAD_CPU_BYTES,
        (false, DenoiseLoad::Fast, false) => FAST_DENOISE_LOAD_CUDA_BYTES,
        (false, DenoiseLoad::Full, true) => FULL_DENOISE_LOAD_CPU_BYTES,
        (false, DenoiseLoad::Full, false) => FULL_DENOISE_LOAD_CUDA_BYTES,
        // Only asked where the GPU may be used (`cpu_only` is false).
        (false, DenoiseLoad::FullChecked, _) => FULL_DENOISE_CHECK_BYTES,
        (false, DenoiseLoad::XTrans, true) => XTRANS_DENOISE_LOAD_CPU_BYTES,
        (false, DenoiseLoad::XTrans, false) => XTRANS_DENOISE_LOAD_CUDA_BYTES,
    }
}

/// Reserves a network's load (`denoise_load_bytes`) as a request of the
/// photographer, like a fill: None when `give_up` says so first or where
/// nothing is reserved. The caller holds the reservation until the load
/// ends.
pub(crate) async fn reserve_denoise_load(
    network: DenoiseLoad,
    cpu_only: bool,
    give_up: impl FnMut() -> Option<&'static str>,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    let bytes = denoise_load_bytes(network, cfg!(target_os = "macos"), cpu_only);
    if bytes == 0 {
        return None;
    }
    let label = match network {
        DenoiseLoad::Full => "AI Denoise load (Full)",
        DenoiseLoad::FullChecked => "AI Denoise load (Full, GPU check)",
        DenoiseLoad::Fast => "AI Denoise load (Fast)",
        DenoiseLoad::XTrans => "AI Denoise load (X-Trans)",
    };
    let request = Request::new(Class::Asked, label, bytes);
    reserve(request, || Class::Asked, give_up, None, None)
        .await
        .ok()
        .map(|granted| granted.reservation)
}

/// What an idle GPU check of an AI Denoise network (`rawtonic_onnx`'s
/// `on_idle_check`, once per network, GPU and install: its CPU run, its GPU
/// session and run) grows the app by while it runs, measured in Develop
/// with the network loaded on the CPU, whose session the check's CPU run
/// borrows (WINMEM1C, Linux, RTX 3080, the CUDA check and the WebGPU check
/// one after the other, the two together over the app before them): Fast
/// 0.64–0.70 GB, X-Trans 0.65–0.80 GB (4 runs each), Full 3.52–3.76 GB (3
/// runs; the CUDA check alone 3.02–3.21 GB, the WebGPU check up to 3.43
/// GB). A fresh process that checks inside its first load grew by 1.14 /
/// 1.20 / 3.53 GB, ONNX Runtime's start and a CPU session of its own
/// included (the CLI's way).
const FAST_DENOISE_CHECK_BYTES: u64 = 800 * MB;
const XTRANS_DENOISE_CHECK_BYTES: u64 = 1_000 * MB;
// Use 4,600 MB for the shared Full check estimate to cover the largest
// observed check so far. AIMEMR10W measured one Windows run with a 15.5 GB
// machine, Radeon 680M and WebGPU forced, on a 26 MP Bayer photo without
// a saved GPU verdict. The broker observed +4,585 MB while the inline
// check held 4,000 MB for 16.7 s (CPU then GPU), with 6.3 GB free at start.
// This is evidence for the inline case only; idle and discrete Windows
// GPU checks were not measured. See notes: benchmark-results/aimemr10w-2026-12-08/REPORT.md.
const FULL_DENOISE_CHECK_BYTES: u64 = 4_600 * MB;

/// A provisional reserve for checks without their own RSS measurements.
const UNMEASURED_GPU_CHECK_BYTES: u64 = 4_000 * MB;

/// Separate labels keep measurements from one network out of another's estimate.
fn check_memory(kind: rawtonic_onnx::ModelKind, file: &str, class: Class, macos: bool) -> Request {
    let measured = match file {
        rawtonic_denoise::ONNX_MODEL => {
            Some(("AI Denoise GPU check (Full)", FULL_DENOISE_CHECK_BYTES))
        }
        rawtonic_denoise::FAST_ONNX_MODEL => {
            Some(("AI Denoise GPU check (Fast)", FAST_DENOISE_CHECK_BYTES))
        }
        rawtonic_denoise::XTRANS_ONNX_MODEL => {
            Some(("AI Denoise GPU check (X-Trans)", XTRANS_DENOISE_CHECK_BYTES))
        }
        _ => None,
    };
    if let Some((label, bytes)) = measured {
        let request = Request::new(class, label, bytes);
        return match (macos, class) {
            (false, Class::Speculative) => request.only_when_it_fits().exclusive(),
            (false, _) => request.only_when_it_fits(),
            (true, _) => request,
        };
    }
    // Account for this work while it runs. Until measured, the estimate
    // does not decide whether a model may be qualified for its GPU.
    let label = match file {
        rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME => "subject GPU check (low peak)",
        rawtonic_superres::CPU_ONNX_FILE => "super-resolution GPU check (CPU graph)",
        rawtonic_superres::SINGLE_ONNX_FILE => "super-resolution GPU check (single graph)",
        rawtonic_superres::GPU_ONNX_FILE => "super-resolution GPU check (FP16 graph)",
        _ => kind.name(),
    };
    Request::new(class, label, UNMEASURED_GPU_CHECK_BYTES)
}

fn hold_check_now(request: Request) -> rawtonic_onnx::CheckReservation {
    let held = BROKER.hold_request(request, crate::memory_pressure::reading().app);
    ensure_sampler();
    log::info!(
        "memory broker: {} ({}) starts with a provisional hold (estimate {} MB); {}",
        held.label(),
        held.class().name(),
        held.estimate() / MB,
        crate::memory_pressure::memory_line()
    );
    Arc::new(held)
}

fn check_file<'a>(check: &rawtonic_onnx::IdleCheck<'a>) -> &'a str {
    check
        .path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or_default()
}

/// An unchecked fallback provider and callers without a preflight need
/// their own grant. A short wait lets other work yield without stalling
/// the load indefinitely. A deferred check leaves no verdict behind.
fn hold_inline_check(
    check: &rawtonic_onnx::IdleCheck<'_>,
) -> Option<rawtonic_onnx::CheckReservation> {
    let request = check_memory(
        check.kind,
        check_file(check),
        Class::Asked,
        cfg!(target_os = "macos"),
    );
    if !request.fits_only {
        return Some(hold_check_now(request));
    }
    reserve_blocking(
        request,
        || crate::load_cancel::load_cancelled().then_some("cancelled"),
        None,
        Some(Duration::from_secs(2)),
    )
    .ok()
    .map(|granted| Arc::new(granted.reservation) as rawtonic_onnx::CheckReservation)
}

/// How long an idle check waits for its memory before it goes behind the
/// other queued checks (WINMEM1C review r1: a Full check that does not fit
/// must not hold up the smaller ones).
const IDLE_CHECK_WAIT: Duration = Duration::from_secs(60);

/// `rawtonic_onnx::IdleCheckHold` for the app: an idle GPU check
/// with a measured admission plan waits for its memory, at most
/// `IDLE_CHECK_WAIT` before it is queued again behind the others, and holds
/// it while it runs; the photographer's work stops it meanwhile (`stopped`)
/// and, when it needs the room, while it runs (`stop`: it runs again when
/// the app is idle). The first CUDA check of the Full network grew the app
/// by several GB without a word before (WINMEM1C).
fn hold_idle_check(
    check: &rawtonic_onnx::IdleCheck<'_>,
    stopped: &dyn Fn() -> bool,
    stop: Arc<dyn Fn() + Send + Sync>,
) -> rawtonic_onnx::IdleCheckStart {
    use rawtonic_onnx::IdleCheckStart;
    let request = check_memory(
        check.kind,
        check_file(check),
        Class::Speculative,
        cfg!(target_os = "macos"),
    );
    if !request.fits_only {
        return IdleCheckStart::Now(Some(hold_check_now(request)));
    }
    match reserve_blocking(
        request,
        || stopped().then_some("the photographer's work came first"),
        Some(stop),
        Some(IDLE_CHECK_WAIT),
    ) {
        Ok(granted) => IdleCheckStart::Now(Some(Arc::new(granted.reservation))),
        // Stopped meanwhile (the check sees it), or not free in time.
        Err(_) => IdleCheckStart::Later,
    }
}

/// The estimate of a photo whose pixels its header does not tell: the
/// measured worker bound of `rawtonic_export::workers::EXPORT_WORKER_BYTES`.
const EXPORT_UNKNOWN_BYTES: u64 = rawtonic_export::workers::EXPORT_WORKER_BYTES;
pub(crate) const EXPORT_UNKNOWN_PIXELS: u64 = EXPORT_UNKNOWN_BYTES / EXPORT_BYTES_PER_PIXEL;

/// AI Denoise a photo of an export runs: its quality, and whether its
/// estimate leaves the network's first run out (`ai_denoise_ran`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportDenoise {
    None,
    Full {
        warm: bool,
    },
    Fast {
        warm: bool,
    },
    FullCuda,
    /// The X-Trans network ([`Network::XTrans`]): no first run to leave out.
    XTrans,
}

/// A photo of an export as the budget sees it (G74/MEMNR2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExportPhoto {
    /// Its source's pixels (`photo_pixels`; None: unknown).
    pub(crate) pixels: Option<u64>,
    /// The recipes it is exported with now (at least one).
    pub(crate) recipes: usize,
    /// The AI Denoise its decode runs.
    pub(crate) ai_denoise: ExportDenoise,
    /// A recipe enlarges it with Super Resolution.
    pub(crate) super_resolution: bool,
}

/// The budget's request of an export's photo (`Class::Export`). Its estimate
/// scales with the source's pixels, so the broker corrects it by measured
/// peaks per pixel; an AI Denoise whose first run is still to come is a
/// fixed amount beyond that, so such a request is corrected by its own
/// label's measured peak as it is. Labels of their own per kind: a Super
/// Resolution export's peak must not raise a plain one's estimate.
pub(crate) fn export_request(photo: ExportPhoto) -> Request {
    let (denoise, network, first_denoise) = match photo.ai_denoise {
        ExportDenoise::None => (false, Network::Full, false),
        ExportDenoise::Full { warm } => (true, Network::Full, !warm),
        ExportDenoise::Fast { warm } => (true, Network::Fast, !warm),
        ExportDenoise::FullCuda => (true, Network::FullCuda, false),
        ExportDenoise::XTrans => (true, Network::XTrans, false),
    };
    let label = match (denoise, first_denoise, photo.super_resolution) {
        (false, _, false) => "export of a photo",
        (false, _, true) => "export of a photo with Super Resolution",
        (true, false, false) if network == Network::FullCuda => {
            "export of a photo with AI Denoise Full on CUDA"
        }
        (true, false, true) if network == Network::FullCuda => {
            "export of a photo with AI Denoise Full on CUDA and Super Resolution"
        }
        (true, false, false) => "export of a photo with AI Denoise",
        (true, false, true) => "export of a photo with AI Denoise and Super Resolution",
        (true, true, false) => "export of a photo with AI Denoise's first run",
        (true, true, true) => "export of a photo with AI Denoise's first run and Super Resolution",
    };
    let pixels = photo.pixels;
    let source = pixels.unwrap_or(EXPORT_UNKNOWN_PIXELS);
    let mut need = pixels.map_or(EXPORT_UNKNOWN_BYTES, |pixels| {
        EXPORT_PHOTO_BYTES.saturating_add(pixels.saturating_mul(
            EXPORT_BYTES_PER_PIXEL
                + EXPORT_RECIPE_BYTES_PER_PIXEL * photo.recipes.saturating_sub(1) as u64,
        ))
    });
    if photo.super_resolution {
        need = need.saturating_add(source.saturating_mul(SUPER_RESOLUTION_BYTES_PER_PIXEL));
    }
    if denoise {
        need = need.saturating_add(ai_denoise_bytes(source, network, !first_denoise));
    }
    let request = Request::new(Class::Export, label, need);
    match pixels {
        Some(pixels) if !first_denoise => request.per_pixels_above(pixels, EXPORT_PHOTO_BYTES),
        _ => request,
    }
}

/// The budget's requests of an export's photo: `export_request`, and when
/// it counts AI Denoise's first run, the request without it that the run's
/// only photo in flight takes when the first run is all it misses
/// (G74/MEMNR3). The network may not run at all (a result cached on disk:
/// re-exporting a denoised batch after a restart must not wait 2 s per
/// photo, `EXPORT_ALONE_WAIT`); if it runs, that decode holds its first run
/// then (`counting_ai_denoise`). Further photos keep counting it until the
/// network has run.
pub(crate) fn export_requests(photo: ExportPhoto) -> (Request, Option<Request>) {
    let without_first_run = match photo.ai_denoise {
        ExportDenoise::Full { warm: false } => Some(ExportDenoise::Full { warm: true }),
        ExportDenoise::Fast { warm: false } => Some(ExportDenoise::Fast { warm: true }),
        _ => None,
    };
    (
        export_request(photo),
        without_first_run.map(|ai_denoise| {
            export_request(ExportPhoto {
                ai_denoise,
                ..photo
            })
        }),
    )
}

/// Holds the export processor's memory (`EXPORT_PROCESSOR_BYTES`) while it
/// is made at an export's start, as export work that never waits: the
/// photos admitted meanwhile count it.
///
/// Except beside a model load nobody asked for, which the export passes
/// (`rawtonic_gpu::memory_turns::model_load_in_progress`, G74/AILP1b): then
/// it waits for its grant, as an export photo with nothing in flight does
/// (`admit_export_photo_with_subject`), until the room holds it beside the
/// load or the load ended; it does not wait for the load itself when the
/// room holds both. `None` when `cancelled` while it waits.
pub(crate) fn hold_export_processor(
    cancelled: impl Fn() -> bool,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    let held = hold_export_processor_with(
        &BROKER,
        &crate::memory_pressure::reading,
        POLL,
        &rawtonic_gpu::memory_turns::model_load_in_progress,
        cancelled,
    );
    if held.is_some() {
        ensure_sampler();
    }
    held
}

/// [`hold_export_processor`] on `broker` with the memory `read` gives,
/// asking again every `poll` while `load_beside` says a model load runs.
fn hold_export_processor_with(
    broker: &'static Broker,
    read: &dyn Fn() -> rawtonic_runtime::memory_budget::Reading,
    poll: Duration,
    load_beside: &dyn Fn() -> bool,
    cancelled: impl Fn() -> bool,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    const LABEL: &str = "export processor";
    let start = Instant::now();
    let mut held_for_load = false;
    while load_beside() {
        if cancelled() {
            return None;
        }
        let request = Request::new(Class::Export, LABEL, EXPORT_PROCESSOR_BYTES).passes_answers();
        match broker.try_reserve(request, read, false, start.elapsed(), None) {
            Ok(granted) => {
                if held_for_load {
                    log_grant(&granted, start.elapsed());
                }
                return Some(granted.reservation);
            }
            Err(_) => {
                if !held_for_load {
                    log::info!(
                        "memory broker: {LABEL} ({}) waits for its grant beside a model load; {}",
                        Class::Export.name(),
                        crate::memory_pressure::memory_line()
                    );
                    held_for_load = true;
                }
                std::thread::sleep(poll);
            }
        }
    }
    let hold = broker.hold(Class::Export, LABEL, EXPORT_PROCESSOR_BYTES, read().app);
    log::info!(
        "memory broker: {LABEL} ({}) holds {} MB; {}",
        Class::Export.name(),
        EXPORT_PROCESSOR_BYTES / MB,
        crate::memory_pressure::memory_line()
    );
    Some(hold)
}

/// How long the only photo of an export in flight waits at most for a run
/// the photographer asked for that holds its grant (a Subject run took up
/// to 26 s on a 14 GB laptop's CPU, WMEM18; its answer is held up to
/// [`AFTER_ANSWER_HOLD`] for the frame with the mask). After this it starts
/// beside it: the export was asked for too.
pub(crate) const EXPORT_WAITS_FOR_ASKED: Duration = Duration::from_secs(30);

/// How long the only photo of an export in flight waits at most for room
/// otherwise (a P1 that only waits, short memory): long enough for a
/// waiting click to be granted between two photos, or for work that ends
/// to give its room back; then it starts as exports did before (never
/// refused alone), counted in the budget.
pub(crate) const EXPORT_ALONE_WAIT: Duration = Duration::from_secs(2);

/// How long the export's next photo, with none of its export in flight,
/// waits at most for a run the photographer asked for that waits for room
/// and was seen to fit once the export's photos in flight had ended
/// (`AskedShort::fits_without_exports`): the memory those photos give back
/// may show in the reading a moment after their release (allocator,
/// deferred GPU frees). If the run still does not fit then, it does not fit
/// with no photo of the export running either, and the export goes on as
/// before for the rest of that wait (G74/AISUB3). A bound, not a
/// measurement: it only must not deadlock and cost a batch little.
pub(crate) const EXPORT_WAITS_FOR_ASKED_ROOM: Duration = Duration::from_secs(5);

/// How long the only photo of an export in flight waits
/// ([`alone_starts_within`]).
#[derive(Clone, Copy, Debug)]
struct AloneWaits {
    /// For a run the photographer asked for that holds its grant.
    asked: Duration,
    /// For a run asked for that waits for room it gets once the photos in
    /// flight ended.
    asked_room: Duration,
    /// For anything else.
    other: Duration,
}

impl AloneWaits {
    const APP: Self = Self {
        asked: EXPORT_WAITS_FOR_ASKED,
        asked_room: EXPORT_WAITS_FOR_ASKED_ROOM,
        other: EXPORT_ALONE_WAIT,
    };
}

/// How long the only photo of an export in flight has waited, by what for.
#[derive(Clone, Copy, Debug)]
struct Waited {
    /// Since it began to wait.
    photo: Duration,
    /// Since it saw an asked run hold its grant or answer under that grant.
    asked_held: Duration,
    /// Since nothing of its export is in flight.
    alone: Duration,
}

/// Whether the only photo of an export in flight, waiting for `wait`,
/// starts without its grant: a photo alone is never refused (the
/// photographer asked for the export, and waiting longer frees nothing of
/// its own), but gives a run the photographer asked for that holds its grant
/// (`asked_runs`) up to `waits.asked` ([`EXPORT_WAITS_FOR_ASKED`]) from the
/// grant, anything else `waits.other` ([`EXPORT_ALONE_WAIT`]). For a run
/// asked for that still waits for its grant, `waits.other` counts from when
/// the export's last photo in flight ended, not from when this photo began
/// to wait: the run waited for that photo's memory, and the next photo must
/// not take it first (G74/AISUB1); `waits.asked_room` instead when the run
/// fits once that memory is back (`fits_after_photos`, G74/AISUB3).
/// `asked_runs` counts a run held after its answer too: a photo that
/// passes that hold (`Request::passes_answers`) and is short of room
/// beside it waits `waits.asked` from the answer before it starts without its
/// grant, as the hold still counts the frame with the mask (G74/OBJW4
/// review r1: the photo had waited past `waits.other` for the run and
/// would have started ungranted beside that frame at once).
fn alone_starts_within(
    wait: Wait,
    waited: Waited,
    asked_runs: bool,
    fits_after_photos: bool,
    waits: AloneWaits,
) -> bool {
    match wait {
        Wait::Asked | Wait::Memory { .. } if asked_runs => waited.asked_held >= waits.asked,
        Wait::Asked if fits_after_photos => waited.alone >= waits.asked_room,
        Wait::Asked => waited.alone >= waits.other,
        _ => waited.photo >= waits.other,
    }
}

/// The photos of one export run admitted and not finished yet
/// ([`admit_export_photo`]).
#[derive(Default)]
pub(crate) struct ExportRun {
    state: std::sync::Mutex<RunState>,
}

#[derive(Default)]
struct RunState {
    /// Photos in flight.
    running: usize,
    /// A photo has the shared Subject model's export phase, through detection.
    subject_running: bool,
    /// Changes when a new Subject phase starts, so a model quote made
    /// outside this lock cannot outlive another photo's phase.
    subject_generation: u64,
    /// A photo started alone without a full grant. Nothing starts beside it.
    runs_alone: bool,
    /// The reservations of AI Denoise's first run, one per network, for the
    /// run's photos in flight whose network has not run yet (G74/MEMNR3):
    /// the first such photo admitted reserves it beside its own estimate,
    /// later ones share it; it is released when the last of them ends.
    first_runs: Vec<FirstRunShare>,
    /// The waits of runs the photographer asked for (`AskedShort::waiter`)
    /// seen to fit without the export's work (`fitted`) that still did not
    /// fit `EXPORT_WAITS_FOR_ASKED_ROOM` after the last photo in flight
    /// ended: the export goes on beside them as before (G74/AISUB3). Per
    /// wait: another request asked meanwhile gets its own (review r1, r2);
    /// each is forgotten when its wait ends.
    asked_never_fits: Vec<u64>,
}

/// A first run's reservation shared by an export run's photos: the network
/// it counts (`WithoutFirstRun::network`) and its first run's bytes.
struct FirstRunShare {
    reservation: std::sync::Weak<rawtonic_runtime::memory_budget::Reservation>,
    network: String,
    bytes: u64,
}

/// An admitted photo of an export: its memory counts in the budget until it
/// is dropped (when the photo's files are written or it failed).
#[must_use = "the photo's memory is counted until it is dropped"]
pub(crate) struct ExportAdmission {
    reservation: Option<rawtonic_runtime::memory_budget::Reservation>,
    /// The run's reservation of AI Denoise's first run this photo shares
    /// (`RunState::first_runs`).
    first_run: Option<Arc<rawtonic_runtime::memory_budget::Reservation>>,
    run: Arc<ExportRun>,
    first_run_counted: bool,
    runs_alone: bool,
    subject: Option<ExportSubject>,
    /// Counts the photo in flight where masking computations and exports
    /// take turns (`rawtonic_gpu::memory_turns::try_export_photo`): a run asked
    /// for waits for it. Dropped after the reservations.
    photo_turn: Option<rawtonic_gpu::memory_turns::ExportPhotoTurn>,
}

/// The Subject part of a photo's admission ends at detection, before render.
pub(crate) struct ExportSubject {
    reservation: Option<rawtonic_runtime::memory_budget::Reservation>,
    model: std::sync::Mutex<Option<Arc<crate::ai_processing::SubjectModel>>>,
    run: Arc<ExportRun>,
}

impl ExportSubject {
    pub(crate) fn kept_model(&self) -> Option<Arc<crate::ai_processing::SubjectModel>> {
        crate::state::lock::lock_recover(&self.model).clone()
    }

    pub(crate) fn keep_model(&self, model: &Arc<crate::ai_processing::SubjectModel>) {
        *crate::state::lock::lock_recover(&self.model) = Some(Arc::clone(model));
    }
}

impl Drop for ExportSubject {
    fn drop(&mut self) {
        drop(crate::state::lock::lock_recover(&self.model).take());
        drop(self.reservation.take());
        crate::state::lock::lock_recover(&self.run.state).subject_running = false;
    }
}

pub(crate) struct ExportSubjectRequest {
    pub(crate) bytes: u64,
    pub(crate) model: Option<Arc<crate::ai_processing::SubjectModel>>,
}

impl ExportAdmission {
    pub(crate) fn take_subject(&mut self) -> Option<ExportSubject> {
        self.subject.take()
    }

    /// Whether the budget counts AI Denoise's first run for the photo (its
    /// decode holds it when the network runs otherwise,
    /// `counting_ai_denoise`).
    pub(crate) fn first_run_counted(&self) -> bool {
        self.first_run_counted
    }
}

impl Drop for ExportAdmission {
    fn drop(&mut self) {
        // Released before it stops counting as running: a photo that finds
        // itself alone then finds the room too.
        drop((
            self.subject.take(),
            self.reservation.take(),
            self.first_run.take(),
        ));
        let mut state = crate::state::lock::lock_recover(&self.run.state);
        state.running = state.running.saturating_sub(1);
        if self.runs_alone {
            state.runs_alone = false;
        }
    }
}

/// Admits a photo of the export `run` to start (G74/MEMNR2), as export-class
/// work (`Class::Export`, `export_request`): it waits while a request of
/// the photographer runs or waits, and while the room misses its estimate —
/// unless it is the run's only photo in flight, which starts after
/// `alone_starts_within`'s bounded wait, held in the budget without a grant
/// (`Broker::hold`). So a second, third and fourth photo start only with
/// room for them, where they started before above 2 GiB available
/// (`EXPORT_MEMORY_RESERVE`), and the work decided beside a photo counts
/// what it will allocate. A photo that needs Subject asks for both costs
/// together, including when it starts alone after a bounded wait.
///
/// Where masking computations and exports take turns
/// (`rawtonic_gpu::memory_turns`) a run the photographer asked for comes
/// before the export's next photo too: the photo waits while such a run
/// waits for its turn or runs, and counts as in flight once admitted, so
/// the run waits only for the photos already running (G74/AISUB1).
///
/// A run asked for that waits for room and fits once the photos in flight
/// ended (`AskedShort::fits_without_exports`) gets that room: the next
/// photo does not start alone after `EXPORT_ALONE_WAIT` but waits up to
/// `EXPORT_WAITS_FOR_ASKED_ROOM` after the last photo in flight ended; one
/// that does not fit even then lets the export go on as before (G74/AISUB3:
/// a Subject click of 4.7 GB waited for a whole eight-photo export on a
/// 14 GB laptop, as each next photo took the memory the last one gave back,
/// AICPU3). Photos in flight are never stopped.
pub(crate) fn admit_export_photo(
    run: &Arc<ExportRun>,
    photo: ExportPhoto,
    denoise: Option<&rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    subject: Option<&dyn Fn() -> ExportSubjectRequest>,
    cancelled: impl Fn() -> bool,
) -> Option<ExportAdmission> {
    let (request, alone) = export_requests(photo);
    let ran = || denoise.is_some_and(ai_denoise_ran);
    let network = network_identity(denoise);
    admit_export_photo_in_its_turn(
        request.label,
        &rawtonic_gpu::memory_turns::try_export_photo,
        || {
            let admitted = admit_export_photo_with_subject(
                &BROKER,
                &crate::memory_pressure::reading,
                POLL,
                AloneWaits::APP,
                &rawtonic_gpu::memory_turns::asked_run_comes_first,
                &rawtonic_gpu::memory_turns::model_load_in_progress,
                run,
                request,
                alone.map(|request| WithoutFirstRun {
                    request,
                    network: network.clone(),
                    ran: &ran,
                }),
                subject,
                &cancelled,
            );
            if admitted.is_some() {
                ensure_sampler();
            }
            admitted
        },
    )
}

/// Admits a photo of an export (`admit`) and counts it as in flight in the
/// same step where masking computations and exports take turns
/// (`photo_turn`): the check and the counting are one step, so a run the
/// photographer asked for that took its turn since the admission's check
/// comes first and the photo it refuses releases what it was granted at
/// once and asks again (G74/AISUB1 review r1; `photo_turn` is injected for
/// the test that drives a refusal).
fn admit_export_photo_in_its_turn(
    label: &str,
    photo_turn: &dyn Fn() -> Option<rawtonic_gpu::memory_turns::ExportPhotoTurn>,
    admit: impl Fn() -> Option<ExportAdmission>,
) -> Option<ExportAdmission> {
    loop {
        let mut admitted = admit()?;
        match photo_turn() {
            Some(turn) => {
                admitted.photo_turn = Some(turn);
                return Some(admitted);
            }
            None => {
                log::info!(
                    "memory broker: {label} ({}) admitted, but a run the photographer asked for took its turn first; waits again",
                    Class::Export.name(),
                );
                drop(admitted);
            }
        }
    }
}

/// The identity of the network `denoise` runs, which photos of one export
/// run share a first run's reservation by.
fn network_identity(denoise: Option<&rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>) -> String {
    denoise.map_or_else(String::new, |denoise| denoise.denoiser.result_identity())
}

/// An export photo's request without AI Denoise's first run
/// (`export_requests`), the network it waits for (an identity:
/// `network_identity`) and whether it has run since the photo's estimate was
/// made (then this is the photo's request: the first run is taken).
struct WithoutFirstRun<'a> {
    request: Request,
    network: String,
    ran: &'a dyn Fn() -> bool,
}

#[cfg(test)]
pub(crate) fn test_broker() -> &'static Broker {
    Box::leak(Box::new(Broker::new()))
}

#[cfg(test)]
pub(crate) fn test_export_admission_on(
    broker: &'static Broker,
    run: &Arc<ExportRun>,
) -> ExportAdmission {
    test_admission(broker, run, None)
}

#[cfg(test)]
pub(crate) fn test_export_admission(run: &Arc<ExportRun>) -> ExportAdmission {
    test_export_admission_on(test_broker(), run)
}

/// A photo admission that also carries the Subject part, so the export tests
/// can exercise `take_subject` on a two-part grant (photo part + Subject
/// part) instead of the photo-only one `test_export_admission_on` builds.
#[cfg(test)]
pub(crate) fn test_export_admission_on_with_subject(
    broker: &'static Broker,
    run: &Arc<ExportRun>,
) -> ExportAdmission {
    test_admission(broker, run, Some(32 * MB))
}

#[cfg(test)]
fn test_admission(
    broker: &'static Broker,
    run: &Arc<ExportRun>,
    subject_bytes: Option<u64>,
) -> ExportAdmission {
    let read = || rawtonic_runtime::memory_budget::Reading {
        total: 16 * 1024 * MB,
        available: 8 * 1024 * MB,
        app: Some(512 * MB),
    };
    admit_export_photo_with_subject(
        broker,
        &read,
        Duration::ZERO,
        AloneWaits {
            asked: Duration::ZERO,
            asked_room: Duration::ZERO,
            other: Duration::ZERO,
        },
        &|| false,
        &|| false,
        run,
        Request::new(Class::Export, "test photo", 64 * MB),
        None,
        subject_bytes
            .map(|bytes| move || ExportSubjectRequest { bytes, model: None })
            .as_ref()
            .map(|f| f as &dyn Fn() -> ExportSubjectRequest),
        || false,
    )
    .expect("test admission granted")
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn admit_export_photo_with(
    broker: &'static Broker,
    read: &dyn Fn() -> rawtonic_runtime::memory_budget::Reading,
    poll: Duration,
    waits: AloneWaits,
    run: &Arc<ExportRun>,
    request: Request,
    alone: Option<WithoutFirstRun>,
    cancelled: impl Fn() -> bool,
) -> Option<ExportAdmission> {
    admit_export_photo_with_subject(
        broker,
        read,
        poll,
        waits,
        &|| false,
        &|| false,
        run,
        request,
        alone,
        None,
        cancelled,
    )
}

#[allow(clippy::too_many_arguments)]
fn admit_export_photo_with_subject(
    broker: &'static Broker,
    read: &dyn Fn() -> rawtonic_runtime::memory_budget::Reading,
    poll: Duration,
    waits: AloneWaits,
    asked_turn: &dyn Fn() -> bool,
    load_beside: &dyn Fn() -> bool,
    run: &Arc<ExportRun>,
    request: Request,
    alone: Option<WithoutFirstRun>,
    subject: Option<&dyn Fn() -> ExportSubjectRequest>,
    cancelled: impl Fn() -> bool,
) -> Option<ExportAdmission> {
    use rawtonic_runtime::memory_budget::{Held, Reservation};
    // The photographer started the export: a click only held after its
    // answer does not hold its photos back (G74/OBJW4).
    let request = request.passes_answers();
    let alone = alone.map(|without| WithoutFirstRun {
        request: without.request.passes_answers(),
        ..without
    });
    let start = Instant::now();
    let mut held: Option<Wait> = None;
    let mut held_for_load = false;
    let mut held_for_solo = false;
    let mut held_for_subject = false;
    let mut held_for_turn = false;
    let mut held_for_asked_room = false;
    // Since when the photo waits with nothing of its export in flight.
    let mut alone_since: Option<Instant> = None;
    // Since it saw an asked run hold its grant or answer under that grant.
    let mut asked_held_since: Option<Instant> = None;
    let mut answered_holds: Vec<Held> = Vec::new();
    loop {
        if cancelled() {
            return None;
        }
        // A run the photographer asked for waits for its turn or runs: it
        // comes before this photo (it waits only for the photos in flight).
        if asked_turn() {
            if !held_for_turn {
                log::info!(
                    "memory broker: {} ({}) waits for a run the photographer asked for; {}",
                    request.label,
                    Class::Export.name(),
                    crate::memory_pressure::memory_line()
                );
                held_for_turn = true;
            }
            std::thread::sleep(poll);
            continue;
        }
        let mut state = crate::state::lock::lock_recover(&run.state);
        let waited = start.elapsed();
        if state.running > 0 {
            alone_since = None;
        } else if alone_since.is_none() {
            alone_since = Some(Instant::now());
        }
        let admitted =
            |state: &mut RunState,
             reservation: Reservation,
             first_run: Option<Arc<Reservation>>,
             first_run_counted: bool,
             runs_alone: bool,
             subject: Option<(Reservation, ExportSubjectRequest)>| {
                state.running += 1;
                state.runs_alone = runs_alone;
                Some(ExportAdmission {
                    reservation: Some(reservation),
                    first_run,
                    run: Arc::clone(run),
                    first_run_counted,
                    runs_alone,
                    photo_turn: None,
                    subject: subject.map(|(reservation, plan)| {
                        state.subject_running = true;
                        state.subject_generation = state.subject_generation.wrapping_add(1);
                        ExportSubject {
                            reservation: Some(reservation),
                            model: std::sync::Mutex::new(plan.model),
                            run: Arc::clone(run),
                        }
                    }),
                })
            };
        // A photo that started without a full grant runs alone.
        if state.runs_alone {
            if !held_for_solo {
                log::info!(
                    "memory broker: {} ({}) waits, a photo of its export started alone without its full grant; {}",
                    request.label,
                    Class::Export.name(),
                    crate::memory_pressure::memory_line()
                );
                held_for_solo = true;
            }
            drop(state);
            std::thread::sleep(poll);
            continue;
        }
        // One Subject phase at a time. A later photo polls again without
        // reserving any of its decode and sees the model loaded by its predecessor.
        if subject.is_some() && state.subject_running {
            if !held_for_subject {
                log::info!(
                    "memory broker: {} ({}) waits for another photo's AI Subject selection; {}",
                    request.label,
                    Class::Export.name(),
                    crate::memory_pressure::memory_line()
                );
                held_for_subject = true;
            }
            drop(state);
            std::thread::sleep(poll);
            continue;
        }
        let subject_plan = if let Some(plan) = subject {
            let generation = state.subject_generation;
            drop(state);
            let plan = plan();
            state = crate::state::lock::lock_recover(&run.state);
            if state.subject_generation != generation || state.runs_alone || cancelled() {
                continue;
            }
            Some(plan)
        } else {
            None
        };
        state
            .first_runs
            .retain(|share| share.reservation.strong_count() > 0);
        // The photo's network has not run: its first run counts once for
        // the run's photos in flight, beside their own estimates. A
        // reservation of it for the same network is shared; else the photo
        // reserves it.
        let pending = alone.as_ref().filter(|without| !(without.ran)());
        let first_run_bytes = pending.map_or(0, |without| {
            request.need.saturating_sub(without.request.need)
        });
        let shared = pending.and_then(|without| {
            state
                .first_runs
                .iter()
                .filter(|share| share.network == without.network && share.bytes >= first_run_bytes)
                .find_map(|share| share.reservation.upgrade())
        });
        // Its own estimate: without the first run when that counts elsewhere
        // (run, shared or reserved apart).
        let own = match &alone {
            Some(without) => without.request,
            None => request,
        };
        let first_run_request = pending.filter(|_| shared.is_none()).map(|_| {
            Request::new(
                Class::Export,
                "AI Denoise's first run in an export",
                first_run_bytes,
            )
            .passes_answers()
        });
        let carry = |state: &mut RunState, reservation: Reservation| {
            let reservation = Arc::new(reservation);
            if let Some(without) = pending {
                state.first_runs.push(FirstRunShare {
                    reservation: Arc::downgrade(&reservation),
                    network: without.network.clone(),
                    bytes: first_run_bytes,
                });
            }
            reservation
        };
        let subject_request = subject_plan.as_ref().map(|plan| {
            Request::new(
                Class::Export,
                "AI Subject selection in an export",
                plan.bytes,
            )
            .passes_answers()
        });
        let try_grant = |first_run: Option<Request>| {
            if let Some(subject) = subject_request {
                let [photo, first, subject] =
                    broker.try_reserve_exports([Some(own), first_run, Some(subject)], read)?;
                Ok((
                    photo.expect("photo requested"),
                    first.map(|g| g.reservation),
                    subject,
                ))
            } else {
                // Keep the ordinary photo and Denoise path's admission policy.
                let first_run = first_run
                    .map(|first| {
                        broker
                            .try_reserve(first, read, false, waited, None)
                            .map(|g| g.reservation)
                    })
                    .transpose()?;
                broker
                    .try_reserve(own, read, false, waited, None)
                    .map(|grant| (grant, first_run, None))
            }
        };
        let decided = try_grant(first_run_request);
        match decided {
            Ok((granted, first_run, subject_grant)) => {
                if held.is_some() || held_for_solo || held_for_subject || held_for_turn {
                    log_grant(&granted, waited);
                }
                let first_run = match first_run {
                    Some(first_run) => Some(carry(&mut state, first_run)),
                    None => shared,
                };
                let subject = subject_grant.zip(subject_plan).map(|(grant, plan)| {
                    log_grant(&grant, waited);
                    (grant.reservation, plan)
                });
                return admitted(
                    &mut state,
                    granted.reservation,
                    first_run,
                    true,
                    false,
                    subject,
                );
            }
            Err(wait) => {
                // Alone and short of AI Denoise's first run only: starts at
                // once without it (`export_requests`); its decode holds the
                // first run if the network runs, and nothing starts beside
                // it meanwhile. Not beside a model load nobody asked for
                // that the export passed: the photo waits for its full grant
                // then (AILP1b review r2).
                if state.running == 0
                    && !load_beside()
                    && first_run_request.is_some()
                    && matches!(wait, Wait::Memory { .. })
                    && let Ok((granted, _, subject_grant)) = try_grant(None)
                {
                    log::info!(
                        "memory broker: {} ({}) starts alone at once without AI Denoise's first run ({} MB short of its estimate), held if its network runs; {}",
                        request.label,
                        Class::Export.name(),
                        match wait {
                            Wait::Memory { room, need } => need.saturating_sub(room) / MB,
                            _ => 0,
                        },
                        crate::memory_pressure::memory_line()
                    );
                    let subject = subject_grant.zip(subject_plan).map(|(grant, plan)| {
                        log_grant(&grant, waited);
                        (grant.reservation, plan)
                    });
                    return admitted(&mut state, granted.reservation, None, false, true, subject);
                }
                // Also one held after its answer: a photo short of room
                // beside it does not start without its grant before
                // `waits.asked` (`alone_starts_within`, OBJW4 review r1).
                let mut held_now = broker.held();
                let asked_runs = held_now.iter().any(|h| h.class == Class::Asked);
                held_now.retain(|h| h.class == Class::Asked && h.answered);
                if !asked_runs {
                    asked_held_since = None;
                } else if asked_held_since.is_none()
                    || held_now
                        .iter()
                        .any(|h| !answered_holds.iter().any(|previous| previous.id == h.id))
                {
                    asked_held_since = Some(Instant::now());
                }
                answered_holds = held_now;
                let need = broker
                    .corrected_need(&own)
                    .saturating_add(first_run_request.map_or(0, |first| first.need))
                    .saturating_add(subject_plan.as_ref().map_or(0, |plan| plan.bytes));
                let alone_for = alone_since.map_or(Duration::ZERO, |since| since.elapsed());
                // A run asked for that waits for room and fits once the
                // export's work held ended: the next photo does not take
                // that memory (G74/AISUB3). Remembered for the run's wait:
                // once the photos ended, the reading may not show their
                // memory yet.
                let waits_now = broker.asked_short();
                state
                    .asked_never_fits
                    .retain(|never| waits_now.iter().any(|short| short.waiter == *never));
                let mut fitting: Vec<_> = waits_now
                    .iter()
                    .filter(|short| {
                        wait == Wait::Asked
                            && !asked_runs
                            && short.waits_for_room()
                            && short.fitted
                            && !state.asked_never_fits.contains(&short.waiter)
                    })
                    .copied()
                    .collect();
                if state.running == 0 && !fitting.is_empty() {
                    let need = fitting.iter().map(|short| short.need).max().unwrap_or(0);
                    if alone_for >= waits.asked_room {
                        // They do not fit with no photo of the export
                        // running either: the export goes on as before for
                        // the rest of their waits.
                        state
                            .asked_never_fits
                            .extend(fitting.drain(..).map(|short| short.waiter));
                        log::info!(
                            "memory broker: {} ({}): a run the photographer asked for still does not fit {} ms after the last photo of its export ended (needs {} MB); the export goes on beside it; {}",
                            request.label,
                            Class::Export.name(),
                            alone_for.as_millis(),
                            need / MB,
                            crate::memory_pressure::memory_line()
                        );
                    } else if !held_for_asked_room {
                        log::info!(
                            "memory broker: {} ({}) waits, a run the photographer asked for fits once the photos of its export in flight ended (needs {} MB); {}",
                            request.label,
                            Class::Export.name(),
                            need / MB,
                            crate::memory_pressure::memory_line()
                        );
                        held_for_asked_room = true;
                    }
                }
                let waited_now = Waited {
                    photo: waited,
                    asked_held: asked_held_since.map_or(Duration::ZERO, |since| since.elapsed()),
                    alone: alone_for,
                };
                // A model load nobody asked for that the export passed
                // (`memory_turns::AiRun::Load`, G74/AILP1 (b)) cannot be
                // stopped and holds its memory until it ends (a few to
                // 15 s): no photo starts beside it without its grant; once
                // the load ended, the alone rule applies as before (AILP1b
                // review r1).
                let load_holds = state.running == 0 && load_beside();
                if load_holds && !held_for_load {
                    log::info!(
                        "memory broker: {} ({}) waits for its grant, a model load nobody asked for runs beside the export; {}",
                        request.label,
                        Class::Export.name(),
                        crate::memory_pressure::memory_line()
                    );
                    held_for_load = true;
                }
                if state.running == 0
                    && !load_holds
                    && alone_starts_within(wait, waited_now, asked_runs, !fitting.is_empty(), waits)
                {
                    log::info!(
                        "memory broker: {} ({}) starts alone after {} ms without its grant ({}; estimate {} MB held); {}",
                        request.label,
                        Class::Export.name(),
                        waited.as_millis(),
                        describe(wait),
                        need / MB,
                        crate::memory_pressure::memory_line()
                    );
                    if let Some(subject_request) = subject_request {
                        let [photo, first, subject] = broker.hold_exports(
                            [Some(own), first_run_request, Some(subject_request)],
                            read,
                        );
                        let subject = subject.zip(subject_plan).map(|(hold, plan)| {
                            log::info!(
                                "memory broker: AI Subject selection in an export held for alone photo (estimate {} MB)",
                                hold.need / MB
                            );
                            (hold.reservation, plan)
                        });
                        let first_run = first.map(|g| carry(&mut state, g.reservation)).or(shared);
                        return admitted(
                            &mut state,
                            photo.expect("photo requested").reservation,
                            first_run,
                            true,
                            true,
                            subject,
                        );
                    }
                    let app = read().app;
                    let first_run = match first_run_request {
                        Some(first) => {
                            let hold = broker.hold(Class::Export, first.label, first.need, app);
                            Some(carry(&mut state, hold))
                        }
                        None => shared,
                    };
                    let reservation = broker.hold_request(own, app);
                    return admitted(&mut state, reservation, first_run, true, false, None);
                }
                if held.as_ref().map(std::mem::discriminant) != Some(std::mem::discriminant(&wait))
                {
                    log::info!(
                        "memory broker: {} ({}) waits, {} (estimate {} MB, {} of its export running); {}",
                        request.label,
                        Class::Export.name(),
                        describe(wait),
                        need / MB,
                        state.running,
                        crate::memory_pressure::memory_line()
                    );
                }
                held = Some(wait);
            }
        }
        drop(state);
        std::thread::sleep(poll);
    }
}

/// Holds a decode of the open photo's `pixels` that runs AI Denoise's
/// `network` (`ai_denoise_bytes`, with its first run's working memory
/// unless it is left out, `warm`,
/// and the decode's own `AI_DENOISE_DECODE_BYTES_PER_PIXEL`) while it runs,
/// as visible work: it never waits, and the requests decided meanwhile count it
/// (G74/MEMNR2: a Subject click waits for the photo's decode at most
/// `ASKED_WAITS_FOR_VISIBLE`, and a first AI Denoise takes far longer). A
/// decode whose denoised mosaic is cached on disk adds little and ends
/// soon, and so does its hold.
pub(crate) fn hold_ai_denoise_decode(
    pixels: u64,
    network: Network,
    warm: bool,
) -> rawtonic_runtime::memory_budget::Reservation {
    held_for(
        Class::Visible,
        "AI Denoise decode of the open photo",
        ai_denoise_decode_bytes(pixels, network, warm),
    )
}

/// What `hold_ai_denoise_decode` holds for a decode of `pixels`: also what
/// Develop tells the photographer a Full run needs (WINMEM1).
pub(crate) fn ai_denoise_decode_bytes(pixels: u64, network: Network, warm: bool) -> u64 {
    ai_denoise_bytes(pixels, network, warm)
        .saturating_add(pixels.saturating_mul(AI_DENOISE_DECODE_BYTES_PER_PIXEL))
}

/// A hold (`Broker::hold`) of `estimate` for work that never waits, logged
/// with the memory now, its peak sampled while it is held.
fn held_for(
    class: Class,
    label: &'static str,
    estimate: u64,
) -> rawtonic_runtime::memory_budget::Reservation {
    let reading = crate::memory_pressure::reading();
    let hold = BROKER.hold(class, label, estimate, reading.app);
    log::info!(
        "memory broker: {label} ({}) holds {} MB; {}",
        class.name(),
        estimate / MB,
        crate::memory_pressure::memory_line()
    );
    ensure_sampler();
    hold
}

/// What the split view's before may add per pixel of the decode it is
/// built from when it builds a preview base of its own (its retouch differs
/// from the edit's, as after a Remove spot): the base's copies from the
/// decode. After a spot it grew the app by 188 MB in its 308 ms at 61.2 MP
/// (3.1 bytes per pixel) and by nothing measurable at 24 MP on the Mac mini
/// → 5.
pub(crate) const SPLIT_BEFORE_BYTES_PER_PIXEL: u64 = 5;

/// Holds the split view's before's own preview base of a decode of
/// `pixels` (`SPLIT_BEFORE_BYTES_PER_PIXEL`) while it is built: visible
/// work, it never waits, and the requests decided meanwhile count it.
pub(crate) fn hold_split_before(pixels: u64) -> rawtonic_runtime::memory_budget::Reservation {
    // Not logged at its start: a before is built at each change while the
    // split is shown (its release is, when it grew the app by 100 MB).
    let hold = BROKER.hold(
        Class::Visible,
        "split view's before",
        pixels.saturating_mul(SPLIT_BEFORE_BYTES_PER_PIXEL),
        crate::memory_pressure::reading().app,
    );
    ensure_sampler();
    hold
}

/// What a fill of the Remove tool (`inpainting`) may add, `FILL_BYTES` and
/// `FILL_BYTES_PER_PIXEL` per pixel of the open photo's full decode: the
/// source copy with the other fills, its display-referred copy, the warped
/// image of the area's mask, the mask and the patch at full resolution, and
/// MI-GAN. Spots of the Remove tool on the Mac mini grew the app by 1407 MB
/// at 24 MP and 2704 MB at 61.2 MP inside the fill's reservation (20 ms
/// samples; notes: benchmark-results/memnr2-2026-11-30), ≈ 570 MB + 35
/// bytes per pixel: 600 MB + 45 bytes per pixel is a fifth above both.
pub(crate) const FILL_BYTES: u64 = 600 * MB;
pub(crate) const FILL_BYTES_PER_PIXEL: u64 = 45;

/// What Moebius adds to a fill of a large hole (`inpainting::fill_large_hole`):
/// its model, its run and its full-resolution completion beside the fill's
/// own copies, `MOEBIUS_FILL_BYTES` and `MOEBIUS_FILL_BYTES_PER_PIXEL` per
/// pixel of the photo. A 1791–1833 px hole grew the app by 5169 MB in a
/// 24 MP photo and 8878 MB in a 61.2 MP one inside the fill (the model's
/// first use: downloaded and loaded), 3762 / 6174 MB beyond a fill without
/// Moebius (≈ 2.2 GB + 65 bytes per pixel): with the fill's own estimate,
/// 2.5 GB + 80 bytes per pixel is 18–21 % above both totals.
pub(crate) const MOEBIUS_FILL_BYTES: u64 = 2_500 * MB;
pub(crate) const MOEBIUS_FILL_BYTES_PER_PIXEL: u64 = 80;

/// Reserves a fill's memory (`FILL_BYTES` + `FILL_BYTES_PER_PIXEL` ×
/// `pixels`) as a request of the photographer (P1): never refused, it waits
/// at most briefly for the open photo's decode and frames, stops
/// speculative work that holds its room and lets the reclaim ledger go,
/// then runs, counted in the budget, until the returned reservation is
/// dropped. None when `give_up` says so first (the fill was cancelled) or
/// no photo is open (`pixels` 0).
pub(crate) async fn reserve_ai_fill(
    pixels: u64,
    give_up: impl FnMut() -> Option<&'static str>,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    if pixels == 0 {
        return None;
    }
    let request = Request::new(
        Class::Asked,
        "AI fill",
        FILL_BYTES.saturating_add(pixels.saturating_mul(FILL_BYTES_PER_PIXEL)),
    )
    .per_pixels_above(pixels, FILL_BYTES);
    reserve(request, || Class::Asked, give_up, None, None)
        .await
        .ok()
        .map(|granted| granted.reservation)
}

/// Reserves what Moebius adds to a fill of a large hole in a photo of
/// `pixels` (`MOEBIUS_FILL_BYTES` + `MOEBIUS_FILL_BYTES_PER_PIXEL` ×
/// `pixels`), as [`reserve_ai_fill`] does: never refused.
pub(crate) async fn reserve_moebius_fill(
    pixels: u64,
    give_up: impl FnMut() -> Option<&'static str>,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    let request = Request::new(
        Class::Asked,
        "AI fill with Moebius",
        MOEBIUS_FILL_BYTES.saturating_add(pixels.saturating_mul(MOEBIUS_FILL_BYTES_PER_PIXEL)),
    )
    .per_pixels_above(pixels, MOEBIUS_FILL_BYTES);
    reserve(request, || Class::Asked, give_up, None, None)
        .await
        .ok()
        .map(|granted| granted.reservation)
}

/// The memory work made ahead (P3) has taken now and gives back when it
/// ends or stops (`memory_budget::spent_by_speculative`): a batch export
/// counts it as free when it picks its workers (G74/AILPB5). Each photo
/// still starts only with its grant.
pub(crate) fn coming_back_from_speculative_work() -> u64 {
    rawtonic_runtime::memory_budget::spent_by_speculative(
        &BROKER.held(),
        crate::memory_pressure::reading().app,
    )
}

/// Whether the open photo's full-resolution decode or a frame of it is under
/// way (or ended less than `ai_ahead::QUIET` ago).
pub(crate) fn visible_busy() -> bool {
    !crate::multi_view_prefetch::primary_settled(crate::ai_ahead::QUIET)
}

/// Why a request did not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotStarted {
    /// `give_up` said so (the photo changed, the task was cancelled).
    GaveUp(&'static str),
    /// Still waiting after the request's timeout, for this.
    TimedOut(Wait),
}

pub(crate) fn describe(wait: Wait) -> String {
    match wait {
        Wait::Exclusive => "another run of its kind holds its turn".into(),
        Wait::Visible => "the photo's decode or a frame of it is under way".into(),
        Wait::Asked => "a request of the photographer waits or runs".into(),
        Wait::Stopping => "speculative work cancelled for it is stopping".into(),
        Wait::LoadAhead => {
            "its model's load made ahead is under way; it takes the loaded model when that ends"
                .into()
        }
        Wait::Memory { room, need } => {
            format!("{} MB free for it of {} MB needed", room / MB, need / MB)
        }
    }
}

fn plan_name(plan: Plan) -> &'static str {
    match plan {
        Plan::Full => "full",
        Plan::Reduced => "reduced",
    }
}

/// Logs a grant with what was done for it.
fn log_grant(granted: &Granted, waited: Duration) {
    let r = &granted.reservation;
    let mut done = String::new();
    for (name, bytes) in &granted.reclaimed {
        done.push_str(&format!(", released {name} ({} MB)", bytes / MB));
    }
    log::info!(
        "memory broker: {} ({}) granted after {} ms, {} plan (estimate {} MB, room {} MB){done}; {}",
        r.label(),
        r.class().name(),
        waited.as_millis(),
        plan_name(r.plan()),
        r.estimate() / MB,
        granted.room / MB,
        crate::memory_pressure::memory_line()
    );
}

fn log_release(released: &rawtonic_runtime::memory_budget::Released) {
    // A frame of the open photo is held for every settled render: only those
    // that grew the app are worth a line (WBRK1 rechecks read them).
    if released.class == Class::Visible && released.peak_growth < 100 * MB {
        return;
    }
    if released.alone {
        log::info!(
            "memory broker: {} ({}) released after {} ms, {} plan, peak +{} MB of {} MB estimated",
            released.label,
            released.class.name(),
            released.held_for.as_millis(),
            plan_name(released.plan),
            released.peak_growth / MB,
            released.estimate / MB,
        );
    } else {
        log::info!(
            "memory broker: {} ({}) released after {} ms, {} plan, peak +{} MB of {} MB estimated (beside other work, {} MB reserved at peak)",
            released.label,
            released.class.name(),
            released.held_for.as_millis(),
            plan_name(released.plan),
            released.peak_growth / MB,
            released.estimate / MB,
            released.held_estimate_at_peak / MB,
        );
    }
}

static SAMPLING: AtomicBool = AtomicBool::new(false);

/// Reads the app's memory every `SAMPLE` while reservations are held, for
/// their measured peaks (`Broker::observe_epoch`).
fn ensure_sampler() {
    ensure_sampler_with(&BROKER, &SAMPLING, crate::memory_pressure::reading, SAMPLE);
}

fn ensure_sampler_with(
    broker: &'static Broker,
    sampling: &'static AtomicBool,
    read: impl Fn() -> rawtonic_runtime::memory_budget::Reading + Send + 'static,
    sample_every: Duration,
) {
    if sampling.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("memory-broker-sampler".into())
        .spawn(move || {
            loop {
                if let Some(epoch) = broker.sample_epoch()
                    && let Some(app) = read().app
                    && !broker.observe_epoch(app, epoch)
                    && let Some(epoch) = broker.sample_epoch()
                    && let Some(app) = read().app
                {
                    let _ = broker.observe_epoch(app, epoch);
                }
                std::thread::sleep(sample_every);
                if !broker.holding() {
                    sampling.store(false, Ordering::SeqCst);
                    // A grant between the check and the store starts no
                    // sampler of its own: go on for it.
                    if broker.holding() && !sampling.swap(true, Ordering::SeqCst) {
                        continue;
                    }
                    return;
                }
            }
        });
    if spawned.is_err() {
        sampling.store(false, Ordering::SeqCst);
    }
}

/// How often the run-time guard ([`RunGuard`]) reads the memory.
const GUARD_POLL: Duration = Duration::from_millis(100);

/// The run-time guard of a granted run the photographer asked for
/// (`memory_budget::guard_trips`, G74/BRK5): while it lives a thread reads
/// the memory every [`GUARD_POLL`]; when the available memory comes within
/// `GUARD_MARGIN` of the floor it cancels the speculative work held and
/// stops the run (`stop`: its `RunOptions::terminate`) instead of letting
/// it take the system below the floor. The broker's available memory is
/// the system's (`sysinfo`: `ullAvailPhys` on Windows, the webview's
/// processes included; the Lenovo harness's 1 s sampler reads the same in
/// MiB, 0.954 of the log's MB in 1081 pairs, WBRK2–4).
pub(crate) struct RunGuard {
    label: &'static str,
    /// Ended (the run is over), the memory it stopped the run at, and the
    /// lowest available memory it read (logged at the end: WBRK5 saw no stop
    /// and could not tell a guard that read high memory from one that did
    /// not run, G74/BRK6).
    state: Arc<std::sync::Mutex<GuardState>>,
}

/// [`RunGuard`]'s state: ended, the reading it stopped the run at, the
/// lowest reading.
type GuardState = (
    bool,
    Option<rawtonic_runtime::memory_budget::Reading>,
    Option<rawtonic_runtime::memory_budget::Reading>,
);

impl RunGuard {
    pub(crate) fn start(label: &'static str, stop: impl Fn() + Send + 'static) -> Self {
        Self::start_reading(label, crate::memory_pressure::reading, GUARD_POLL, stop)
    }

    fn start_reading(
        label: &'static str,
        read: impl Fn() -> rawtonic_runtime::memory_budget::Reading + Send + 'static,
        poll: Duration,
        stop: impl Fn() + Send + 'static,
    ) -> Self {
        let state = Arc::new(std::sync::Mutex::new((false, None, None)));
        let thread_state = state.clone();
        let _ = std::thread::Builder::new()
            .name("memory-run-guard".into())
            .spawn(move || {
                loop {
                    let now = read();
                    {
                        let mut state = crate::state::lock::lock_recover(&thread_state);
                        if state.0 {
                            return;
                        }
                        if state.2.is_none_or(|lowest: rawtonic_runtime::memory_budget::Reading| {
                            now.available < lowest.available
                        }) {
                            state.2 = Some(now);
                        }
                        if rawtonic_runtime::memory_budget::guard_trips(&now) {
                            state.1 = Some(now);
                        }
                    }
                    if rawtonic_runtime::memory_budget::guard_trips(&now) {
                        let cancelled = BROKER.cancel_speculative();
                        stop();
                        log::info!(
                            "memory broker: {label} stopped, {} MB available ({} MB kept for the system, {} MB margin); {cancelled} speculative jobs cancelled",
                            now.available / MB,
                            rawtonic_runtime::memory_budget::floor(now.total) / MB,
                            rawtonic_runtime::memory_budget::GUARD_MARGIN / MB,
                        );
                        return;
                    }
                    std::thread::sleep(poll);
                }
            });
        Self { label, state }
    }

    /// Ends the guard after the run: the memory it stopped the run at, if
    /// it did.
    pub(crate) fn finish(self) -> Option<rawtonic_runtime::memory_budget::Reading> {
        let mut state = crate::state::lock::lock_recover(&self.state);
        state.0 = true;
        if let Some(lowest) = state.2 {
            log::info!(
                "memory broker: {} guard ended; lowest {} MB available during the run (it stops a run below {} MB)",
                self.label,
                lowest.available / MB,
                (rawtonic_runtime::memory_budget::floor(lowest.total)
                    + rawtonic_runtime::memory_budget::GUARD_MARGIN)
                    / MB,
            );
        }
        state.1
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        crate::state::lock::lock_recover(&self.state).0 = true;
    }
}

/// One attempt, without waiting: granted, or why not. For worker loops that
/// wait in their own way (the multi view's background decodes).
pub(crate) fn try_now(
    request: Request,
    waited: Duration,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<Granted, Wait> {
    try_now_seeing(request, None, visible_busy(), waited, cancel)
}

/// [`try_now`] with whether the visible photo counts as busy, for a P1
/// that waits under `waiting` (its attempts are kept for that wait,
/// `Broker::asked_short`).
fn try_now_seeing(
    request: Request,
    waiting: Option<&rawtonic_runtime::memory_budget::AskedWaiting>,
    visible_busy: bool,
    waited: Duration,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<Granted, Wait> {
    let read = &crate::memory_pressure::reading;
    let granted = match waiting {
        Some(waiting) => {
            BROKER.try_reserve_waiting(request, waiting, read, visible_busy, waited, cancel)
        }
        None => BROKER.try_reserve(request, read, visible_busy, waited, cancel),
    }?;
    log_grant(&granted, waited);
    ensure_sampler();
    Ok(granted)
}

/// The loop of [`reserve`] and [`reserve_blocking`]: one attempt, with the
/// class `class_now` says (a request made ahead the photographer asks for
/// meanwhile becomes `Asked`), the log line on a change of reason and the
/// asked-waiting count.
struct Waiter<'a> {
    request: Request,
    start: Instant,
    held: Option<Wait>,
    asked_waiting: Option<rawtonic_runtime::memory_budget::AskedWaiting>,
    /// Told each new reason it waits for.
    on_wait: Option<&'a mut (dyn FnMut(Wait) + Send)>,
    /// Not held back by the visible photo's decode and frames
    /// ([`reserve_blocking_after_frames`]).
    after_frames: bool,
}

impl<'a> Waiter<'a> {
    fn new(request: Request) -> Self {
        Self {
            request,
            start: Instant::now(),
            held: None,
            asked_waiting: None,
            on_wait: None,
            after_frames: false,
        }
    }

    fn attempt(
        &mut self,
        class: Class,
        cancel: &Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Granted, Wait> {
        let request = Request {
            class,
            ..self.request
        };
        if class == Class::Asked && self.asked_waiting.is_none() {
            self.asked_waiting = Some(BROKER.waiting_asked());
        }
        let busy = !self.after_frames && visible_busy();
        let outcome = try_now_seeing(
            request,
            self.asked_waiting.as_ref(),
            busy,
            self.start.elapsed(),
            cancel.clone(),
        );
        match outcome {
            Ok(granted) => {
                self.asked_waiting = None;
                Ok(granted)
            }
            Err(wait) => {
                if self.held.as_ref().map(std::mem::discriminant)
                    != Some(std::mem::discriminant(&wait))
                {
                    log::info!(
                        "memory broker: {} ({}) waits, {} (estimate {} MB); {}",
                        request.label,
                        class.name(),
                        describe(wait),
                        request.need / MB,
                        crate::memory_pressure::memory_line()
                    );
                    if let Some(on_wait) = self.on_wait.as_mut() {
                        on_wait(wait);
                    }
                }
                self.held = Some(wait);
                Err(wait)
            }
        }
    }

    fn timed_out(&self, timeout: Option<Duration>) -> Option<NotStarted> {
        let wait = self.held?;
        if timeout.is_some_and(|t| self.start.elapsed() >= t) {
            log::info!(
                "memory broker: {} not started, still waiting ({}) after {} s; {}",
                self.request.label,
                describe(wait),
                self.start.elapsed().as_secs(),
                crate::memory_pressure::memory_line()
            );
            return Some(NotStarted::TimedOut(wait));
        }
        None
    }
}

/// Waits until `request` is granted (`Broker::try_reserve`): its class each
/// attempt from `class_now`, `give_up` checked before each, at most
/// `timeout` (None: no limit; a P1 is never refused, it waits only for
/// another exclusive P1 or briefly for the visible photo). `cancel` stops
/// speculative work when a P0/P1 needs its room.
pub(crate) async fn reserve(
    request: Request,
    class_now: impl Fn() -> Class,
    give_up: impl FnMut() -> Option<&'static str>,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    timeout: Option<Duration>,
) -> Result<Granted, NotStarted> {
    reserve_telling(|| request, class_now, give_up, cancel, timeout, &mut |_| {}).await
}

/// [`reserve`] with the request as `request_now` makes it each attempt (an
/// AI mask run's estimate drops once the photo's warped image is cached),
/// telling `on_wait` each new reason it waits for (an AI mask run that
/// waits for memory tells the photographer, G74/BRK2).
pub(crate) async fn reserve_telling(
    mut request_now: impl FnMut() -> Request,
    class_now: impl Fn() -> Class,
    mut give_up: impl FnMut() -> Option<&'static str>,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    timeout: Option<Duration>,
    on_wait: &mut (dyn FnMut(Wait) + Send),
) -> Result<Granted, NotStarted> {
    let mut waiter = Waiter::new(request_now());
    waiter.on_wait = Some(on_wait);
    loop {
        if let Some(reason) = give_up() {
            return Err(NotStarted::GaveUp(reason));
        }
        waiter.request = request_now();
        if let Ok(granted) = waiter.attempt(class_now(), &cancel) {
            return Ok(granted);
        }
        if let Some(not_started) = waiter.timed_out(timeout) {
            return Err(not_started);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// [`reserve`] on a worker thread (the step prefetch): sleeps between
/// attempts.
pub(crate) fn reserve_blocking(
    request: Request,
    give_up: impl FnMut() -> Option<&'static str>,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    timeout: Option<Duration>,
) -> Result<Granted, NotStarted> {
    wait_blocking(Waiter::new(request), give_up, cancel, timeout)
}

/// [`reserve_blocking`] for work that follows a frame of the open photo
/// and is part of what it shows (the colour noise view's render input,
/// built after a final frame): not held back while the photo's decode or
/// frames run, which hold their own growth (`hold_visible_frame`) and never
/// wait for it.
pub(crate) fn reserve_blocking_after_frames(
    request: Request,
    give_up: impl FnMut() -> Option<&'static str>,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    timeout: Option<Duration>,
) -> Result<Granted, NotStarted> {
    let mut waiter = Waiter::new(request);
    waiter.after_frames = true;
    wait_blocking(waiter, give_up, cancel, timeout)
}

fn wait_blocking(
    mut waiter: Waiter<'_>,
    mut give_up: impl FnMut() -> Option<&'static str>,
    cancel: Option<Arc<dyn Fn() + Send + Sync>>,
    timeout: Option<Duration>,
) -> Result<Granted, NotStarted> {
    let request = waiter.request;
    loop {
        if let Some(reason) = give_up() {
            return Err(NotStarted::GaveUp(reason));
        }
        if let Ok(granted) = waiter.attempt(request.class, &cancel) {
            return Ok(granted);
        }
        if let Some(not_started) = waiter.timed_out(timeout) {
            return Err(not_started);
        }
        std::thread::sleep(POLL);
    }
}

/// Logs the memory at the start and end of a stage (G74/BRK1 harness: the
/// preview jobs and the AI mask's stages, to attribute what a click adds).
pub(crate) struct Stage {
    what: String,
    start: Instant,
}

impl Stage {
    pub(crate) fn new(what: impl Into<String>) -> Self {
        let what = what.into();
        log::info!(
            "Develop memory: {what} started; {}",
            crate::memory_pressure::memory_line()
        );
        Self {
            what,
            start: Instant::now(),
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        log::info!(
            "Develop memory: {} ended after {} ms; {}",
            self.what,
            self.start.elapsed().as_millis(),
            crate::memory_pressure::memory_line()
        );
    }
}

/// Registers the reclaim ledger's holders and the release log (once, at
/// start). Order: the open photo's reduction, decodes held for neighbours (the multi view's written
/// ones and the step prefetch's kept one) and the bases of grid tiles → other photos' decodes and
/// preview bases in Develop's caches; each counts only buffers nothing else
/// holds (the open photo's decode is shared with its cache entry), and the
/// broker reads the memory again after releasing. Not the open photo's warped or
/// transformed images: a click's new layer renders from them (REV1 review:
/// dropping them made the frame rebuild the full-resolution transform beside
/// the network). Idle models other than the one asked for and the GPU export
/// processor come with step 2.
/// Registers the broker's release log (also for headless exports).
pub(crate) fn enable_release_log() {
    Broker::set_release_log(log_release);
}

pub(crate) fn start(app: &tauri::AppHandle) {
    enable_release_log();
    rawtonic_onnx::on_idle_check(hold_idle_check);
    rawtonic_onnx::on_inline_check(hold_inline_check);
    let (bytes_app, release_app) = (app.clone(), app.clone());
    BROKER.register_reclaim(
        "reduced preview source",
        0,
        move || {
            bytes_app
                .state::<crate::state::develop::DevelopSession>()
                .releasable_reduction_bytes()
        },
        move || {
            release_app
                .state::<crate::state::develop::DevelopSession>()
                .release_reduction();
            rawtonic_runtime::allocator::release_freed_memory();
        },
    );
    BROKER.register_reclaim(
        "decodes held for neighbours",
        0,
        || {
            (crate::multi_view_prefetch::held_written_bytes()
                + crate::proxy_worker::kept_ahead_bytes()) as u64
        },
        || {
            crate::multi_view_prefetch::release_held_written();
            crate::proxy_worker::forget_ahead();
            rawtonic_runtime::allocator::release_freed_memory();
        },
    );
    let (bytes_app, release_app) = (app.clone(), app.clone());
    let bases = |app: &tauri::AppHandle, clear: bool| {
        let thumbnails = app.state::<crate::state::thumbnails::ThumbnailState>();
        let mut bases = crate::state::lock::lock_recover(&thumbnails.geometry_cache);
        if clear {
            bases.clear();
        }
        bases.bytes()
    };
    BROKER.register_reclaim(
        "bases of grid tiles",
        0,
        move || bases(&bytes_app, false),
        move || {
            bases(&release_app, true);
            rawtonic_runtime::allocator::release_freed_memory();
        },
    );
    let pressed_app = app.clone();
    crate::memory_pressure::watch(Arc::new(move |_| {
        bases(&pressed_app, true);
        pressed_app
            .state::<crate::state::develop::DevelopSession>()
            .release_reduction();
    }));
    let bytes_app = app.clone();
    let release_app = app.clone();
    BROKER.register_reclaim(
        "other photos' decodes in Develop's cache",
        1,
        move || {
            let develop = bytes_app.state::<crate::state::develop::DevelopSession>();
            crate::state::lock::lock_recover(&develop.decoded_image_cache).releasable_bytes() as u64
        },
        move || {
            let develop = release_app.state::<crate::state::develop::DevelopSession>();
            crate::state::lock::lock_recover(&develop.decoded_image_cache).clear();
            crate::state::lock::lock_recover(&develop.reusable_previews).clear();
            rayon::spawn_broadcast(|_| rawtonic_runtime::allocator::release_freed_memory());
            rawtonic_runtime::allocator::release_freed_memory();
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `rawtonic_gpu::memory_turns` is one process-wide scheduler for the
    /// whole test binary: the tests that take real turns run one after
    /// another, so an asked run of one cannot refuse another's photo and
    /// the other's run cannot be refused by one (G74/MEMT1 review r1).
    static TURNS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The run-time guard stops the run when the available memory comes
    /// within the margin of the floor (WBRK4 L85_c20_r1: 3934 → 1294 MiB in
    /// 9 s after a 2563 MB grant), and says nothing for a run that ended
    /// before.
    #[test]
    fn the_run_guard_stops_a_run_near_the_floor() {
        use rawtonic_runtime::memory_budget::{GUARD_MARGIN, Reading, floor};
        let total = 15_859 * MB;
        let floor = floor(total);
        let falling = Arc::new(AtomicU64::new(floor + 2636 * MB));
        let read_from = falling.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let guard = RunGuard::start_reading(
            "AI subject click",
            move || Reading {
                total,
                available: read_from.load(Ordering::SeqCst),
                app: Some(3481 * MB),
            },
            Duration::from_millis(5),
            move || stop.store(true, Ordering::SeqCst),
        );
        std::thread::sleep(Duration::from_millis(30));
        assert!(!stopped.load(Ordering::SeqCst));
        falling.store(floor + GUARD_MARGIN - MB, Ordering::SeqCst);
        let start = Instant::now();
        while !stopped.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(stopped.load(Ordering::SeqCst));
        let at = guard.finish().expect("stopped");
        assert_eq!(at.available, floor + GUARD_MARGIN - MB);

        // A run that ended first: no stop, nothing reported.
        let low = Arc::new(AtomicBool::new(false));
        let read_low = low.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let guard = RunGuard::start_reading(
            "AI subject click",
            move || Reading {
                total,
                available: if read_low.load(Ordering::SeqCst) {
                    0
                } else {
                    total
                },
                app: None,
            },
            Duration::from_millis(5),
            move || stop.store(true, Ordering::SeqCst),
        );
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(guard.finish(), None);
        low.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        assert!(!stopped.load(Ordering::SeqCst));
    }

    /// WBRK5 S4_P7000_r2 (G74/BRK6): after a pending layer's hold the saved
    /// thumbnail of the open 50 MP CR2 was granted 1207 MB with 1543 MB of
    /// room (3168 MB available, app 4798 MB) and took the Lenovo from 3168
    /// to 1500 MB available, below the floor, in about a second; the
    /// thumbnails that rendered from the decode peaked at +1561–2021 MB.
    /// It waits now until the room for that is there.
    #[test]
    fn a_saved_thumbnail_of_the_open_photo_waits_for_room_for_its_measured_peak() {
        use rawtonic_runtime::memory_budget::Reading;
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let pixels = 8688 * 5792;
        let request = open_photo_thumbnail_request(pixels, None, false);
        assert!(request.need >= 2021 * MB, "{} MB", request.need / MB);
        let after_the_hold = Reading {
            total: 15_859 * MB,
            available: 3168 * MB,
            app: Some(4798 * MB),
        };
        assert!(matches!(
            broker.try_reserve(request, &|| after_the_hold, false, Duration::ZERO, None),
            Err(Wait::Memory { .. })
        ));
        // Once the room is there (the model unloaded, another photo's
        // caches gone), it renders.
        let freed = Reading {
            available: 4000 * MB,
            ..after_the_hold
        };
        assert!(
            broker
                .try_reserve(
                    open_photo_thumbnail_request(pixels, None, false),
                    &|| freed,
                    false,
                    Duration::ZERO,
                    None
                )
                .is_ok()
        );
        // A full-RAW fallback (no matching preloaded decode) reserves the
        // extra decode overhead on top of the thumbnail work.
        let fallback = open_photo_thumbnail_request(pixels, None, true);
        assert_eq!(
            fallback.need,
            pixels * (THUMBNAIL_BYTES_PER_PIXEL + THUMBNAIL_DECODE_BYTES_PER_PIXEL)
        );
        assert!(matches!(
            broker.try_reserve(fallback, &|| freed, false, Duration::ZERO, None),
            Err(Wait::Memory { .. })
        ));
        // The rebuild measured its peak (+2021 MB as in WBRK5).
        let rebuild = broker
            .try_reserve(
                open_photo_thumbnail_request(pixels, None, false),
                &|| freed,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room");
        broker.observe(4798 * MB + 2021 * MB);
        drop(rebuild);
        assert!(broker.corrected("saved thumbnail of the open photo", Plan::Full, 0) >= 2021 * MB);
        // A save that leaves the base as it was (an exposure edit) renders
        // from the base its last render cached: it adds no full-resolution
        // copy and renders at once (review r1), whatever a rebuild took
        // before (review r2).
        let cached = open_photo_thumbnail_request(pixels, Some(1280 * 853), false);
        assert!(cached.need < 50 * MB);
        assert!(
            broker
                .try_reserve(cached, &|| after_the_hold, false, Duration::ZERO, None)
                .is_ok()
        );
        // A base a tight crop kept at full resolution is flipped and
        // straightened at that size: counted as a rebuild (review r3).
        assert_eq!(
            open_photo_thumbnail_request(pixels, Some(pixels), false).need,
            open_photo_thumbnail_request(pixels, None, false).need
        );
    }

    /// Something held after an answer: tells when it is dropped.
    struct Held(Arc<AtomicBool>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl HeldAnswer for Held {
        fn label(&self) -> &'static str {
            "test answer"
        }
    }

    async fn dropped_within(flag: &AtomicBool, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if flag.load(Ordering::SeqCst) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        flag.load(Ordering::SeqCst)
    }

    /// A frame of the open photo that builds a base, renders and leaves
    /// nothing to build after it.
    fn frame_building_its_caches() {
        let mut frame = hold_visible_frame(1);
        note_frame_base_built(frame_cache_releases());
        frame.rendered();
    }

    /// One test for the process-wide frame counters (G74/BRK3, BRK4): what
    /// an AI mask's answer holds lasts until a frame started after the
    /// answer has ended and no more of its caches are being built, not one
    /// that was under way already; leaving the photo ends it too. Only a
    /// frame whose base was built (or found built) after the release it saw
    /// builds the frame caches a release let go.
    #[tokio::test]
    async fn an_answer_is_held_until_the_frame_with_its_mask_settles() {
        // The caches let go (an idle compile), then a frame builds them.
        note_frame_caches_dropped();
        assert!(frame_caches_dropped());
        let mut before = hold_visible_frame(1);
        let dropped = Arc::new(AtomicBool::new(false));
        let building = Arc::new(AtomicBool::new(false));
        let still_building = building.clone();
        hold_after_answer(
            Held(dropped.clone()),
            true,
            move || still_building.load(Ordering::SeqCst),
            || false,
            || false,
        );
        assert!(frame_counted_by_an_answer());
        // The frame under way at the answer ends: it was not the mask's.
        note_frame_base_built(frame_cache_releases());
        before.rendered();
        drop(before);
        assert!(!frame_caches_dropped());
        assert!(!dropped_within(&dropped, Duration::from_millis(400)).await);
        // A frame cancelled (a newer request replaced it) says nothing.
        note_frame_caches_dropped();
        drop(hold_visible_frame(1));
        assert!(frame_caches_dropped());
        assert!(!dropped_within(&dropped, Duration::from_millis(300)).await);
        // The frame with the mask, served from the photo's kept base: it
        // builds nothing, the caches stay gone (WBRK3: a 13–17 ms frame
        // marked them built and the grant left the frame out, BRK4). Its
        // colour noise render input is built after it: the answer stays
        // held until that is done.
        building.store(true, Ordering::SeqCst);
        let mut with_mask = hold_visible_frame(1);
        assert!(!dropped_within(&dropped, Duration::from_millis(300)).await);
        with_mask.rendered();
        drop(with_mask);
        assert!(frame_caches_dropped());
        assert!(!dropped_within(&dropped, Duration::from_millis(400)).await);
        building.store(false, Ordering::SeqCst);
        assert!(dropped_within(&dropped, Duration::from_secs(2)).await);
        // Its count of the frame goes with it.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!frame_counted_by_an_answer());

        // A base built ahead of the frames (or an earlier frame's) since
        // the release: the next rendered frame builds the caches.
        note_frame_base_built(frame_cache_releases());
        let mut served = hold_visible_frame(1);
        served.rendered();
        drop(served);
        assert!(!frame_caches_dropped());
        // A frame that builds them.
        note_frame_caches_dropped();
        frame_building_its_caches();
        assert!(!frame_caches_dropped());

        // A frame under way at a release does not clear it (review r2).
        let mut under_way = hold_visible_frame(1);
        let build = frame_cache_releases();
        note_frame_caches_dropped();
        note_frame_base_built(build);
        under_way.rendered();
        drop(under_way);
        assert!(frame_caches_dropped());

        // An answer whose run reserved nothing (Landscape, People, a cached
        // mask) holds what is still to come: the frame, with the caches
        // gone (BRK4).
        let held = answer_hold(None, "AI test selection", 1000, Some(0));
        assert!(held.counts_frame);
        let entry = BROKER
            .held()
            .into_iter()
            .find(|h| h.id == held.reservation.id())
            .expect("held in the broker");
        assert_eq!(entry.class, Class::Asked);
        assert_eq!(entry.estimate, 1000 * FRAME_BYTES_PER_PIXEL);
        assert!(!entry.exclusive);
        drop(held);
        frame_building_its_caches();
        let held = answer_hold(None, "AI test selection", 1000, Some(0));
        assert!(!held.counts_frame);
        let entry = BROKER
            .held()
            .into_iter()
            .find(|h| h.id == held.reservation.id())
            .expect("held in the broker");
        assert_eq!(entry.estimate, 0);
        drop(held);

        // Leaving the photo ends the hold at once.
        let left = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let gone_now = gone.clone();
        hold_after_answer(
            Held(left.clone()),
            false,
            || false,
            move || gone_now.load(Ordering::SeqCst),
            || false,
        );
        assert!(!dropped_within(&left, Duration::from_millis(300)).await);
        gone.store(true, Ordering::SeqCst);
        assert!(dropped_within(&left, Duration::from_secs(2)).await);
    }

    /// G74/OBJW4: an export's next photo is not held back by an object
    /// click held after its answer. With room it is granted at once beside
    /// the hold (not after the alone wait for a run asked for, and not
    /// started alone without its grant). Short of room, a hold that counts
    /// the frame with the mask keeps the photo from starting without its
    /// grant beside it until it ends (review r1); one that counts no frame
    /// yields at once and the photo goes on as with nothing held. Lenovo, OBJW1Q2
    /// pair1: the photo (1108 MB) waited 22.5 s for the 15 s hold with
    /// 3456 MB free, an 8-photo export took 59 s instead of 35.6 s.
    #[tokio::test]
    async fn an_export_photo_passes_a_held_answer_and_a_short_one_ends_the_hold() {
        let broker = test_broker();
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(3_400)));
        let read = room_of(room);
        let click = broker
            .try_reserve(
                Request::new(Class::Asked, "AI object selection", 2_092 * MB)
                    .exclusive()
                    .only_when_it_fits(),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("the click fits")
            .reservation;
        let click_id = click.id();
        // Answered; the frame with the mask (500 MB) is still to come.
        broker.settle(&click, 500 * MB, read().app);
        // Long alone waits: a photo held back by the click would show.
        let waits = AloneWaits {
            asked: Duration::from_secs(30),
            asked_room: Duration::from_secs(30),
            other: Duration::from_millis(100),
        };
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_108 * MB);
        // 3400 − 500 still to come ≥ 1108: granted at once beside the hold.
        let started = Instant::now();
        let admitted = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            waits,
            &run,
            photo,
            None,
            || false,
        )
        .expect("granted");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the photo waited {:?} for the held answer",
            started.elapsed()
        );
        assert!(!run.state.lock().unwrap().runs_alone, "granted, not alone");
        assert!(
            broker.held().iter().any(|h| h.id == click_id),
            "the click keeps its hold while the photo fits"
        );
        drop(admitted);

        let admit_on_a_thread = |started: Arc<AtomicBool>| {
            let run = Arc::clone(&run);
            std::thread::spawn(move || {
                let admitted = admit_export_photo_with(
                    broker,
                    &room_of(room),
                    Duration::from_millis(5),
                    waits,
                    &run,
                    photo,
                    None,
                    || false,
                );
                started.store(true, Ordering::SeqCst);
                admitted
            })
        };

        // Short of room (1000 − 500 < 1108) beside a hold that counts the
        // frame with the mask: the photo, alone, does not start without
        // its grant beside that frame past the alone wait (review r1); it
        // starts once the hold ends.
        room.store(1_000, Ordering::SeqCst);
        let started = Arc::new(AtomicBool::new(false));
        let waiting = admit_on_a_thread(started.clone());
        std::thread::sleep(waits.other * 4);
        assert!(!started.load(Ordering::SeqCst), "started beside the frame");
        drop(click);
        let admitted = waiting.join().unwrap().expect("starts");
        assert!(started.load(Ordering::SeqCst));
        drop(admitted);
        assert!(broker.held().is_empty());

        // A hold that counts no frame only keeps background work back for
        // a follow-up click: short of room (500 < 1108), it yields and the
        // photo goes on as with nothing held.
        room.store(500, Ordering::SeqCst);
        let answer = broker.hold(Class::Asked, "AI object selection", 0, read().app);
        broker.settle(&answer, 0, read().app);
        let answer_id = answer.id();
        let dropped = Arc::new(AtomicBool::new(false));
        struct HeldClick(
            Option<rawtonic_runtime::memory_budget::Reservation>,
            Arc<AtomicBool>,
        );
        impl Drop for HeldClick {
            fn drop(&mut self) {
                // Released before it says so.
                drop(self.0.take());
                self.1.store(true, Ordering::SeqCst);
            }
        }
        impl HeldAnswer for HeldClick {
            fn label(&self) -> &'static str {
                "AI object selection"
            }
        }
        let yields_at = broker.answer_yields();
        // The frame never settles here: only the yield ends the hold.
        hold_after_answer(
            HeldClick(Some(answer), dropped.clone()),
            false,
            || true,
            || false,
            move || broker.answer_yields() != yields_at,
        );
        assert!(!dropped_within(&dropped, Duration::from_millis(300)).await);
        let waiting = admit_on_a_thread(Arc::new(AtomicBool::new(false)));
        assert!(dropped_within(&dropped, Duration::from_secs(2)).await);
        assert!(!broker.held().iter().any(|h| h.id == answer_id));
        // Nothing of its export runs: it starts alone as without the hold.
        let admitted = waiting.join().unwrap().expect("starts");
        drop(admitted);
        assert!(broker.held().is_empty());
    }

    /// A memory reading for the export admission's tests: `room` MB above
    /// the floor of a 16 GB machine.
    fn room_of(room: &'static AtomicU64) -> impl Fn() -> rawtonic_runtime::memory_budget::Reading {
        move || rawtonic_runtime::memory_budget::Reading {
            total: 16_000 * MB,
            available: rawtonic_runtime::memory_budget::floor(16_000 * MB)
                + room.load(Ordering::SeqCst) * MB,
            app: Some(3_000 * MB),
        }
    }

    fn running(run: &ExportRun) -> usize {
        run.state.lock().unwrap().running
    }

    const TEST_WAITS: AloneWaits = AloneWaits {
        asked: Duration::from_millis(400),
        asked_room: Duration::from_millis(100),
        other: Duration::from_millis(100),
    };

    #[test]
    fn subject_export_waits_without_a_photo_hold_and_releases_before_render() {
        let broker = Box::leak(Box::new(Broker::new())) as &'static Broker;
        let room = Box::leak(Box::new(AtomicU64::new(6_200))) as &'static AtomicU64;
        let run = Arc::new(ExportRun::default());
        let loaded = AtomicBool::new(false);
        let quotes = std::cell::Cell::new(0);
        let subject = || {
            quotes.set(quotes.get() + 1);
            ExportSubjectRequest {
                bytes: if loaded.load(Ordering::SeqCst) {
                    4200 * MB
                } else {
                    4700 * MB
                },
                model: None,
            }
        };
        let admit = |bytes, attempts, wait| {
            let polls = std::cell::Cell::new(0);
            admit_export_photo_with_subject(
                broker,
                &room_of(room),
                Duration::ZERO,
                AloneWaits {
                    asked: wait,
                    asked_room: wait,
                    other: wait,
                },
                &|| false,
                &|| false,
                &run,
                Request::new(Class::Export, "photo", bytes * MB),
                None,
                Some(&subject),
                || {
                    polls.set(polls.get() + 1);
                    // Admission checks again after quoting outside the lock.
                    polls.get() > 2 * attempts
                },
            )
        };
        let estimates = || {
            broker
                .held()
                .iter()
                .map(|h| h.estimate / MB)
                .collect::<Vec<_>>()
        };

        // Same 6200 MB and photo sizes as the post-decode deadlock probe.
        // A starts cold. B neither claims a photo hold nor quotes another
        // cold model while A has the Subject phase.
        let wait = Duration::from_secs(60);
        let mut first = admit(1100, 1, wait).expect("A starts with both costs");
        assert_eq!(estimates(), [1100, 4700]);
        assert!(admit(1016, 2, wait).is_none());
        assert_eq!(quotes.get(), 1);
        assert_eq!(estimates(), [1100, 4700]);

        // The model is warm. While A still renders, 6200 MB is 116 MB short.
        // B holds nothing until that room becomes available.
        loaded.store(true, Ordering::SeqCst);
        drop(first.take_subject().unwrap());
        assert_eq!(estimates(), [1100]);
        let epoch = broker.sample_epoch().expect("A still holds its photo");
        assert!(admit(1016, 2, wait).is_none());
        assert_eq!(broker.sample_epoch(), Some(epoch));
        assert_eq!(estimates(), [1100]);
        room.store(6400, Ordering::SeqCst);
        let second = admit(1016, 1, wait).expect("B starts while A renders");
        assert_eq!(estimates(), [1100, 1016, 4200]);
        // B exits before it reaches detection (cancellation or decode error).
        drop(second);
        assert_eq!(estimates(), [1100]);
        drop(first);

        // The phase alone fits, but not the complete photo. While waiting
        // there is no grant, and cancellation leaves the broker untouched.
        room.store(5000, Ordering::SeqCst);
        assert!(admit(1016, 2, wait).is_none());
        assert!(estimates().is_empty());
        assert_eq!(running(&run), 0);
        // The existing alone fallback counts both costs before the photo
        // starts. Even after detection, a second photo waits for its file.
        let mut alone = admit(1016, 1, Duration::ZERO).expect("photo starts alone");
        assert_eq!(estimates(), [1016, 4200]);
        drop(alone.take_subject().unwrap());
        room.store(8000, Ordering::SeqCst);
        assert!(admit(1100, 2, wait).is_none());
        assert_eq!(estimates(), [1016]);
        drop(alone);
        drop(admit(1100, 1, wait).expect("alone photo finished"));
        assert!(estimates().is_empty());
    }

    /// G74 should_fix (AIMEM5, PR #1330): `take_subject` on a two-part grant.
    /// The Subject part is handed out exactly once, the photo part stays with
    /// the photo (still counted in the broker until the admission is
    /// dropped), a second call returns `None`, and dropping the handed-out
    /// Subject releases its part so the broker's ledger ends at zero.
    #[test]
    fn take_subject_hands_out_the_subject_exactly_once_and_releases_it_on_drop() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let run = Arc::new(ExportRun::default());
        let mut admission = test_export_admission_on_with_subject(broker, &run);
        // A two-part grant: the photo and the Subject reservation both count.
        assert_eq!(broker.held().len(), 2);
        assert!(run.state.lock().unwrap().subject_running);
        assert_eq!(running(&run), 1);

        // The Subject part is handed out once and the photo part stays held.
        let subject = admission.take_subject().expect("Subject part handed out");
        assert_eq!(broker.held().len(), 2);
        assert_eq!(running(&run), 1);
        assert!(
            admission.take_subject().is_none(),
            "a second call hands out nothing"
        );
        // Taking the Subject does not end it: the run is still counting the
        // handed-out guard, so the next photo with a Subject mask still waits
        // for this one's detection.
        assert!(run.state.lock().unwrap().subject_running);

        // The handed-out Subject releases its reservation; only the photo remains.
        drop(subject);
        assert!(!run.state.lock().unwrap().subject_running);
        assert_eq!(broker.held().len(), 1);
        assert_eq!(running(&run), 1);

        // Dropping the admission releases the photo part: ledger at zero.
        drop(admission);
        assert!(broker.held().is_empty());
        assert_eq!(running(&run), 0);
    }

    #[test]
    fn a_click_holding_its_grant_does_not_stop_an_alone_subject_photo_past_its_wait() {
        let broker = Box::leak(Box::new(Broker::new())) as &'static Broker;
        let room = Box::leak(Box::new(AtomicU64::new(6200))) as &'static AtomicU64;
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let click = broker
            .try_reserve(
                Request::new(Class::Asked, "Subject click", 1000 * MB),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        let photo = admit_export_photo_with_subject(
            broker,
            &read,
            Duration::ZERO,
            AloneWaits {
                asked: Duration::ZERO,
                asked_room: Duration::ZERO,
                other: Duration::ZERO,
            },
            &|| false,
            &|| false,
            &run,
            Request::new(Class::Export, "photo", 1100 * MB),
            None,
            Some(&|| ExportSubjectRequest {
                bytes: 4700 * MB,
                model: None,
            }),
            || false,
        )
        .expect("the export must finish to give the click its turn");
        assert_eq!(broker.held().len(), 3);
        drop(photo);
        assert_eq!(broker.held().len(), 1);
        drop(click);
        assert!(broker.held().is_empty());
    }

    /// An export's photos (G74/MEMNR2): with room each is granted and counted
    /// until its admission is dropped; without room a second photo waits
    /// while another runs, and starts (held, never refused) once it is the
    /// only one in flight; a cancelled one gives up.
    #[test]
    fn export_photos_start_with_room_or_alone() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let request = Request::new(Class::Export, "export of a photo", 1_500 * MB);
        let first = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            TEST_WAITS,
            &run,
            request,
            None,
            || false,
        )
        .expect("room for it");
        assert_eq!(running(&run), 1);
        assert_eq!(broker.held().len(), 1);

        // 4000 - 1500 unspent = 2500 MB: a second fits.
        let second = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            TEST_WAITS,
            &run,
            request,
            None,
            || false,
        )
        .expect("room for a second");
        // Less memory now: 2000 - 3000 unspent, and 500 MB once one ends.
        room.store(2_000, Ordering::SeqCst);
        let started = Arc::new(AtomicBool::new(false));
        let third = {
            let (run, started) = (Arc::clone(&run), Arc::clone(&started));
            std::thread::spawn(move || {
                let admitted = admit_export_photo_with(
                    broker,
                    &room_of(room),
                    Duration::from_millis(5),
                    TEST_WAITS,
                    &run,
                    request,
                    None,
                    || false,
                );
                started.store(true, Ordering::SeqCst);
                admitted
            })
        };
        // It waits while others of its export run, past the alone wait.
        std::thread::sleep(TEST_WAITS.other * 3);
        assert!(!started.load(Ordering::SeqCst));
        drop(first);
        std::thread::sleep(TEST_WAITS.other * 3);
        assert!(!started.load(Ordering::SeqCst), "one still runs");
        // The memory stays short, but it is the only photo in flight now.
        room.store(0, Ordering::SeqCst);
        drop(second);
        let third = third.join().unwrap().expect("alone, it starts");
        assert_eq!(running(&run), 1);
        let held = broker.held();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].class, Class::Export);
        assert_eq!(held[0].estimate, 1_500 * MB);
        drop(third);
        assert_eq!(running(&run), 0);
        assert!(broker.held().is_empty());

        // Cancelled while it waits: nothing starts.
        let other = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            TEST_WAITS,
            &run,
            request,
            None,
            || false,
        )
        .expect("alone");
        let cancel = Arc::new(AtomicBool::new(false));
        let waiting = {
            let (run, cancel) = (Arc::clone(&run), Arc::clone(&cancel));
            std::thread::spawn(move || {
                admit_export_photo_with(
                    broker,
                    &room_of(room),
                    Duration::from_millis(5),
                    TEST_WAITS,
                    &run,
                    request,
                    None,
                    || cancel.load(Ordering::SeqCst),
                )
                .is_some()
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        cancel.store(true, Ordering::SeqCst);
        assert!(!waiting.join().unwrap());
        drop(other);
        assert!(broker.held().is_empty());
    }

    /// A photo alone gives a run the photographer asked for up to
    /// `waits.asked`, a run asked for that waits for its grant `waits.other`
    /// from when the export's last photo in flight ended (G74/AISUB1),
    /// anything else `waits.other`; and a photo waiting for
    /// its room never holds back the open photo's frame or decode holds,
    /// nor a run the photographer asks for meanwhile (no deadlock between
    /// visible work and the export's wait).
    #[test]
    fn a_waiting_export_photo_holds_nothing_back() {
        let asked = Wait::Asked;
        let short = Wait::Memory { room: 0, need: MB };
        let waits = AloneWaits::APP;
        let zero = Duration::ZERO;
        let s = Duration::from_secs;
        let w = |photo, asked_held, alone| Waited {
            photo,
            asked_held,
            alone,
        };
        assert!(!alone_starts_within(
            asked,
            w(s(29), s(29), s(29)),
            true,
            false,
            waits
        ));
        // A granted run gets its wait from its grant, not from when the
        // photo began to wait (G74/AISUB3).
        assert!(!alone_starts_within(
            asked,
            w(s(60), s(29), s(60)),
            true,
            false,
            waits
        ));
        assert!(alone_starts_within(
            asked,
            w(zero, EXPORT_WAITS_FOR_ASKED, zero),
            true,
            false,
            waits
        ));
        assert!(!alone_starts_within(
            asked,
            w(s(1), zero, s(1)),
            false,
            false,
            waits
        ));
        assert!(alone_starts_within(
            asked,
            w(EXPORT_ALONE_WAIT, zero, EXPORT_ALONE_WAIT),
            false,
            false,
            waits
        ));
        // A waiting click: the photo waited 30 s while another of its export
        // ran, which just ended; the click gets the idle export first.
        assert!(!alone_starts_within(
            asked,
            w(s(30), zero, zero),
            false,
            false,
            waits
        ));
        assert!(alone_starts_within(
            asked,
            w(s(30), zero, EXPORT_ALONE_WAIT),
            false,
            false,
            waits
        ));
        // One that fits once the photos in flight ended gets longer
        // (G74/AISUB3).
        assert!(!alone_starts_within(
            asked,
            w(s(30), zero, EXPORT_ALONE_WAIT),
            false,
            true,
            waits
        ));
        assert!(alone_starts_within(
            asked,
            w(s(30), zero, EXPORT_WAITS_FOR_ASKED_ROOM),
            false,
            true,
            waits
        ));
        assert!(alone_starts_within(
            short,
            w(EXPORT_ALONE_WAIT, zero, zero),
            false,
            true,
            waits
        ));
        assert!(!alone_starts_within(
            short,
            w(Duration::from_millis(1_900), s(2), s(2)),
            true,
            true,
            waits
        ));
        // Short of room beside a run held after its answer (an export's
        // photo passes the hold, G74/OBJW4): the wait for a run asked for,
        // from when it saw it, however long the photo waited before
        // (review r1).
        assert!(!alone_starts_within(
            short,
            w(s(20), s(1), s(20)),
            true,
            false,
            waits
        ));
        assert!(alone_starts_within(
            short,
            w(s(40), EXPORT_WAITS_FOR_ASKED, s(40)),
            true,
            false,
            waits
        ));

        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(1_000)));
        let read = room_of(room);
        // A run the photographer asked for holds its grant.
        let click = broker
            .try_reserve(
                Request::new(Class::Asked, "AI subject click", 500 * MB).exclusive(),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        let run = Arc::new(ExportRun::default());
        let request = Request::new(Class::Export, "export of a photo", 200 * MB);
        // Waits no loaded machine reaches: while the click holds its grant
        // the photo is still waiting, whatever the test's own pace is.
        let never = AloneWaits {
            asked: Duration::from_secs(3_600),
            asked_room: Duration::from_secs(3_600),
            other: Duration::from_secs(3_600),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let photo = {
            let (run, cancel) = (Arc::clone(&run), Arc::clone(&cancel));
            std::thread::spawn(move || {
                admit_export_photo_with(
                    broker,
                    &room_of(room),
                    Duration::from_millis(5),
                    never,
                    &run,
                    request,
                    None,
                    || cancel.load(Ordering::SeqCst),
                )
                .is_some()
            })
        };
        // Meanwhile the open photo's frame and AI Denoise decode are held at
        // once (they never wait), and another asked run is decided: both
        // return at once by construction, the photo is waiting beside them.
        let frame = broker.hold(
            Class::Visible,
            "visible frame",
            2_000 * MB,
            Some(3_000 * MB),
        );
        let fill = broker
            .try_reserve(
                Request::new(Class::Asked, "AI fill", 100 * MB),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("an asked run is never held back by an export");
        assert!(!photo.is_finished(), "the photo still waits for the click");
        drop((frame, fill));
        cancel.store(true, Ordering::SeqCst);
        assert!(!photo.join().unwrap(), "a cancelled photo gives up");
        drop(click);
        assert!(broker.held().is_empty());
    }

    /// Once a run the photographer asked for has held its grant for longer
    /// than `waits.asked`, a photo without room starts alone beside it.
    #[test]
    fn a_waiting_export_photo_starts_alone_after_the_asked_wait() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(1_000)));
        let click = broker
            .try_reserve(
                Request::new(Class::Asked, "AI subject click", 500 * MB).exclusive(),
                &room_of(room),
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        let run = Arc::new(ExportRun::default());
        let request = Request::new(Class::Export, "export of a photo", 200 * MB);
        let start = Instant::now();
        let photo = admit_export_photo_with(
            broker,
            &room_of(room),
            Duration::from_millis(5),
            TEST_WAITS,
            &run,
            request,
            None,
            || false,
        )
        .expect("alone, after the asked wait");
        // A lower bound only: a loaded machine may take longer.
        assert!(start.elapsed() >= TEST_WAITS.asked);
        drop((photo, click));
        assert!(broker.held().is_empty());
    }

    #[test]
    fn a_waiting_export_photo_restarts_its_asked_wait_when_the_click_answers() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(1_000)));
        let read = room_of(room);
        let click = broker.hold(Class::Asked, "AI object selection", 500 * MB, read().app);
        let answered_at = std::cell::Cell::new(None::<Instant>);
        let polls = std::cell::Cell::new(0);
        let photo = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            TEST_WAITS,
            &Arc::new(ExportRun::default()),
            Request::new(Class::Export, "export of a photo", 1_108 * MB),
            None,
            || {
                if polls.replace(polls.get() + 1) == 1 {
                    // The old wait has elapsed, but the mask's frame still needs memory.
                    std::thread::sleep(TEST_WAITS.asked);
                    broker.settle(&click, 500 * MB, read().app);
                    answered_at.set(Some(Instant::now()));
                }
                false
            },
        )
        .expect("alone, after the answered hold's wait");
        assert!(answered_at.get().unwrap().elapsed() >= TEST_WAITS.asked);
        drop((photo, click));
        assert!(broker.held().is_empty());
    }

    /// The estimates of an export's photo, its fill and its AI Denoise decode
    /// (G74/MEMNR2, measured on the Mac mini: notes benchmark-results/
    /// memnr2-2026-11-30).
    #[test]
    fn export_estimates_scale_with_the_photo() {
        let px = 24_000_000;
        let plain = export_request(ExportPhoto {
            pixels: Some(px),
            recipes: 1,
            ai_denoise: ExportDenoise::None,
            super_resolution: false,
        });
        assert_eq!(plain.class, Class::Export);
        assert_eq!(plain.need, EXPORT_PHOTO_BYTES + px * EXPORT_BYTES_PER_PIXEL);
        assert_eq!(plain.pixels, px);
        let two = export_request(ExportPhoto {
            recipes: 2,
            ..ExportPhoto {
                pixels: Some(px),
                recipes: 1,
                ai_denoise: ExportDenoise::None,
                super_resolution: true,
            }
        });
        assert_eq!(
            two.need,
            EXPORT_PHOTO_BYTES
                + px * (EXPORT_BYTES_PER_PIXEL
                    + EXPORT_RECIPE_BYTES_PER_PIXEL
                    + SUPER_RESOLUTION_BYTES_PER_PIXEL)
        );
        assert_ne!(two.label, plain.label);
        let unknown = export_request(ExportPhoto {
            pixels: None,
            recipes: 1,
            ai_denoise: ExportDenoise::None,
            super_resolution: false,
        });
        assert_eq!(unknown.need, EXPORT_UNKNOWN_BYTES);
        assert_eq!(unknown.pixels, 0);
        // AI Denoise's first run is a fixed amount, corrected as it is; once
        // its network ran, the per-pixel part (and the estimate scales again).
        let denoise = |ai_denoise| {
            export_request(ExportPhoto {
                pixels: Some(px),
                recipes: 1,
                ai_denoise,
                super_resolution: false,
            })
        };
        let first = denoise(ExportDenoise::Full { warm: false });
        assert_eq!(
            first.need,
            EXPORT_PHOTO_BYTES
                + px * (EXPORT_BYTES_PER_PIXEL + AI_DENOISE_BYTES_PER_PIXEL)
                + AI_DENOISE_FIRST_RUN_FULL_BYTES
        );
        assert_eq!(first.pixels, 0);
        assert_eq!(
            denoise(ExportDenoise::Fast { warm: false }).need,
            EXPORT_PHOTO_BYTES
                + px * (EXPORT_BYTES_PER_PIXEL + AI_DENOISE_BYTES_PER_PIXEL)
                + AI_DENOISE_FIRST_RUN_FAST_BYTES
        );
        let warm = denoise(ExportDenoise::Full { warm: true });
        assert_eq!(
            warm.need,
            EXPORT_PHOTO_BYTES + px * (EXPORT_BYTES_PER_PIXEL + AI_DENOISE_BYTES_PER_PIXEL)
        );
        assert_eq!(warm.pixels, px);
        assert_ne!(warm.label, first.label);
        let hold = hold_ai_denoise_decode(px, Network::Full, true);
        assert_eq!(
            hold.estimate(),
            px * (AI_DENOISE_BYTES_PER_PIXEL + AI_DENOISE_DECODE_BYTES_PER_PIXEL)
        );
        assert_eq!(hold.class(), Class::Visible);
        drop(hold);
        let cold = hold_ai_denoise_decode(px, Network::Fast, false);
        assert_eq!(
            cold.estimate(),
            AI_DENOISE_FIRST_RUN_FAST_BYTES
                + px * (AI_DENOISE_BYTES_PER_PIXEL + AI_DENOISE_DECODE_BYTES_PER_PIXEL)
        );
    }

    /// WINMEM1C: off macOS the X-Trans network counts a figure of its own
    /// (a 24 MP RAF grew the app by at most 1.17 GB per run, its 40 bytes
    /// per pixel and 0.23 GB), every run, instead of the recipe's quality
    /// (2.4 or 3.9 GB); macOS keeps counting the recipe's quality.
    #[test]
    fn the_xtrans_network_counts_its_own_figure() {
        let px = 23_600_000;
        for fast in [false, true] {
            assert_eq!(Network::of_on(false, true, fast), Network::XTrans);
            let quality = if fast { Network::Fast } else { Network::Full };
            assert_eq!(Network::of_on(true, true, fast), quality, "macOS unchanged");
            assert_eq!(Network::of_on(false, false, fast), quality);
        }
        assert!(!keeps_first_run(false, Network::XTrans));
        let per_run = AI_DENOISE_EVERY_RUN_XTRANS_BYTES
            + px * (AI_DENOISE_BYTES_PER_PIXEL + AI_DENOISE_DECODE_BYTES_PER_PIXEL);
        // Cold or warm: the same every run.
        for warm in [false, true] {
            assert_eq!(ai_denoise_decode_bytes(px, Network::XTrans, warm), per_run);
        }
        assert!(per_run < 1_400 * MB, "{} MB", per_run / MB);
        assert!(per_run > 1_171 * MB, "above the largest measured run");
        assert!(ai_denoise_decode_bytes(px, Network::Fast, false) > 2_000 * MB);

        // An export photo: no first run, so no request without it either.
        let photo = ExportPhoto {
            pixels: Some(px),
            recipes: 1,
            ai_denoise: ExportDenoise::XTrans,
            super_resolution: false,
        };
        let (request, without_first_run) = export_requests(photo);
        assert_eq!(
            request.need,
            EXPORT_PHOTO_BYTES
                + AI_DENOISE_EVERY_RUN_XTRANS_BYTES
                + px * (EXPORT_BYTES_PER_PIXEL + AI_DENOISE_BYTES_PER_PIXEL)
        );
        assert!(without_first_run.is_none());
        assert_eq!(request.pixels, px);

        // Its network found by its denoiser's identity.
        use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser};
        struct Named(&'static str);
        impl MosaicDenoiser for Named {
            fn result_identity(&self) -> String {
                format!("{} cpu", self.0)
            }

            fn denoise(
                &self,
                m: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(m.to_vec())
            }
        }
        let xtrans = MosaicDenoise::new(Arc::new(Named(rawtonic_denoise::XTRANS_MODEL_ID)), 1.0);
        let bayer = MosaicDenoise::new(Arc::new(Named("rawtonic-fast-denoise-l48-v1")), 1.0);
        let expected = if cfg!(target_os = "macos") {
            Network::Fast
        } else {
            Network::XTrans
        };
        assert_eq!(Network::of_denoise(&xtrans, true), expected);
        assert_eq!(Network::of_denoise(&bayer, true), Network::Fast);

        // A run with nothing of a first run holds nothing more when its
        // network runs.
        let _alone = crate::state::lock::lock_recover(&FIRST_RUN_TEST_LOCK);
        let first_runs = || {
            BROKER
                .held()
                .iter()
                .filter(|h| {
                    [
                        0,
                        AI_DENOISE_FIRST_RUN_FULL_BYTES,
                        AI_DENOISE_FIRST_RUN_FAST_BYTES,
                    ]
                    .contains(&h.estimate)
                })
                .count()
        };
        let counting =
            counting_ai_denoise_keeping(xtrans, Network::XTrans, Class::Export, false, false);
        let before = first_runs();
        (counting.progress.as_ref().unwrap())(1, 10);
        assert_eq!(first_runs(), before);
    }

    /// WINMEM1C: a later Fast run off macOS counts what it takes again
    /// (1.10–1.14 GB measured for a 24.3 MP NEF in Develop against the 0.97
    /// GB of its per-pixel parts); its first run stays as it was, and macOS
    /// is unchanged.
    #[test]
    fn a_later_fast_run_counts_what_it_takes_again() {
        let px = 24_300_000;
        let per_pixel = px * (AI_DENOISE_BYTES_PER_PIXEL + AI_DENOISE_DECODE_BYTES_PER_PIXEL);
        let warm = ai_denoise_decode_bytes(px, Network::Fast, true);
        let cold = ai_denoise_decode_bytes(px, Network::Fast, false);
        assert_eq!(cold, AI_DENOISE_FIRST_RUN_FAST_BYTES + per_pixel);
        if cfg!(target_os = "macos") {
            assert_eq!(warm, per_pixel);
        } else {
            assert_eq!(warm, per_pixel + 200 * MB);
            assert!(warm >= 1_139 * MB, "covers the largest measured later run");
            let photo = |warm| ExportPhoto {
                pixels: Some(px),
                recipes: 1,
                ai_denoise: ExportDenoise::Fast { warm },
                super_resolution: false,
            };
            assert_eq!(
                export_request(photo(true)).need,
                EXPORT_PHOTO_BYTES
                    + 200 * MB
                    + px * (EXPORT_BYTES_PER_PIXEL + AI_DENOISE_BYTES_PER_PIXEL)
            );
        }
        // Full keeps nothing more for a later run (macOS) or is never warm.
        assert_eq!(ai_denoise_decode_bytes(px, Network::Full, true), per_pixel);
    }

    #[test]
    fn full_cuda_has_a_smaller_run_plan() {
        let pixels = 24_300_000;
        let cuda = ai_denoise_decode_bytes(pixels, Network::FullCuda, false);
        assert_eq!(cuda, 1_172 * MB);
        assert_eq!(
            cuda,
            ai_denoise_decode_bytes(pixels, Network::FullCuda, true)
        );
        assert!(cuda < ai_denoise_decode_bytes(pixels, Network::Full, false));
        let photo = ExportPhoto {
            pixels: Some(pixels),
            recipes: 1,
            ai_denoise: ExportDenoise::FullCuda,
            super_resolution: false,
        };
        let (request, without_first_run) = export_requests(photo);
        assert!(without_first_run.is_none());
        assert_eq!(
            request.need,
            EXPORT_PHOTO_BYTES
                + pixels * (AI_DENOISE_BYTES_PER_PIXEL + EXPORT_BYTES_PER_PIXEL)
                + 200 * MB
        );
    }

    /// WINMEM1C: the X-Trans network's load is reserved like the others'
    /// (642 MB measured with CUDA, 137 MB on the CPU); none on macOS.
    #[test]
    fn the_xtrans_load_is_reserved() {
        // WINMEM1C load probe with a saved provider verdict.
        assert!(denoise_load_bytes(DenoiseLoad::XTrans, false, true) >= 137 * MB);
        assert!(denoise_load_bytes(DenoiseLoad::XTrans, false, false) >= 642 * MB);
        assert_eq!(
            denoise_load_bytes(DenoiseLoad::XTrans, false, true),
            150 * MB
        );
        assert_eq!(
            denoise_load_bytes(DenoiseLoad::XTrans, false, false),
            750 * MB
        );
        assert_eq!(denoise_load_bytes(DenoiseLoad::XTrans, true, false), 0);
    }

    /// WINMEM1C: an idle GPU check of an AI Denoise network waits for its
    /// measured memory as work nobody asked for.
    #[test]
    fn an_idle_denoise_check_waits_for_its_memory() {
        let files = [
            (rawtonic_denoise::ONNX_MODEL, FULL_DENOISE_CHECK_BYTES),
            (rawtonic_denoise::FAST_ONNX_MODEL, FAST_DENOISE_CHECK_BYTES),
            (
                rawtonic_denoise::XTRANS_ONNX_MODEL,
                XTRANS_DENOISE_CHECK_BYTES,
            ),
        ];
        use rawtonic_onnx::ModelKind;
        let mut labels = std::collections::HashSet::new();
        for (file, bytes) in files {
            let request = check_memory(ModelKind::Denoise, file, Class::Speculative, false);
            assert_eq!(request.need, bytes);
            assert!(labels.insert(request.label), "shared label for {file}");
            assert_eq!(request.class, Class::Speculative);
            assert!(request.fits_only && request.exclusive);
            assert_eq!(request.reserve, 0, "a click stops the check: no reserve");
            let mac = check_memory(ModelKind::Denoise, file, Class::Speculative, true);
            assert!(!mac.fits_only && !mac.exclusive);
        }
        for kind in ModelKind::ALL {
            if kind != ModelKind::Denoise {
                let idle = check_memory(kind, "", Class::Speculative, false);
                assert!(labels.insert(idle.label), "shared label for {kind:?}");
                for class in [Class::Speculative, Class::Asked] {
                    let request = check_memory(kind, "", class, false);
                    assert_eq!(request.need, UNMEASURED_GPU_CHECK_BYTES);
                    assert!(!request.fits_only && !request.exclusive);
                }
            }
        }
        // Each figure covers what its check was measured to take.
        const { assert!(FAST_DENOISE_CHECK_BYTES > 700 * MB) };
        const { assert!(XTRANS_DENOISE_CHECK_BYTES > 796 * MB) };
        const { assert!(FULL_DENOISE_CHECK_BYTES > 3_760 * MB) };
    }

    /// G74/MEMUNL2: photos of an export run share a first run's reservation
    /// by the network's identity (model and backend), as the decoded-image
    /// cache keys it, not by the denoiser's address: an unload and a reload
    /// of the same model mid-run gives it another address and the same
    /// identity, and an address freed by an unload can be taken by another
    /// model.
    #[test]
    fn photos_share_a_first_run_by_the_networks_identity_not_its_address() {
        use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser};
        struct Network(&'static str);
        impl MosaicDenoiser for Network {
            fn result_identity(&self) -> String {
                self.0.into()
            }

            fn denoise(
                &self,
                mosaic: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(mosaic.to_vec())
            }
        }
        let load = |identity: &'static str| {
            MosaicDenoise::new(Arc::new(Network(identity)) as Arc<dyn MosaicDenoiser>, 1.0)
        };
        let (before, reloaded, other) =
            (load("full coreml"), load("full coreml"), load("fast onnx"));
        assert_ne!(
            Arc::as_ptr(&before.denoiser).cast::<()>(),
            Arc::as_ptr(&reloaded.denoiser).cast::<()>(),
            "a reload is another instance"
        );
        assert_eq!(
            network_identity(Some(&before)),
            network_identity(Some(&reloaded)),
            "the same model is the same network"
        );
        assert_ne!(
            network_identity(Some(&before)),
            network_identity(Some(&other))
        );
        assert_eq!(network_identity(None), "");
    }

    /// The tests that count first-run holds of the shared broker by their
    /// figure take turns.
    static FIRST_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A denoiser counts as run only once its network reported progress; a
    /// decode that found its result cached leaves the first run out of later
    /// estimates, and when the network then runs its first run is held until
    /// the decode ends (G74/MEMNR2 review r1/r2); earlier progress reports
    /// still arrive.
    #[test]
    fn ai_denoise_counts_its_first_run_when_its_network_runs() {
        use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser};
        let _alone = crate::state::lock::lock_recover(&FIRST_RUN_TEST_LOCK);
        struct Network;
        impl MosaicDenoiser for Network {
            fn result_identity(&self) -> String {
                "network".into()
            }

            fn denoise(
                &self,
                mosaic: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(mosaic.to_vec())
            }
        }
        let first_runs = || {
            BROKER
                .held()
                .iter()
                .filter(|h| h.estimate == AI_DENOISE_FIRST_RUN_FULL_BYTES)
                .count()
        };
        let network: Arc<dyn MosaicDenoiser> = Arc::new(Network);
        let told = Arc::new(AtomicU64::new(0));
        let told_now = told.clone();
        let denoise =
            MosaicDenoise::new(network.clone(), 1.0).with_progress(Arc::new(move |done, _| {
                told_now.store(done as u64, Ordering::SeqCst);
            }));
        // As Develop's decode counts it: the first run is left out of its
        // estimate once the denoiser was seen. A network that keeps its
        // first run's working memory (Core ML's Full on macOS; elsewhere
        // `a_full_onnx_run_counts_its_first_run_every_time`).
        let count = |denoise: &MosaicDenoise| {
            counting_ai_denoise_keeping(
                denoise.clone(),
                super::Network::Full,
                Class::Export,
                !ai_denoise_warm(denoise),
                true,
            )
        };
        assert!(!ai_denoise_warm(&denoise));
        // Cancelled before it ran: nothing seen.
        drop(count(&denoise));
        assert!(!ai_denoise_warm(&denoise));
        // A development that found its result cached: it ran the denoiser,
        // which reported no progress (its result came from its own cache).
        // The development sets `applied` itself (`mosaic_denoise::apply`),
        // so the decode is what this drives, not the flag (review r3).
        let cached = count(&denoise);
        crate::image_loader::develop_with_denoise(&cached);
        assert!(cached.was_applied());
        drop(cached);
        assert!(
            ai_denoise_warm(&denoise),
            "Develop leaves its first run out now"
        );
        assert!(
            !ai_denoise_ran(&denoise),
            "an export still counts it (MEMNR3)"
        );
        // The next decode's network runs: its first run is held meanwhile.
        let before = first_runs();
        let fresh = MosaicDenoise::new(network.clone(), 1.0);
        let counting_fresh = count(&fresh);
        (counting_fresh.progress.as_ref().unwrap())(1, 10);
        assert_eq!(first_runs(), before + 1);
        drop(counting_fresh);
        assert_eq!(first_runs(), before);
        assert!(ai_denoise_warm(&denoise));
        assert!(ai_denoise_ran(&denoise));
        // Once run, a cache hit after it holds nothing, nor does a decode
        // whose estimate left the first run out.
        let left_out = counting_ai_denoise_keeping(
            denoise.clone(),
            super::Network::Full,
            Class::Export,
            false,
            true,
        );
        (left_out.progress.as_ref().unwrap())(1, 10);
        assert_eq!(first_runs(), before);
        drop(left_out);
        let counting = count(&denoise);
        (counting.progress.as_ref().unwrap())(3, 10);
        assert_eq!(told.load(Ordering::SeqCst), 3);
        assert_eq!(first_runs(), before);
        drop(counting);
        // Another instance is not warm; a dropped one leaves no entry.
        let other: Arc<dyn MosaicDenoiser> = Arc::new(Network);
        let other_denoise = MosaicDenoise::new(other.clone(), 1.0);
        let counting = count(&other_denoise);
        assert!(!ai_denoise_warm(&other_denoise));
        (counting.progress.as_ref().unwrap())(1, 1);
        assert!(ai_denoise_warm(&other_denoise));
        assert_eq!(first_runs(), before, "its estimate counted the first run");
        drop((counting, other_denoise));
        let weak = Arc::downgrade(&other);
        drop(other);
        assert_eq!(weak.strong_count(), 0);
        // Pruned at the next look-up.
        assert!(ai_denoise_warm(&denoise));
        assert!(
            !crate::state::lock::lock_recover(&SEEN_DENOISERS)
                .iter()
                .any(|(w, _)| std::ptr::addr_eq(w.as_ptr(), weak.as_ptr()))
        );
    }

    /// WINMEM1X: off macOS Full is MatchFilter on ONNX Runtime, which takes
    /// its first run's working memory again for every run (a second 24 MP
    /// run grew the app by 3.75–4.04 GB, its estimate left 3 GB of it out).
    /// Such a network never counts as run or cached: every decode and
    /// export photo counts the first run in its estimate.
    #[test]
    fn a_full_onnx_run_counts_its_first_run_every_time() {
        use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser};
        let _alone = crate::state::lock::lock_recover(&FIRST_RUN_TEST_LOCK);
        assert!(
            keeps_first_run(true, Network::Full),
            "Core ML's Full on macOS"
        );
        assert!(keeps_first_run(true, Network::Fast));
        assert!(keeps_first_run(false, Network::Fast), "Fast");
        assert!(
            !keeps_first_run(false, Network::Full),
            "MatchFilter on ONNX"
        );
        assert_eq!(
            keeps_first_run(cfg!(target_os = "macos"), Network::Full),
            cfg!(target_os = "macos")
        );

        struct OnnxFull;
        impl MosaicDenoiser for OnnxFull {
            fn result_identity(&self) -> String {
                "onnx full".into()
            }

            fn denoise(
                &self,
                mosaic: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(mosaic.to_vec())
            }
        }
        let network: Arc<dyn MosaicDenoiser> = Arc::new(OnnxFull);
        let denoise = MosaicDenoise::new(network.clone(), 1.0);
        let first_runs = || {
            BROKER
                .held()
                .iter()
                .filter(|h| h.estimate == AI_DENOISE_FIRST_RUN_FULL_BYTES)
                .count()
        };
        let count = |denoise: &MosaicDenoise| {
            counting_ai_denoise_keeping(
                denoise.clone(),
                Network::Full,
                Class::Export,
                !ai_denoise_warm(denoise),
                false,
            )
        };
        // Its network runs twice: it never counts as run, so the second
        // decode's estimate counts the first run again (and holds nothing
        // more itself).
        for _ in 0..2 {
            let before = first_runs();
            let counting = count(&denoise);
            (counting.progress.as_ref().unwrap())(1, 10);
            assert_eq!(first_runs(), before, "its estimate counted it");
            drop(counting);
            assert!(!ai_denoise_warm(&denoise));
            assert!(!ai_denoise_ran(&denoise));
            assert!(!denoiser_ran(&network));
        }
        // A cache hit does not let the next estimate leave it out either
        // (review r1): a later cache miss's run is counted before its
        // network starts, not only once its first tile reports.
        let cached = count(&denoise);
        crate::image_loader::develop_with_denoise(&cached);
        assert!(cached.was_applied());
        drop(cached);
        assert!(!ai_denoise_warm(&denoise));
        for _ in 0..2 {
            let before = first_runs();
            let counting = count(&MosaicDenoise::new(network.clone(), 1.0));
            (counting.progress.as_ref().unwrap())(1, 10);
            assert_eq!(first_runs(), before, "its estimate counted it");
            drop(counting);
            assert!(!ai_denoise_warm(&denoise));
            assert!(!ai_denoise_ran(&denoise), "an export counts it too");
        }
    }

    /// G74/MEMNR3: after a cache hit (the network not run yet) an export's
    /// photos still count AI Denoise's first run, once for the run's photos
    /// in flight, so when a later photo misses the cache further photos do
    /// not start beside its network without room for it. The run's only
    /// photo in flight whose sole shortfall is the first run starts at once
    /// (a cached batch after a restart does not wait `EXPORT_ALONE_WAIT`
    /// per photo), and its decode holds the first run if the network runs.
    /// Once the network has run, waiting photos take the estimate without it.
    #[test]
    fn a_cached_ai_denoise_keeps_its_first_run_for_further_photos() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let photo = ExportPhoto {
            pixels: Some(24_000_000),
            recipes: 1,
            // Seen only cached: the network has not run.
            ai_denoise: ExportDenoise::Full { warm: false },
            super_resolution: false,
        };
        let (cold, warm) = export_requests(photo);
        let warm = warm.expect("a request without the first run");
        assert_eq!(cold.need - warm.need, AI_DENOISE_FIRST_RUN_FULL_BYTES);
        assert!(warm.need < 2_000 * MB);
        // The rooms below in MB, from the platform's first run (WINMEM1:
        // 7.5 GB on macOS, 3 GB elsewhere) and the photo without it.
        let (first_mb, warm_mb) = (AI_DENOISE_FIRST_RUN_FULL_BYTES / MB, warm.need / MB);
        // Free beside the floor: room for a photo without the first run
        // (≈ 1.6 GB at 24 MP), two of them side by side, not one with it.
        let free_mb = warm_mb + (first_mb + warm_mb) / 2;
        assert!(cold.need > free_mb * MB && warm.need * 2 < free_mb * MB);
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(free_mb)));
        assert_eq!(
            export_requests(ExportPhoto {
                ai_denoise: ExportDenoise::Full { warm: true },
                ..photo
            })
            .1,
            None
        );
        static RAN: AtomicBool = AtomicBool::new(false);
        let ran = &RAN;
        fn ran_now() -> bool {
            RAN.load(Ordering::SeqCst)
        }
        let run = Arc::new(ExportRun::default());
        let admit_for = move |run: &Arc<ExportRun>, network: usize| {
            admit_export_photo_with(
                broker,
                &room_of(room),
                Duration::from_millis(5),
                TEST_WAITS,
                run,
                cold,
                Some(WithoutFirstRun {
                    request: warm,
                    network: network.to_string(),
                    ran: &ran_now,
                }),
                || false,
            )
        };
        let admit = move |run: &Arc<ExportRun>| admit_for(run, 1);
        let spawn = |run: &Arc<ExportRun>| {
            let run = Arc::clone(run);
            std::thread::spawn(move || admit(&run))
        };
        let estimates = || {
            let mut all: Vec<u64> = broker.held().iter().map(|h| h.estimate).collect();
            all.sort_unstable();
            all
        };

        // Alone and short of the first run only: at once, without it.
        let started = Instant::now();
        let first = admit(&run).expect("alone, it starts");
        assert!(started.elapsed() < TEST_WAITS.other, "no alone wait");
        assert!(!first.first_run_counted());
        assert_eq!(estimates(), [warm.need]);

        // Two further photos (a later one misses the cache, its network
        // runs) do not start beside it, past the alone wait, nor while its
        // first run is not counted even with room for them (review r1).
        let (second, third) = (spawn(&run), spawn(&run));
        std::thread::sleep(TEST_WAITS.other * 4);
        assert_eq!(running(&run), 1, "they wait");
        ran.store(true, Ordering::SeqCst);
        std::thread::sleep(TEST_WAITS.other * 2);
        assert_eq!(running(&run), 1, "the first's first run is not counted");
        // It ends; the network ran: both take the estimate without the
        // first run and fit side by side.
        drop(first);
        let second = second.join().unwrap().expect("room without the first run");
        let third = third.join().unwrap().expect("room without the first run");
        assert!(second.first_run_counted() && third.first_run_counted());
        assert_eq!(running(&run), 2);
        assert_eq!(estimates(), [warm.need; 2]);
        drop((second, third));
        assert!(broker.held().is_empty());
        ran.store(false, Ordering::SeqCst);

        // With room for the first run and two and a half photos without it
        // (12 GB on macOS): the first photo reserves it beside its own
        // estimate; the next shares it and reserves only its own part; a
        // third waits for room.
        let first_run = AI_DENOISE_FIRST_RUN_FULL_BYTES;
        room.store(first_mb + warm_mb * 5 / 2, Ordering::SeqCst);
        let first = admit(&run).expect("room for it");
        assert!(first.first_run_counted());
        assert_eq!(estimates(), [warm.need, first_run]);
        let second = admit(&run).expect("shares the first run");
        assert!(second.first_run_counted());
        assert_eq!(estimates(), [warm.need, warm.need, first_run]);
        let third = spawn(&run);
        std::thread::sleep(TEST_WAITS.other * 3);
        assert_eq!(running(&run), 2, "no room for a third");
        // The first ends: its own part goes, the first run stays while the
        // second runs, and the third fits beside them.
        drop(first);
        let third = third.join().unwrap().expect("its own part fits");
        assert_eq!(estimates(), [warm.need, warm.need, first_run]);
        drop((second, third));
        assert!(broker.held().is_empty(), "released with the last of them");

        // One first run per network: another network's photo reserves its
        // own (here it waits for room beside the first), and a photo of the
        // first network shares the first's even after the other's was made.
        let first = admit(&run).expect("room for it");
        let other = {
            let run = Arc::clone(&run);
            std::thread::spawn(move || admit_for(&run, 2))
        };
        std::thread::sleep(TEST_WAITS.other * 3);
        assert_eq!(running(&run), 1, "no room for a second first run");
        room.store(30_000, Ordering::SeqCst);
        let other = other.join().unwrap().expect("room now");
        assert_eq!(estimates(), [warm.need, warm.need, first_run, first_run]);
        let again = admit(&run).expect("shares the first network's");
        assert_eq!(
            estimates(),
            [warm.need, warm.need, warm.need, first_run, first_run]
        );
        drop((first, other, again));
        assert!(broker.held().is_empty());

        // Alone but short even without the first run: the alone wait, then
        // held with the whole estimate, carried for the others.
        room.store(1_000, Ordering::SeqCst);
        let started = Instant::now();
        let short = admit(&run).expect("alone, after its wait");
        assert!(started.elapsed() >= TEST_WAITS.other);
        assert!(short.first_run_counted());
        assert_eq!(estimates(), [warm.need, AI_DENOISE_FIRST_RUN_FULL_BYTES]);
        drop(short);
        assert!(broker.held().is_empty());
    }

    /// G74/AISUB1: a click comes before the next photo of an export. While
    /// it waits for its grant, a photo beside one in flight waits, and so
    /// does the photo that is alone once the last in flight ended, however
    /// long it waited before (the click needs that photo's memory); while a
    /// run asked for waits for its turn or runs where masking computations
    /// and exports take turns, the photo waits without reserving anything.
    /// The photos already admitted are not stopped.
    ///
    /// The turn is the process-wide one (`memory_turns`), taken by a real
    /// asked run, not an answer the test gives (G74/MEMNR2 review r3).
    #[test]
    fn a_click_comes_before_the_next_photo_of_an_export() {
        let _turns = crate::state::lock::lock_recover(&TURNS_TEST_LOCK);
        rawtonic_gpu::memory_turns::enable();
        // Whether a run the photographer asked for comes first: the check
        // the export itself asks (`admit_export_photo`), not a test's.
        use rawtonic_gpu::memory_turns::asked_run_comes_first;
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        // Long waits: these steps must not depend on timing.
        let patient = AloneWaits {
            asked: Duration::from_secs(600),
            asked_room: Duration::from_secs(600),
            other: Duration::from_secs(600),
        };
        // Admits a photo, giving up after `polls` attempts.
        let admit = |asked_turn: &dyn Fn() -> bool, polls: usize| {
            let tried = std::cell::Cell::new(0);
            admit_export_photo_with_subject(
                broker,
                &read,
                Duration::ZERO,
                patient,
                asked_turn,
                &|| false,
                &run,
                photo,
                None,
                None,
                || {
                    tried.set(tried.get() + 1);
                    tried.get() > polls
                },
            )
        };
        let first = admit(&asked_run_comes_first, 1).expect("room");
        // The click asks now and waits for its grant.
        let click = broker.waiting_asked();
        assert!(
            admit(&asked_run_comes_first, 20).is_none(),
            "the click comes first"
        );
        assert_eq!(running(&run), 1);
        assert_eq!(broker.held().len(), 1, "the waiting photo holds nothing");
        // The photo in flight ends: the next photo, alone now, still waits.
        drop(first);
        assert!(
            admit(&asked_run_comes_first, 20).is_none(),
            "the click comes first"
        );
        assert!(broker.held().is_empty());
        // The click was granted and runs: the run the photographer asked
        // for holds its turn, so the photo waits for it.
        drop(click);
        let asked = rawtonic_gpu::memory_turns::ai_run(rawtonic_gpu::memory_turns::AiRun::Asked);
        assert!(
            admit(&asked_run_comes_first, 20).is_none(),
            "the click's run comes first"
        );
        assert!(broker.held().is_empty());
        drop(asked);
        let next = admit(&asked_run_comes_first, 1).expect("the click is done");
        assert_eq!(running(&run), 1);
        drop(next);
        assert!(broker.held().is_empty());
    }

    /// G74/AILP1 should_fix (b): an export asked for while a model load
    /// nobody asked for is in progress (the build-ahead's low-peak graph
    /// load: its turn, `AiRun::Load`, and its speculative reservation, which
    /// cannot be cancelled) takes its turn without waiting for the load, and
    /// its photo is admitted beside the load's reservation when the room
    /// holds both; the load keeps both. A click still comes before the next
    /// photo. The turns are the process-wide ones the export takes.
    #[test]
    fn an_export_photo_does_not_wait_for_a_model_load_nobody_asked_for() {
        use rawtonic_gpu::memory_turns::{AiRun, ai_run, asked_run_comes_first, export};
        let _turns = crate::state::lock::lock_recover(&TURNS_TEST_LOCK);
        rawtonic_gpu::memory_turns::enable();
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let load_turn = ai_run(AiRun::Load);
        let load = broker
            .try_reserve(
                Request::new(
                    Class::Speculative,
                    "AI subject graph built ahead",
                    1_900 * MB,
                ),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room for the load");
        let (sender, exported) = std::sync::mpsc::channel();
        let export = std::thread::spawn(move || {
            let turn = export();
            sender.send(()).unwrap();
            turn
        });
        assert_eq!(
            exported.recv_timeout(Duration::from_secs(5)),
            Ok(()),
            "the export waits for a load nobody asked for"
        );
        let export_turn = export.join().unwrap();
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        let patient = AloneWaits {
            asked: Duration::from_secs(600),
            asked_room: Duration::from_secs(600),
            other: Duration::from_secs(600),
        };
        let first = admit_polls(
            broker,
            &read,
            patient,
            &asked_run_comes_first,
            &run,
            photo,
            1,
        )
        .expect("room beside the load");
        assert_eq!(broker.held().len(), 2, "the load keeps its reservation");
        drop(first);
        // A click still comes before the next photo.
        let asked = ai_run(AiRun::Asked);
        assert!(
            admit_polls(
                broker,
                &read,
                patient,
                &asked_run_comes_first,
                &run,
                photo,
                20
            )
            .is_none(),
            "the click's run comes first"
        );
        drop(asked);
        drop(load);
        drop(load_turn);
        drop(export_turn);
        assert!(broker.held().is_empty());
    }

    /// AILP1b review r1: where the room does not hold a photo beside a
    /// model load nobody asked for that the export passed (16 GB laptop,
    /// 1.9 GB load, a photo that does not fit beside it), the photo does
    /// not start alone without its grant while the load runs, however long
    /// it waited (the production fallback would start it after
    /// `EXPORT_ALONE_WAIT`); without the load it would. Once the load ended
    /// and gave its memory back, the photo gets its grant.
    #[test]
    fn an_export_photo_does_not_start_alone_beside_a_model_load() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(2_500)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        let load = broker
            .try_reserve(
                Request::new(
                    Class::Speculative,
                    "AI subject graph built ahead",
                    1_900 * MB,
                ),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room for the load");
        // The alone rule at once: only the load keeps the photo back.
        let at_once = AloneWaits {
            asked: Duration::ZERO,
            asked_room: Duration::ZERO,
            other: Duration::ZERO,
        };
        let loading = std::sync::atomic::AtomicBool::new(true);
        let admit = |polls: usize| {
            let tried = std::cell::Cell::new(0);
            admit_export_photo_with_subject(
                broker,
                &read,
                Duration::ZERO,
                at_once,
                &|| false,
                &|| loading.load(Ordering::SeqCst),
                &run,
                photo,
                None,
                None,
                || {
                    tried.set(tried.get() + 1);
                    tried.get() > polls
                },
            )
        };
        assert!(admit(50).is_none(), "the photo waits for the load");
        assert_eq!(running(&run), 0);
        assert_eq!(broker.held().len(), 1, "the waiting photo holds nothing");
        // The load ended and gave its memory back: granted, not alone.
        loading.store(false, Ordering::SeqCst);
        drop(load);
        let granted = admit(1).expect("room once the load ended");
        assert_eq!(broker.held().len(), 1, "the photo holds its grant");
        drop(granted);
        // Without a load the same shortage starts the photo alone (the
        // fallback this rule holds back).
        let held = broker
            .try_reserve(
                Request::new(Class::Speculative, "a decode", 1_900 * MB),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room");
        let alone = admit(1).expect("alone without a load");
        assert_eq!(running(&run), 1);
        drop(alone);
        drop(held);

        // AILP1b review r2: a photo whose AI Denoise network has not run
        // fits beside the load without its first run (400 of 600 MB), not
        // with it (1500 MB). It does not start at once without its first
        // run while the load runs; once the load ended, it gets its full
        // grant.
        let cold = Request::new(Class::Export, "export of a denoised photo", 1_500 * MB);
        let warm = Request::new(Class::Export, "export of a denoised photo", 400 * MB);
        let load = broker
            .try_reserve(
                Request::new(
                    Class::Speculative,
                    "AI subject graph built ahead",
                    1_900 * MB,
                ),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room for the load");
        loading.store(true, Ordering::SeqCst);
        let not_run = || false;
        let admit_denoised = |polls: usize| {
            let tried = std::cell::Cell::new(0);
            admit_export_photo_with_subject(
                broker,
                &read,
                Duration::ZERO,
                at_once,
                &|| false,
                &|| loading.load(Ordering::SeqCst),
                &run,
                cold,
                Some(WithoutFirstRun {
                    request: warm,
                    network: "denoise".to_string(),
                    ran: &not_run,
                }),
                None,
                || {
                    tried.set(tried.get() + 1);
                    tried.get() > polls
                },
            )
        };
        assert!(
            admit_denoised(50).is_none(),
            "no start without its first run beside the load"
        );
        assert_eq!(running(&run), 0);
        assert_eq!(broker.held().len(), 1, "the waiting photo holds nothing");
        loading.store(false, Ordering::SeqCst);
        drop(load);
        let full = admit_denoised(1).expect("room once the load ended");
        assert!(full.first_run_counted(), "its full grant");
        drop(full);
    }

    /// Loading Fast Denoise reserves what AIMEM9 measured of a cold setup:
    /// 750 MB where CUDA may be used, 150 MB on the CPU, nothing on macOS
    /// (AIMEM4: its session stayed inside the allowance).
    #[test]
    fn the_fast_denoise_load_reserves_by_provider() {
        let fast = DenoiseLoad::Fast;
        assert_eq!(denoise_load_bytes(fast, false, false), 750 * MB);
        assert_eq!(denoise_load_bytes(fast, false, true), 150 * MB);
        assert_eq!(denoise_load_bytes(fast, true, false), 0);
        assert_eq!(denoise_load_bytes(fast, true, true), 0);
    }

    /// WINMEM1: the Full network's load reserves its own measured figure
    /// per provider beside the Fast one's, none on macOS.
    #[test]
    fn the_full_denoise_load_reserves_by_provider() {
        let full = DenoiseLoad::Full;
        assert_eq!(denoise_load_bytes(full, false, false), 800 * MB);
        assert_eq!(denoise_load_bytes(full, false, true), 150 * MB);
        assert_eq!(denoise_load_bytes(full, true, false), 0);
        assert_eq!(denoise_load_bytes(full, true, true), 0);
        // GPUCHK1: a first load that also checks the GPU reserves the check.
        let checked = DenoiseLoad::FullChecked;
        assert_eq!(denoise_load_bytes(checked, false, false), 4_600 * MB);
        assert_eq!(denoise_load_bytes(checked, true, false), 0);
    }

    /// AILP1b review r2 should_fix: the export processor's memory, held at a
    /// session's first export while the processor is made, does not start
    /// without its grant beside a model load nobody asked for that the
    /// export passed (the process-wide turn, `AiRun::Load`): where the room
    /// does not hold it beside the load, it waits; once the room holds it
    /// (the load gave memory back) it is granted while the load still runs,
    /// so it never waits for the load itself; after the load it is held at
    /// once as before, and so it is without a load. A cancelled export stops
    /// waiting.
    #[test]
    fn the_export_processor_does_not_start_beside_a_model_load_without_its_grant() {
        use rawtonic_gpu::memory_turns::{AiRun, ai_run, model_load_in_progress};
        let _turns = crate::state::lock::lock_recover(&TURNS_TEST_LOCK);
        rawtonic_gpu::memory_turns::enable();
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(2_500)));
        let read = room_of(room);
        let reserve_load = || {
            broker
                .try_reserve(
                    Request::new(
                        Class::Speculative,
                        "AI subject graph built ahead",
                        2_300 * MB,
                    ),
                    &read,
                    false,
                    Duration::ZERO,
                    None,
                )
                .expect("room for the load")
        };
        let hold = |polls: usize| {
            let tried = std::cell::Cell::new(0);
            hold_export_processor_with(
                broker,
                &read,
                Duration::ZERO,
                &model_load_in_progress,
                || {
                    tried.set(tried.get() + 1);
                    tried.get() > polls
                },
            )
        };
        let load_turn = ai_run(AiRun::Load);
        let load = reserve_load();
        assert!(hold(50).is_none(), "no processor beside the load");
        assert_eq!(
            broker.held().len(),
            1,
            "the waiting processor holds nothing"
        );
        // The load gave memory back while it still runs: granted, not
        // waiting for its end.
        drop(load);
        let granted = hold(1).expect("room beside the running load");
        assert_eq!(broker.held().len(), 1);
        drop(granted);
        // The load ended: held at once, whatever the room.
        let load = reserve_load();
        drop(load_turn);
        let held = hold(0).expect("held after the load");
        assert_eq!(broker.held().len(), 2);
        drop(held);
        drop(load);
        assert!(broker.held().is_empty());
    }

    /// AILPB2 review r1 should_fix: a photo whose render takes the exports'
    /// processor slot before the run's prewarm does (the prewarm still
    /// waits for compiles) makes the processor the prewarm's way
    /// (`export_processing::make_export_processor`), not uncounted as the
    /// render made it lazily: beside a model load nobody asked for that the
    /// export passed (the process-wide turn, `AiRun::Load`), it waits for
    /// the processor's grant with the slot taken; once the room holds it,
    /// it makes it, and the prewarm coming after finds it made and holds
    /// nothing. Another photo meanwhile does not wait for the slot (its
    /// render does). After the load a photo makes it at once, as before.
    #[test]
    fn a_photo_before_the_prewarm_makes_the_export_processor_only_with_its_grant() {
        use crate::export_processing::{ProcessorMaker, make_with_memory};
        use crate::gpu_processing::ProcessorSlot;
        use rawtonic_gpu::memory_turns::{AiRun, ai_run, model_load_in_progress};
        use std::sync::atomic::AtomicUsize;
        let _turns = crate::state::lock::lock_recover(&TURNS_TEST_LOCK);
        rawtonic_gpu::memory_turns::enable();
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(2_500)));
        let read = room_of(room);
        let reserve_load = || {
            broker
                .try_reserve(
                    Request::new(
                        Class::Speculative,
                        "AI subject graph built ahead",
                        2_300 * MB,
                    ),
                    &read,
                    false,
                    Duration::ZERO,
                    None,
                )
                .expect("room for the load")
        };
        let slot = ProcessorSlot::background(None::<&str>);
        // Made only with the processor's memory held (what comes first in
        // making it, the wait for running compiles, comes after the wait
        // for memory).
        let made = AtomicUsize::new(0);
        let made_with_memory = AtomicUsize::new(0);
        let make =
            || {
                made.fetch_add(1, Ordering::SeqCst);
                if broker.held().iter().any(|held| {
                    held.class == Class::Export && held.estimate == EXPORT_PROCESSOR_BYTES
                }) {
                    made_with_memory.fetch_add(1, Ordering::SeqCst);
                }
                Some("export processor")
            };
        // The photo's grant, asked again every millisecond while the load
        // runs; each ask counted.
        let photo_asks = AtomicUsize::new(0);
        let photo_hold = || {
            hold_export_processor_with(
                broker,
                &read,
                Duration::from_millis(1),
                &model_load_in_progress,
                || {
                    photo_asks.fetch_add(1, Ordering::SeqCst);
                    false
                },
            )
        };
        let prewarm_asked = AtomicBool::new(false);
        let other_asked = AtomicBool::new(false);
        let (returned, other_returned) = std::sync::mpsc::channel();
        let load_turn = ai_run(AiRun::Load);
        let load = reserve_load();
        std::thread::scope(|s| {
            let photo =
                s.spawn(|| make_with_memory(&slot, ProcessorMaker::Photo, photo_hold, make));
            // Until the photo waits for its grant (or made the processor).
            let start = Instant::now();
            while photo_asks.load(Ordering::SeqCst) < 5
                && made.load(Ordering::SeqCst) == 0
                && start.elapsed() < Duration::from_secs(10)
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(
                made.load(Ordering::SeqCst),
                0,
                "no processor beside the load"
            );
            assert_eq!(
                broker.held().len(),
                1,
                "the waiting processor holds nothing"
            );
            // Another photo goes on at once: the slot is taken.
            s.spawn(|| {
                make_with_memory(
                    &slot,
                    ProcessorMaker::Photo,
                    || {
                        other_asked.store(true, Ordering::SeqCst);
                        Some(())
                    },
                    make,
                );
                let _ = returned.send(());
            });
            assert!(
                other_returned.recv_timeout(Duration::from_secs(10)).is_ok(),
                "another photo does not wait for the slot"
            );
            assert!(!other_asked.load(Ordering::SeqCst));
            assert_eq!(made.load(Ordering::SeqCst), 0);
            let prewarm = s.spawn(|| {
                make_with_memory(
                    &slot,
                    ProcessorMaker::Prewarm,
                    || {
                        prewarm_asked.store(true, Ordering::SeqCst);
                        Some(())
                    },
                    make,
                )
            });
            // The load gave memory back while it still runs: granted.
            drop(load);
            photo.join().unwrap();
            prewarm.join().unwrap();
        });
        assert_eq!(made.load(Ordering::SeqCst), 1, "made once, by the photo");
        assert!(
            !prewarm_asked.load(Ordering::SeqCst),
            "the prewarm found it made"
        );
        assert!(broker.held().is_empty(), "held only while it was made");
        // The load ended: a photo makes it at once, whatever the room.
        *slot.lock().unwrap() = None;
        let load = reserve_load();
        drop(load_turn);
        let asked = photo_asks.load(Ordering::SeqCst);
        make_with_memory(&slot, ProcessorMaker::Photo, photo_hold, make);
        assert_eq!(made.load(Ordering::SeqCst), 2);
        assert_eq!(made_with_memory.load(Ordering::SeqCst), 2);
        assert_eq!(photo_asks.load(Ordering::SeqCst), asked, "no wait");
        drop(load);
        assert!(broker.held().is_empty());
    }

    /// Admits a photo of `run` on `broker` with `waits`, without pauses,
    /// giving up after `polls` attempts (G74/AISUB3 tests: the steps count
    /// attempts, not time).
    #[allow(clippy::too_many_arguments)]
    fn admit_polls(
        broker: &'static Broker,
        read: &dyn Fn() -> rawtonic_runtime::memory_budget::Reading,
        waits: AloneWaits,
        asked_turn: &dyn Fn() -> bool,
        run: &Arc<ExportRun>,
        photo: Request,
        polls: usize,
    ) -> Option<ExportAdmission> {
        let tried = std::cell::Cell::new(0);
        admit_export_photo_with_subject(
            broker,
            read,
            Duration::ZERO,
            waits,
            asked_turn,
            &|| false,
            run,
            photo,
            None,
            None,
            || {
                tried.set(tried.get() + 1);
                tried.get() > polls
            },
        )
    }

    /// The Subject click of G74/AISUB3's tests: one plan of `need` MB,
    /// started only when it fits.
    fn click_of(need: u64) -> Request {
        Request::new(Class::Asked, "AI subject click", need * MB)
            .exclusive()
            .only_when_it_fits()
    }

    /// G74/AISUB3 (AICPU3 paired1: the click waited for the whole batch): a
    /// click that waits for room and fits once the photos in flight ended
    /// keeps the next photo back also when that photo is alone, past
    /// `EXPORT_ALONE_WAIT` and while the memory those photos gave back is
    /// not in the reading yet; it then takes its grant and runs, and the
    /// photo starts after it.
    #[test]
    fn a_click_that_fits_once_the_photos_in_flight_ended_keeps_the_next_back() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        // Today's alone wait at once: only the new rule keeps a photo back.
        let waits = AloneWaits {
            asked: Duration::from_secs(600),
            asked_room: Duration::from_secs(600),
            other: Duration::ZERO,
        };
        let admit = |polls| admit_polls(broker, &read, waits, &|| false, &run, photo, polls);
        let first = admit(1).expect("room");
        // The click needs 3.5 GB, sees 3 GB beside the photo's 1 GB.
        let click = click_of(3_500);
        let waiting = broker.waiting_asked();
        let attempt = || {
            broker.try_reserve_waiting(click, &waiting, &read, false, Duration::from_secs(10), None)
        };
        assert!(matches!(attempt(), Err(Wait::Memory { .. })));
        assert!(broker.asked_short()[0].fitted);
        // One export worker: the next photo asks only once the photo in
        // flight ended, and the click asked again first, while the reading
        // did not show that photo's memory yet (review r1).
        drop(first);
        room.store(3_000, Ordering::SeqCst);
        assert!(matches!(attempt(), Err(Wait::Memory { .. })));
        let short = broker.asked_short()[0];
        assert!(!short.fits_without_exports() && short.fitted);
        assert!(
            admit(20).is_none(),
            "alone, but the click fits once that memory is back"
        );
        assert!(broker.held().is_empty(), "the waiting photo holds nothing");
        // It is back: the click takes its grant and runs.
        room.store(4_000, Ordering::SeqCst);
        let granted = attempt().expect("the click fits");
        drop(waiting);
        assert!(admit(20).is_none(), "the click runs");
        drop(granted);
        let next = admit(1).expect("the click is done");
        assert_eq!(running(&run), 1);
        drop(next);
        assert!(broker.held().is_empty());
    }

    /// G74/AISUB3, no deadlock: a click that does not fit even with no
    /// photo of the export running lets the export go on as before (the
    /// photo alone starts after `EXPORT_ALONE_WAIT`), and so does one seen
    /// to fit that still does not `EXPORT_WAITS_FOR_ASKED_ROOM` after the
    /// last photo in flight ended, for the rest of its wait.
    #[test]
    fn a_click_that_never_fits_beside_the_export_lets_it_go_on() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        let waits = |asked_room| AloneWaits {
            asked: Duration::from_secs(600),
            asked_room,
            other: Duration::ZERO,
        };
        let patient = waits(Duration::from_secs(600));
        let admit = |waits, polls| admit_polls(broker, &read, waits, &|| false, &run, photo, polls);
        // Needs 6 GB: 3 GB beside the photo, 4 GB without it.
        let first = admit(patient, 1).expect("room");
        let waiting = broker.waiting_asked();
        let attempt = |click, waiting: &rawtonic_runtime::memory_budget::AskedWaiting| {
            broker.try_reserve_waiting(click, waiting, &read, false, Duration::from_secs(10), None)
        };
        assert!(matches!(
            attempt(click_of(6_000), &waiting),
            Err(Wait::Memory { .. })
        ));
        assert!(!broker.asked_short()[0].fitted);
        assert!(admit(patient, 20).is_none(), "a photo is in flight");
        drop(first);
        assert!(matches!(
            attempt(click_of(6_000), &waiting),
            Err(Wait::Memory { .. })
        ));
        let alone = admit(patient, 20).expect("the export goes on as before");
        assert_eq!(running(&run), 1);
        drop(alone);
        drop(waiting);

        // Fits once the photo's memory is back, which does not come.
        let first = admit(patient, 1).expect("room");
        let waiting = broker.waiting_asked();
        assert!(matches!(
            attempt(click_of(3_500), &waiting),
            Err(Wait::Memory { .. })
        ));
        assert!(broker.asked_short()[0].fitted);
        assert!(admit(patient, 20).is_none(), "a photo is in flight");
        drop(first);
        room.store(3_000, Ordering::SeqCst);
        assert!(matches!(
            attempt(click_of(3_500), &waiting),
            Err(Wait::Memory { .. })
        ));
        let alone = admit(waits(Duration::ZERO), 20).expect("its wait for the room is over");
        drop(alone);
        // For the rest of this click's wait the export goes on as before.
        assert!(matches!(
            attempt(click_of(3_500), &waiting),
            Err(Wait::Memory { .. })
        ));
        let alone = admit(patient, 20).expect("the click did not fit without the export");
        // Another request asked meanwhile gets its own wait (review r1, r2):
        // a Sky click that fits once this photo ended keeps the next back.
        room.store(4_000, Ordering::SeqCst);
        let sky = Request::new(Class::Asked, "AI sky click", 3_800 * MB)
            .exclusive()
            .only_when_it_fits();
        let sky_waiting = broker.waiting_asked();
        assert!(matches!(
            attempt(sky, &sky_waiting),
            Err(Wait::Memory { .. })
        ));
        drop(alone);
        room.store(3_000, Ordering::SeqCst);
        assert!(matches!(
            attempt(sky, &sky_waiting),
            Err(Wait::Memory { .. })
        ));
        assert!(
            admit(patient, 20).is_none(),
            "the Sky click fits once that memory is back"
        );
        // The Sky click's grant does not give the first click a new wait
        // (review r2): once Sky is done the export goes on beside it.
        room.store(4_000, Ordering::SeqCst);
        let sky_granted = attempt(sky, &sky_waiting).expect("Sky fits");
        drop(sky_waiting);
        assert!(admit(patient, 20).is_none(), "the Sky click runs");
        drop(sky_granted);
        room.store(3_000, Ordering::SeqCst);
        assert!(matches!(
            attempt(click_of(3_500), &waiting),
            Err(Wait::Memory { .. })
        ));
        let alone = admit(patient, 20).expect("the first click used its wait");
        drop(alone);
        drop(waiting);
        assert!(broker.held().is_empty());
    }

    /// G74/AISUB3 with AISUB1's pending path (`AiRun::Pending`, review r1): a
    /// pending AI layer that holds a P1 grant and waits for its turn or
    /// runs keeps the next photo back without the photo reserving anything;
    /// once it ran and only holds its grant, the photo alone waits for it
    /// up to `waits.asked` from that grant and then starts beside it (no
    /// deadlock); after its release photos are granted as before.
    #[test]
    fn a_pending_layer_with_its_grant_keeps_the_next_photo_back_for_a_bound() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        let turn = AtomicBool::new(true);
        let asked_turn = || turn.load(Ordering::SeqCst);
        let waits = |asked| AloneWaits {
            asked,
            asked_room: Duration::ZERO,
            other: Duration::ZERO,
        };
        let admit = |asked, polls| {
            admit_polls(broker, &read, waits(asked), &asked_turn, &run, photo, polls)
        };
        let pending = broker
            .try_reserve(
                Request::new(Class::Asked, "AI subject (pending layer)", 2_000 * MB),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("room");
        // Waits for its turn or runs: the photo waits, whatever its bounds.
        assert!(admit(Duration::ZERO, 20).is_none());
        assert_eq!(broker.held().len(), 1, "the waiting photo holds nothing");
        // It ran and holds its grant for the answer's frame.
        turn.store(false, Ordering::SeqCst);
        assert!(
            admit(Duration::from_secs(600), 20).is_none(),
            "within its bound"
        );
        let beside = admit(Duration::ZERO, 20).expect("the bound is over: no deadlock");
        assert_eq!(running(&run), 1);
        drop(beside);
        drop(pending);
        let next = admit(Duration::from_secs(600), 1).expect("granted as before");
        drop(next);
        assert!(broker.held().is_empty());
    }

    /// G74: a run the photographer asked for that takes its turn between the
    /// admission's check and the photo's own turn refuses a photo that
    /// already holds its grant (AISUB1 review r1, tested here in AISUB2). The
    /// refusal releases the grant at once (the broker holds what it held
    /// before), leaves nothing of the photo counting as in flight and no turn
    /// guard of it registered (a run the photographer asks for starts at
    /// once), and the photo asks again and is admitted.
    ///
    /// The turn check is injected, so the refusal is driven without a second
    /// thread; where turns are not taken the real check never refuses.
    #[test]
    fn a_photo_refused_by_its_turn_gives_its_grant_back_and_waits_again() {
        // The process-wide turns, so the photo's second try takes a real
        // guard (`try_export_photo`) and the asked run is real; one at a
        // time with the other test that takes turns (`TURNS_TEST_LOCK`).
        let _turns = crate::state::lock::lock_recover(&TURNS_TEST_LOCK);
        rawtonic_gpu::memory_turns::enable();
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(4_000)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let photo = Request::new(Class::Export, "export of a photo", 1_000 * MB);
        // Long waits: these steps must not depend on timing.
        let patient = AloneWaits {
            asked: Duration::from_secs(600),
            asked_room: Duration::from_secs(600),
            other: Duration::from_secs(600),
        };
        let held_bytes = || broker.held().iter().map(|h| h.estimate).sum::<u64>();
        let before = held_bytes();
        // Whether a run the photographer asks for starts at once: it waits
        // for an export's photos in flight (`memory_turns`), so it never
        // starts while a turn guard of a refused photo stays registered.
        let asked_run_starts_at_once = || {
            let (ran_tx, ran_rx) = std::sync::mpsc::channel();
            let asked = std::thread::spawn(move || {
                let turn =
                    rawtonic_gpu::memory_turns::ai_run(rawtonic_gpu::memory_turns::AiRun::Asked);
                ran_tx.send(()).unwrap();
                drop(turn);
            });
            let ran = ran_rx.recv_timeout(Duration::from_secs(5));
            assert_eq!(ran, Ok(()), "no turn guard of a refused photo stays");
            asked.join().unwrap();
        };
        // The run got in first once, then the real check.
        let refused = std::cell::Cell::new(true);
        let photo_turn = || {
            if refused.replace(false) {
                assert_eq!(held_bytes(), photo.need, "the refused photo held its grant");
                assert_eq!(running(&run), 1, "the refused photo counted as in flight");
                None
            } else {
                rawtonic_gpu::memory_turns::try_export_photo()
            }
        };
        // How often the photo asked for a grant: the second ask is the one
        // after the refusal.
        let asked_for = std::cell::Cell::new(0usize);
        let admission = admit_export_photo_in_its_turn(photo.label, &photo_turn, || {
            asked_for.set(asked_for.get() + 1);
            if asked_for.get() == 2 {
                assert_eq!(held_bytes(), before, "the refused photo released its grant");
                assert_eq!(running(&run), 0, "nothing of the refused photo counts");
                asked_run_starts_at_once();
            }
            admit_export_photo_with_subject(
                broker,
                &read,
                Duration::ZERO,
                patient,
                &|| false,
                &|| false,
                &run,
                photo,
                None,
                None,
                || asked_for.get() > 2,
            )
        })
        .expect("admitted after the refusal");
        assert_eq!(asked_for.get(), 2, "the refusal made it ask again");
        assert_eq!(running(&run), 1);
        assert_eq!(held_bytes(), photo.need, "the photo holds its grant");
        // Its turn goes with it (the real guard of the second try).
        drop(admission);
        assert_eq!(running(&run), 0);
        assert_eq!(held_bytes(), before, "released with the photo");
    }

    /// G74/MEMEST1: an export photo running alone within its own estimate
    /// (500 MB + 25 B/px) must not inflate another photo size's estimate:
    /// neither when a larger photo starts alone without a grant (before,
    /// `Broker::hold` dropped `pixels`, so a 45.4 MP photo peaking at 1182 MB
    /// raised a 24 MP photo from 1100 to 1182 MB), nor when a smaller photo
    /// runs granted (before, scaling the whole 1088 MB peak including the
    /// 500 MB fixed base raised a 61.2 MP photo from 2030 to 2774 MB).
    #[test]
    fn an_alone_export_photo_within_its_estimate_does_not_raise_other_sizes() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let room: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        let read = room_of(room);
        let run = Arc::new(ExportRun::default());
        let plain = |pixels| {
            export_request(ExportPhoto {
                pixels: Some(pixels),
                recipes: 1,
                ai_denoise: ExportDenoise::None,
                super_resolution: false,
            })
        };
        let p45 = plain(8256 * 5504);
        let p24 = plain(6000 * 4000);
        let p61 = plain(9504 * 6440);
        assert_eq!(p24.need, 1_100 * MB);
        assert_eq!(p45.need, 500 * MB + 8256 * 5504 * 25);
        assert_eq!(p61.need, 500 * MB + 9504 * 6440 * 25);

        // 1. A 45.4 MP photo starts alone without a grant and peaks at +1182 MB
        // (well below its 1636 MB estimate). A 24 MP photo with 1150 MB room
        // must still fit at its 1100 MB estimate.
        let held = admit_export_photo_with(
            broker,
            &read,
            Duration::from_millis(5),
            TEST_WAITS,
            &run,
            p45,
            None,
            || false,
        )
        .expect("alone after wait");
        broker.observe(3_000 * MB + 1_182 * MB);
        drop(held);

        room.store(1_150, Ordering::SeqCst);
        let granted = broker
            .try_reserve(p24, &read, false, Duration::ZERO, None)
            .expect("24 MP photo must fit at its 1100 MB estimate");
        assert_eq!(granted.reservation.estimate(), p24.need);

        // 2. That 24 MP photo peaks at +1088 MB (below its 1100 MB estimate).
        // A 61.2 MP photo must keep its 2030 MB estimate instead of scaling the
        // 500 MB fixed base by 61.2 / 24.
        broker.observe(3_000 * MB + 1_088 * MB);
        drop(granted);

        room.store(2_100, Ordering::SeqCst);
        let big = broker
            .try_reserve(p61, &read, false, Duration::ZERO, None)
            .expect("61.2 MP photo must keep its estimate");
        assert_eq!(big.reservation.estimate(), p61.need);
        drop(big);
    }

    #[test]
    fn ensure_sampler_discards_stale_sample_when_reservations_change() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;

        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let sampling: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));

        let r_high = rawtonic_runtime::memory_budget::Reading {
            total: 32_000 * MB,
            available: 20_000 * MB,
            app: Some(10_000 * MB),
        };
        let r_low = rawtonic_runtime::memory_budget::Reading {
            total: 32_000 * MB,
            available: 20_000 * MB,
            app: Some(2_000 * MB),
        };

        let req_a = Request::new(Class::Export, "sampler job a", 1_000 * MB);
        let res_a = broker
            .try_reserve(req_a, &|| r_high, false, Duration::ZERO, None)
            .unwrap()
            .reservation;

        let (in_read1_tx, in_read1_rx) = mpsc::channel();
        let (proceed1_tx, proceed1_rx) = mpsc::channel();
        let (tick3_tx, tick3_rx) = mpsc::channel();
        let proceed1_rx = std::sync::Mutex::new(proceed1_rx);
        let calls = AtomicUsize::new(0);

        ensure_sampler_with(
            broker,
            sampling,
            move || {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let _ = in_read1_tx.send(());
                    let _ = proceed1_rx.lock().unwrap().recv();
                    r_high
                } else {
                    if n >= 2 {
                        let _ = tick3_tx.send(());
                    }
                    rawtonic_runtime::memory_budget::Reading {
                        total: 32_000 * MB,
                        available: 20_000 * MB,
                        app: Some(3_200 * MB),
                    }
                }
            },
            Duration::from_millis(5),
        );

        // Wait until the sampler has taken the epoch for A and entered read().
        in_read1_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("sampler entered first read");

        // Replace A with B at lower app memory while the 10_000 MB sample is in flight.
        drop(res_a);
        let req_b = Request::new(Class::Export, "sampler job b", 1_000 * MB);
        let res_b = broker
            .try_reserve(req_b, &|| r_low, false, Duration::ZERO, None)
            .unwrap()
            .reservation;

        // Unblock the stale 10_000 MB sample and wait for a subsequent periodic
        // tick so we know the fresh 3_200 MB sample has already been observed.
        proceed1_tx.send(()).unwrap();
        tick3_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("sampler continued periodic sampling");

        drop(res_b);
        let deadline = Instant::now() + Duration::from_secs(2);
        while sampling.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!sampling.load(Ordering::SeqCst));

        // B must reflect the 3_200 MB sample (growth +1_200 MB), not the stale
        // 10_000 MB sample (+8_000 MB).
        assert_eq!(broker.corrected_need(&req_b), 1_200 * MB);
    }
}

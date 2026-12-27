//! Thumbnail generation's state (plan step 3.3): the viewport queue and its
//! workers' bookkeeping, the progress shown in the Library, the cancel flag
//! and the bases thumbnails are made from. See `README.md` here.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};

use image::DynamicImage;

use super::lock::lock_recover;

pub struct ThumbnailProgressTracker {
    pub total: usize,
    pub completed: usize,
}

/// The viewport queue. A new viewport's photos are first looked up in the
/// disk cache all together, by a thread of its own (never behind decodes of
/// rows a fast scroll passed), so a screen of cached thumbnails reaches the
/// webview as one batch event (two events per photo queued behind every
/// row a fast scroll passed made the visible tiles wait, G53 DKT1); only
/// the misses are then decoded, first visible first.
#[derive(Default)]
pub struct ThumbnailQueue {
    lookup: Vec<String>,
    decode: VecDeque<String>,
    generation: u64,
}

/// The two kinds of thumbnail worker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThumbnailWork {
    Lookup,
    Decode,
}

/// What a thumbnail worker does next.
#[derive(Debug, PartialEq)]
pub enum ThumbnailJob {
    /// Look up a viewport's photos in the disk cache.
    Lookup { paths: Vec<String>, generation: u64 },
    /// Make the thumbnails of one photo the cache did not have.
    Decode(String),
}

impl ThumbnailQueue {
    /// Replaces the queue with a viewport's photos, in visible order.
    pub fn replace(&mut self, paths: Vec<String>) {
        self.generation += 1;
        self.lookup = paths;
        self.decode.clear();
    }

    pub fn clear(&mut self) {
        self.replace(Vec::new());
    }

    /// The photos still to look up or decode.
    pub fn queued(&self) -> usize {
        self.lookup.len() + self.decode.len()
    }

    /// Whether a worker of this kind has a job.
    pub fn has(&self, work: ThumbnailWork) -> bool {
        match work {
            ThumbnailWork::Lookup => !self.lookup.is_empty(),
            ThumbnailWork::Decode => !self.decode.is_empty(),
        }
    }

    /// The next job of this kind: a whole viewport's lookup, or one decode.
    pub fn take(&mut self, work: ThumbnailWork) -> Option<ThumbnailJob> {
        match work {
            ThumbnailWork::Lookup => (!self.lookup.is_empty()).then(|| ThumbnailJob::Lookup {
                paths: std::mem::take(&mut self.lookup),
                generation: self.generation,
            }),
            ThumbnailWork::Decode => self.decode.pop_front().map(ThumbnailJob::Decode),
        }
    }

    /// Queues a lookup's misses for decoding, unless a newer viewport has
    /// replaced its own meanwhile; returns whether its viewport is current.
    pub fn queue_misses(&mut self, generation: u64, misses: Vec<String>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.decode.extend(misses);
        true
    }
}

pub struct ThumbnailManager {
    pub queue: Mutex<ThumbnailQueue>,
    pub cvar: Condvar,
    pub processing_now: Mutex<HashSet<String>>,
    pub rotational_disk: AtomicBool,
    pub io_gate: Mutex<()>,
}

impl ThumbnailManager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(ThumbnailQueue::default()),
            cvar: Condvar::new(),
            processing_now: Mutex::new(HashSet::new()),
            rotational_disk: AtomicBool::new(false),
            io_gate: Mutex::new(()),
        })
    }
}

/// A thumbnail's base: recipe hash, image, scale, mask source, and the
/// photo's size when the base was made from its full decode.
pub type ThumbnailGeometryEntry = (
    u64,
    Arc<DynamicImage>,
    f32,
    Option<crate::mask_generation::ParametricMaskSource>,
    Option<(u32, u32)>,
);

/// The bases kept whatever they take: each may still be needed by a render
/// of a neighbour's settings, and a machine with 8 GB keeps no more.
const BASES_ALWAYS: usize = 8;

/// The most bases beyond those take together: about 38 of 1280 x 853 pixels
/// with their small pictures (13 and 2 MB each), more than a grid shows of
/// the default tile size.
const BASES_LIMIT: u64 = 576 << 20;

/// What the bases of thumbnails may take beyond the first eight, on a
/// machine with `total` bytes of memory whose app may still grow by
/// `headroom` for work that can be made again
/// (`memory_pressure::work_headroom`) and holds `kept` bytes of bases now:
/// nothing with 8 GB, a 16th of what a machine has beyond that, at most
/// 576 MiB.
pub fn bases_limit(total: u64, headroom: u64, kept: u64) -> u64 {
    (total.saturating_sub(8 << 30) / 16)
        .min(BASES_LIMIT)
        .min(kept.saturating_add(headroom))
}

/// How many bases of `edge` pixels on their long side can be kept at once
/// (`limit`: `bases_limit`), each with its small picture of `small` pixels
/// (`ThumbnailBases::keep_small`), taking them as 4:3.
pub fn bases_kept(edge: u32, small: u32, limit: u64) -> usize {
    let bytes = |edge: u32| u64::from(edge) * u64::from(edge) * 3 / 4 * 12;
    BASES_ALWAYS.max((limit / (bytes(edge) + bytes(small)).max(1)) as usize)
}

/// The picture a quick tile renders from: the hash of the frame it was cut
/// to, the reduced image and its scale to the photograph.
pub type SmallPicture = (u64, Arc<DynamicImage>, f32);

struct KeptBase {
    /// The count of its last use.
    used: u64,
    entry: ThumbnailGeometryEntry,
    /// Made from `entry`, and gone with it.
    small: Option<SmallPicture>,
}

/// Thumbnail bases by photo path, the least recently used leaving first. A
/// paste onto the photos in view renders each from its base; with eight
/// bases 25 to 30 of 31 decoded their RAW again (notes:
/// benchmark-results/copytile1-2026-12-26).
#[derive(Default)]
pub struct ThumbnailBases {
    entries: HashMap<String, KeptBase>,
    /// Counts the uses.
    uses: u64,
}

impl ThumbnailBases {
    /// The base of `path` if `usable`; it counts as used then.
    pub fn get(
        &mut self,
        path: &str,
        usable: impl FnOnce(&ThumbnailGeometryEntry) -> bool,
    ) -> Option<&ThumbnailGeometryEntry> {
        self.uses += 1;
        let kept = self.entries.get_mut(path)?;
        if !usable(&kept.entry) {
            return None;
        }
        kept.used = self.uses;
        Some(&kept.entry)
    }

    /// The small picture kept with the base of `path` for the frame `frame`.
    pub fn small(&self, path: &str, frame: u64) -> Option<SmallPicture> {
        let small = self.entries.get(path)?.small.as_ref()?;
        (small.0 == frame).then(|| small.clone())
    }

    /// Keeps `small`, made from `base`, with it: the next quick tile does not
    /// reduce the base again. Not when another base took its place meanwhile.
    pub fn keep_small(&mut self, path: &str, base: &Arc<DynamicImage>, small: SmallPicture) {
        if let Some(kept) = self.entries.get_mut(path)
            && Arc::ptr_eq(&kept.entry.1, base)
        {
            kept.small = Some(small);
        }
    }

    /// Keeps `entry` as the base of `path`, and of the others those that
    /// fit `limit` bytes with it (`bases_limit`), eight at least.
    pub fn insert(&mut self, path: String, entry: ThumbnailGeometryEntry, limit: u64) {
        self.uses += 1;
        let kept = KeptBase {
            used: self.uses,
            entry,
            small: None,
        };
        self.entries.insert(path, kept);
        while self.entries.len() > BASES_ALWAYS && self.bytes() > limit {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, kept)| kept.used)
                .map(|(path, _)| path.clone());
            let Some(oldest) = oldest else { return };
            self.entries.remove(&oldest);
        }
    }

    pub fn bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|kept| {
                let (_, base, _, mask_source, _) = &kept.entry;
                let mask = mask_source.as_ref().map_or(0, |m| m.image.as_bytes().len());
                let small = kept
                    .small
                    .as_ref()
                    .map_or(0, |(_, small, _)| small.as_bytes().len());
                (base.as_bytes().len() + mask + small) as u64
            })
            .sum()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Thumbnail generation's managed state. Locks: `README.md` here.
pub struct ThumbnailState {
    /// The viewport queue and its workers (shared with the worker threads).
    pub manager: Arc<ThumbnailManager>,
    /// Set by `cancel_thumbnail_generation`; the workers then drop the rest
    /// of the queue at the next photo, and `update_thumbnail_queue` clears it
    /// when a new generation starts.
    pub cancelled: AtomicBool,
    /// The Library's progress counter.
    pub progress: Mutex<ThumbnailProgressTracker>,
    pub geometry_cache: Mutex<ThumbnailBases>,
    /// Admits one restoration of a missing cache entry at a time
    /// (`restore_thumbnail`), apart from the viewport queue.
    pub restoration_slot: Arc<tokio::sync::Semaphore>,
}

impl Default for ThumbnailState {
    fn default() -> Self {
        Self {
            manager: ThumbnailManager::new(),
            cancelled: AtomicBool::new(false),
            progress: Mutex::new(ThumbnailProgressTracker {
                total: 0,
                completed: 0,
            }),
            geometry_cache: Mutex::default(),
            restoration_slot: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
}

impl ThumbnailState {
    /// Zeroes the progress counter.
    pub fn reset_progress(&self) {
        let mut tracker = lock_recover(&self.progress);
        tracker.total = 0;
        tracker.completed = 0;
    }

    /// Adds `count` photos to the total; returns (current, total).
    pub fn add_to_total(&self, count: usize) -> (usize, usize) {
        let mut tracker = lock_recover(&self.progress);
        tracker.total += count;
        (tracker.completed, tracker.total)
    }

    /// Sets the total to what is done plus `queued`; returns (current, total).
    pub fn set_queued(&self, queued: usize) -> (usize, usize) {
        let mut tracker = lock_recover(&self.progress);
        tracker.total = tracker.completed + queued;
        (tracker.completed, tracker.total)
    }

    /// Counts `count` finished photos; returns (current, total), or `None`
    /// once the generation is complete (the counter is then zeroed).
    pub fn complete(&self, count: usize) -> Option<(usize, usize)> {
        let mut tracker = lock_recover(&self.progress);
        tracker.completed += count;
        if tracker.completed >= tracker.total {
            tracker.total = 0;
            tracker.completed = 0;
            None
        } else {
            Some((tracker.completed, tracker.total))
        }
    }
}

#[cfg(test)]
mod bases_tests {
    use super::*;

    fn base(width: u32) -> ThumbnailGeometryEntry {
        let image = Arc::new(DynamicImage::new_rgb8(width, 1));
        (1, image, 1.0, None, None)
    }

    /// A small picture is found for the frame it was cut to, goes with its
    /// base and does not outlive another one's arrival.
    #[test]
    fn a_small_picture_stays_with_the_base_it_was_made_from() {
        let mut bases = ThumbnailBases::default();
        let first = base(100);
        let small = || (7, Arc::new(DynamicImage::new_rgb8(10, 1)), 0.1);
        bases.insert("p".into(), first.clone(), 0);
        bases.keep_small("p", &first.1, small());
        assert_eq!(bases.bytes(), 330);
        assert!(bases.small("p", 7).is_some());
        assert!(bases.small("p", 8).is_none(), "another crop");
        bases.insert("p".into(), base(100), 0);
        assert!(bases.small("p", 7).is_none(), "another base");
        bases.keep_small("p", &first.1, small());
        assert!(bases.small("p", 7).is_none(), "made from the one before");
    }

    /// COPYTILE1: with room, the bases of all photos of a paste stay; without
    /// (8 GB, or an app that has no headroom left) eight do, as before, and
    /// the least recently used one goes.
    #[test]
    fn bases_stay_within_the_memory_they_may_take() {
        let gib = 1u64 << 30;
        assert_eq!(bases_limit(8 * gib, 4 * gib, 0), 0);
        assert_eq!(bases_limit(16 * gib, 4 * gib, 0), 512 << 20);
        assert_eq!(bases_limit(64 * gib, 4 * gib, 0), 576 << 20);
        assert_eq!(bases_limit(24 * gib, 0, 1000), 1000);

        // 31 tiles in view fit; with 8 GB eight.
        assert!((31..=40).contains(&bases_kept(1280, 480, 576 << 20)));
        assert_eq!(bases_kept(1280, 480, 0), 8);

        let mut bases = ThumbnailBases::default();
        for i in 0..31 {
            bases.insert(format!("p{i}"), base(100), 31 * 300);
        }
        assert_eq!(bases.bytes(), 31 * 300);
        assert!(bases.get("p0", |_| true).is_some());
        assert!(bases.get("p1", |entry| entry.0 == 2).is_none());
        bases.insert("p31".into(), base(100), 31 * 300);
        assert!(bases.get("p1", |_| true).is_none(), "the oldest use goes");
        assert!(bases.get("p0", |_| true).is_some());
        // The same photo again pushes no other out.
        bases.insert("p31".into(), base(100), 31 * 300);
        assert_eq!(bases.bytes(), 31 * 300);
        bases.insert("p32".into(), base(100), 0);
        assert_eq!(bases.bytes(), 8 * 300);
        assert!(bases.get("p32", |_| true).is_some());
    }
}

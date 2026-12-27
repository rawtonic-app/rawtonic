// SPDX-License-Identifier: AGPL-3.0-or-later
//! Quick tiles after a batch edit (a paste onto several photographs, its
//! undo): each photograph the grid shows first gets a small picture of its
//! new recipe (`thumbnails::quick_tile`), so the whole series is seen to
//! change at once; the exact tiles follow when all quick ones are out, those
//! in view first. A quick tile lives in the grid's memory only: until the
//! exact one is stored, the photograph's tile counts as outdated (notes:
//! benchmark-results/copytile1-2026-12-26).

use crate::state::lock::lock_recover;
use crate::state::thumbnails::{ThumbnailState, bases_kept, bases_limit};
use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::sync::{Condvar, Mutex};
use tauri::Manager;

/// Batches whose quick tiles are not all out.
static UNDER_WAY: Mutex<usize> = Mutex::new(0);
static OUT: Condvar = Condvar::new();

/// Waits until no batch has quick tiles to come. Exact tiles, an earlier
/// batch's too, share the GPU with them and would hold them up. Never call
/// it on a worker of the pool that makes them.
pub(super) fn wait_until_out() {
    let mut under_way = lock_recover(&UNDER_WAY);
    while *under_way > 0 {
        under_way = OUT.wait(under_way).unwrap_or_else(|e| e.into_inner());
    }
}

/// A batch's quick tiles: exact ones wait while it lives.
pub(super) struct Stage {
    /// The photographs to show a quick tile of, whose write is still to come.
    waiting: HashSet<String>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        *lock_recover(&UNDER_WAY) -= 1;
        OUT.notify_all();
    }
}

impl Stage {
    /// For a batch edit of `paths` while the grid shows `in_view`, in its
    /// order. None when one photograph is edited (its exact tile is as soon
    /// there) or none in view.
    pub(super) fn of(
        app_handle: &tauri::AppHandle,
        paths: &[String],
        in_view: Vec<String>,
    ) -> Option<Self> {
        if paths.len() < 2 || in_view.is_empty() {
            return None;
        }
        // Only as many as keep their base for the exact tile: the others
        // would decode their RAW twice.
        let edge = crate::state::settings::current(app_handle)
            .medium_thumbnail_resolution
            .unwrap_or(1280);
        let headroom = crate::memory_pressure::work_headroom().unwrap_or(0);
        let kept = lock_recover(&app_handle.state::<ThumbnailState>().geometry_cache).bytes();
        let limit = bases_limit(crate::memory_pressure::total_memory(), headroom, kept);
        Self::with_room(paths, in_view, bases_kept(edge, limit))
    }

    fn with_room(paths: &[String], in_view: Vec<String>, room: usize) -> Option<Self> {
        let edited: HashSet<&String> = paths.iter().collect();
        if edited.len() < 2 {
            return None;
        }
        let waiting: HashSet<String> = in_view
            .into_iter()
            .filter(|path| edited.contains(path))
            .take(room)
            .collect();
        if waiting.is_empty() {
            return None;
        }
        *lock_recover(&UNDER_WAY) += 1;
        Some(Self { waiting })
    }

    /// Hands `make` this batch's photographs in view as each comes from
    /// `written`, and returns once it has made them all: all that came
    /// meanwhile, for their exact tiles, those in view first.
    pub(super) fn run(
        mut self,
        written: &Receiver<(String, u64)>,
        make: impl FnOnce(&mut dyn Iterator<Item = (String, u64)>),
    ) -> Vec<(String, u64)> {
        let (mut quick, mut others) = (Vec::new(), Vec::new());
        make(&mut std::iter::from_fn(|| {
            while !self.waiting.is_empty() {
                let photo = written.recv().ok()?;
                if self.waiting.remove(&photo.0) {
                    quick.push(photo.clone());
                    return Some(photo);
                }
                others.push(photo);
            }
            None
        }));
        quick.append(&mut others);
        quick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The stages under way are the process's: one test at a time.
    static ONE: Mutex<()> = Mutex::new(());

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// One photograph, or none in view: straight to the exact tile. More in
    /// view than bases can be kept: the first ones.
    #[test]
    fn only_photographs_in_view_of_a_batch_get_a_quick_tile() {
        let _one = lock_recover(&ONE);
        let stage = |paths: &[&str], in_view: &[&str], room| {
            Stage::with_room(&names(paths), names(in_view), room).map(|stage| {
                let mut waiting: Vec<_> = stage.waiting.iter().cloned().collect();
                waiting.sort();
                waiting
            })
        };
        assert_eq!(stage(&["a"], &["a", "b"], 8), None);
        assert_eq!(stage(&["a", "a"], &["a", "b"], 8), None);
        assert_eq!(stage(&["a", "b"], &["x"], 8), None);
        assert_eq!(
            stage(&["a", "b", "c"], &["x", "b", "a"], 8),
            Some(names(&["a", "b"]))
        );
        assert_eq!(
            stage(&["a", "b", "c"], &["x", "c", "b"], 1),
            Some(names(&["c"]))
        );
        assert_eq!(*lock_recover(&UNDER_WAY), 0);
    }

    /// The exact tiles start when the last quick one is out, not before, and
    /// do not wait for photographs out of view still to be written; those in
    /// view come first. A write that never comes ends the stage too.
    #[test]
    fn exact_tiles_follow_when_all_quick_ones_are_out() {
        let _one = lock_recover(&ONE);
        let paths = names(&["out1", "a", "b", "out2"]);
        let stage = Stage::with_room(&paths, names(&["a", "b"]), 8).unwrap();
        let (sent, written) = std::sync::mpsc::channel();
        for (ticket, path) in ["out1", "b", "a"].into_iter().enumerate() {
            sent.send((path.to_string(), ticket as u64)).unwrap();
        }
        let (exact, started) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            wait_until_out();
            exact.send(()).unwrap();
        });
        let mut made = Vec::new();
        let after = stage.run(&written, |photos| {
            for (path, _) in photos {
                assert!(started.recv_timeout(Duration::from_millis(20)).is_err());
                made.push(path);
            }
        });
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        waiter.join().unwrap();
        assert_eq!(made, ["b", "a"]);
        let order: Vec<_> = after.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(order, ["b", "a", "out1"]);

        let stage = Stage::with_room(&paths, names(&["a", "b"]), 8).unwrap();
        sent.send(("a".to_string(), 7)).unwrap();
        drop(sent);
        let after = stage.run(&written, |photos| assert_eq!(photos.count(), 1));
        assert_eq!(after, [("a".to_string(), 7)]);
        wait_until_out();
    }
}

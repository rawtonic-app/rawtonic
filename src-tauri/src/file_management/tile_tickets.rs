// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which tile of a photograph is the newest. Every recipe write that asks
//! for a tile takes a ticket once the recipe is written (an editor save, a
//! paste, its undo): a tile under way for an earlier write is neither stored
//! nor shown once a newer one is under way, whichever of them ends first.
//! Tiles made without a write (a viewport's, a renewed preview's) give way
//! to a write that came while they were made ([`TileWatch`]).

use crate::state::lock::lock_recover;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

/// The last ticket given out, and the newest of each photograph written
/// since the app started (its path, a few bytes each; an entry must stay
/// while an older tile may still be under way).
#[derive(Default)]
struct Tickets {
    last: u64,
    newest: HashMap<String, u64>,
}

static TICKETS: LazyLock<Mutex<Tickets>> = LazyLock::new(Mutex::default);

/// A ticket for the tile of `path`, whose recipe was just written; it
/// supersedes earlier ones. The tile must read the recipe afterwards: so
/// the newest ticket's tile shows every write before it.
pub(crate) fn take(path: &str) -> u64 {
    let mut tickets = lock_recover(&TICKETS);
    tickets.last += 1;
    let ticket = tickets.last;
    tickets.newest.insert(path.to_string(), ticket);
    ticket
}

fn newest(path: &str) -> Option<u64> {
    lock_recover(&TICKETS).newest.get(path).copied()
}

/// Whether `ticket` is still the newest of `path` (a write of another
/// photograph does not supersede it).
pub(crate) fn is_newest(path: &str, ticket: u64) -> bool {
    newest(path).is_none_or(|newest| newest == ticket)
}

/// Held for the last check of a ticket, the tile's store and its event, so
/// that an older tile cannot overtake a newer one between them. Per
/// photograph (they share a few locks): tiles of others are stored beside.
#[must_use]
pub(crate) fn publishing(path: &str) -> MutexGuard<'static, ()> {
    static TURNS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let turn = blake3::hash(path.as_bytes()).as_bytes()[0];
    lock_recover(&TURNS[usize::from(turn) % TURNS.len()])
}

/// Stores and announces the tile of `ticket` with `commit` unless a newer
/// write of `path` has asked for one.
pub(crate) fn publish<R>(path: &str, ticket: u64, commit: impl FnOnce() -> Option<R>) -> Option<R> {
    let _turn = publishing(path);
    is_newest(path, ticket).then(commit).flatten()
}

/// A tile made without a write of its own.
pub(crate) struct TileWatch<'a> {
    path: &'a str,
    newest: Option<u64>,
}

impl<'a> TileWatch<'a> {
    /// Before the tile reads the recipe.
    pub(crate) fn start(path: &'a str) -> Self {
        Self {
            path,
            newest: newest(path),
        }
    }

    /// Stores and announces the tile with `commit` unless the photograph
    /// was written meanwhile: that write's own tile follows.
    pub(crate) fn publish<R>(&self, commit: impl FnOnce() -> Option<R>) -> Option<R> {
        let _turn = publishing(self.path);
        (newest(self.path) == self.newest).then(commit).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paste, then its undo (or a slider change) while the paste's tiles
    /// are under way: only the last write's tile is published, also when
    /// the older one ends after it.
    #[test]
    fn a_newer_write_wins_over_tiles_under_way() {
        let path = "/tickets/newer.nef";
        let shown = Mutex::new(Vec::new());
        let show = |tile: &'static str| {
            shown.lock().unwrap().push(tile);
            Some(tile)
        };
        let viewport = TileWatch::start(path);
        let paste = take(path);
        assert_eq!(viewport.publish(|| show("before the paste")), None);
        let undo = take(path);
        // Another photograph's write in between changes nothing.
        take("/tickets/other.nef");
        assert!(!is_newest(path, paste));
        assert_eq!(publish(path, undo, || show("undone")), Some("undone"));
        assert_eq!(publish(path, paste, || show("pasted")), None);
        let viewport = TileWatch::start(path);
        assert_eq!(viewport.publish(|| show("viewport")), Some("viewport"));
        assert_eq!(*shown.lock().unwrap(), ["undone", "viewport"]);
    }

    /// The newer write arrives while the older tile is being stored: it
    /// waits for the event and comes after it.
    #[test]
    fn a_tile_being_stored_is_announced_before_the_newer_one() {
        let path = "/tickets/storing.nef";
        let shown = Mutex::new(Vec::new());
        let old = take(path);
        std::thread::scope(|scope| {
            publish(path, old, || {
                let new = take(path);
                let shown = &shown;
                scope.spawn(move || {
                    publish(path, new, || {
                        shown.lock().unwrap().push("new");
                        Some(())
                    })
                });
                std::thread::sleep(std::time::Duration::from_millis(50));
                shown.lock().unwrap().push("old");
                Some(())
            });
        });
        assert_eq!(*shown.lock().unwrap(), ["old", "new"]);
    }
}

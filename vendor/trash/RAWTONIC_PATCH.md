# The freedesktop Trash moves only by rename

Origin: trash 5.4.0 from crates.io (archive SHA-256
7363f9516b65bd2e855f4e6c3338b1a98efc2773c25349c958908897e1170ded, upstream
commit eaaccd3a0bffb02177ba4720ba09bb8d545e6afe). The original MIT license
text (`LICENSE.txt`) remains. Rawtonic's change is AGPL-3.0-or-later
(`LICENSE_RAWTONIC_AGPL-3.0`). Upstream's `Cargo.lock`, `CHANGELOG.md` and
`.cargo_vcs_info.json` are left out; nothing else is.

Only `src/freedesktop.rs` changes (Linux and the BSDs): `move_items_no_replace`
no longer falls back to copy + delete when the rename into the Trash crosses
drives (`EXDEV`). It refuses with an error of kind `CrossesDevices` (see
below for when it checks); `copy_dir_all` is gone.

Why: when a drive's own Trash cannot be used (its top folder is not writable,
or it is a btrfs subvolume or bind mount below the home Trash's mount),
trash 5.4.0 copied the item into the home Trash on another drive and deleted
the original. That splits a hard link (the other name keeps the original,
the Trash holds a copy) and Rawtonic's Undo, a rename, then fails with
`EXDEV`. A Trash that only renames keeps every item on its own drive, so no
hard link is split and Undo no longer fails on a copy in another drive's
Trash (it still refuses, as before, when something else now takes the
item's old place); an item whose drive has no usable Trash is refused and
stays where it is. GNOME's GIO also refuses to trash such files rather than
copy them.

The check comes before anything is made in the Trash: when the item and the
Trash's `files` folder are on different devices (`st_dev`), the move returns
`CrossesDevices` without reserving a name there, and the receipt written
before it is removed as upstream does on any failed move. Nothing is ever
unlinked from the Trash by this change. A rename that still crosses mounts
of one device (bind mounts) fails with `EXDEV` too and leaves upstream's
empty placeholder, as upstream does for every failed rename.

Rawtonic's tests: `rawtonic-app file_operations::tests::foreign_drive` (run by
`scripts/test-linux-trash-drives.sh` on real second file systems).

Remove this copy when upstream offers a rename-only mode.

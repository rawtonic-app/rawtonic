-- Removing a photograph finds its records by index (VIDX1, G72). Deleting a
-- row of `assets` makes SQLite look up the rows of every table that refers to
-- it, and then those of every table that refers to those rows. Plain indexes
-- leading with the referring column cover all these lookups. A partial index
-- can also work if the lookup implies its filter (e.g. IS NOT NULL for SET NULL).
-- Several lookups had no usable index:
-- `versions(asset_id)` (only the two partial indexes `primary_version` and
-- `versions_copies`), `collection_assets` (its primary key leads with
-- `collection_id`), and below a photograph's versions `recipes(version_id)`,
-- `recipes(parent)` (the recipe history's chain) and `masks(version_id)`.
-- Emptying the Trash and compacting a subset library (`subset::compact`)
-- removed one photograph in time that grew with the whole library (570
-- virtual-machine steps at 20 photographs, 6 030 at 800; with saved edits 831
-- and 8 631).
--
-- `primary_version` (the one-primary rule) and `versions_copies` (the copy
-- scans of the value lists, schema 39) stay: the first enforces a rule, the
-- second is far smaller than a full index and is what those scans read.
-- `hot_folder.last_capture` (SET NULL, one row at most) is indexed for the
-- same lookup. `collections.parent` is left alone: no removal of a photograph
-- reaches it.
CREATE INDEX IF NOT EXISTS versions_asset ON versions(asset_id);
CREATE INDEX IF NOT EXISTS collection_assets_asset ON collection_assets(asset_id);
CREATE INDEX IF NOT EXISTS hot_folder_last_capture ON hot_folder(last_capture);
CREATE INDEX IF NOT EXISTS recipes_version ON recipes(version_id);
CREATE INDEX IF NOT EXISTS recipes_parent ON recipes(parent);
CREATE INDEX IF NOT EXISTS masks_version ON masks(version_id);
PRAGMA user_version=42;

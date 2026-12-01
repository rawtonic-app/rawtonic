-- Removing a photograph finds its records by index (VIDX1, G72). Deleting a
-- row of `assets` makes SQLite look up the rows of every table that refers to
-- it, and it can only use a plain index that leads with the referring column:
-- the two partial indexes on `versions(asset_id)` (`primary_version`,
-- `versions_copies`) and the table `collection_assets`, whose primary key
-- leads with `collection_id`, left those lookups to a scan. Emptying the
-- Trash and compacting a subset library (`subset::compact`) removed one
-- photograph in time that grew with the whole library (570 virtual-machine
-- steps at 20 photographs, 6 030 at 800).
--
-- `primary_version` (the one-primary rule) and `versions_copies` (the copy
-- scans of the value lists, schema 39) stay: the first enforces a rule, the
-- second is far smaller than a full index and is what those scans read.
-- `hot_folder.last_capture` (SET NULL, one row at most) is indexed for the
-- same lookup.
CREATE INDEX IF NOT EXISTS versions_asset ON versions(asset_id);
CREATE INDEX IF NOT EXISTS collection_assets_asset ON collection_assets(asset_id);
CREATE INDEX IF NOT EXISTS hot_folder_last_capture ON hot_folder(last_capture);
PRAGMA user_version=42;

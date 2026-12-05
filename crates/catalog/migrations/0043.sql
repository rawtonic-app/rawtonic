-- Remove from Library (RFL1, G40): a photograph the person removed from the
-- library while its file stays where it is (`assets.removed`, 1). It leaves
-- every view of the library (folders, albums, searches, counts, Previous
-- Import) and Synchronize Folder offers its file as new again; its records
-- (edits, versions, virtual copies, albums, keywords) stay, so Undo and an
-- import of the file bring it back as it was (`Library::remove_photos`,
-- `Library::restore_photos`). The column is added before this script runs
-- (`migrations::add_missing_columns`).
PRAGMA user_version=43;

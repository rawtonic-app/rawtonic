-- The text index's entries found by key (FTSR1, G72). Its `asset_id` is an
-- UNINDEXED column of the FTS5 table, so finding a photograph's entry by it
-- read every entry: each change of a photograph's name, text, camera or lens
-- (the facts pass writes the camera of every photograph) cost time in
-- proportion to the library (3 ms per photograph at 50 000). Each
-- photograph now has a key (`search_keys`, an INTEGER PRIMARY KEY, which
-- VACUUM keeps, unlike the rowid of `assets`), and its index entry has that
-- key as its rowid, so the triggers change one entry by key.
--
-- The index is written anew from the photographs with the same text as
-- before (migration 0011), so searches find the same photographs; their
-- order comes from the search query, not the index.
DROP TRIGGER IF EXISTS assets_ai;
DROP TRIGGER IF EXISTS assets_au;
DROP TRIGGER IF EXISTS assets_ad;
DROP TABLE IF EXISTS asset_search;
DROP TABLE IF EXISTS search_keys;
CREATE TABLE search_keys(
 id INTEGER PRIMARY KEY,
 asset_id TEXT NOT NULL UNIQUE
);
INSERT INTO search_keys(asset_id) SELECT id FROM assets ORDER BY rowid;
CREATE VIRTUAL TABLE asset_search USING fts5(asset_id UNINDEXED, content, tokenize='trigram case_sensitive 1');
INSERT INTO asset_search(rowid, asset_id, content)
 SELECT k.id, a.id, rawtonic_fold(a.rel_path || ' ' || a.search_text || ' ' || a.make || ' ' || a.camera || ' ' || a.lens)
 FROM assets a JOIN search_keys k ON k.asset_id = a.id;
CREATE TRIGGER assets_ai AFTER INSERT ON assets BEGIN
 INSERT INTO search_keys(asset_id) VALUES(new.id);
 INSERT INTO asset_search(rowid, asset_id, content)
  VALUES((SELECT id FROM search_keys WHERE asset_id = new.id), new.id,
   rawtonic_fold(new.rel_path || ' ' || new.search_text || ' ' || new.make || ' ' || new.camera || ' ' || new.lens));
END;
CREATE TRIGGER assets_au AFTER UPDATE OF rel_path, search_text, make, camera, lens ON assets BEGIN
 DELETE FROM asset_search WHERE rowid = (SELECT id FROM search_keys WHERE asset_id = old.id);
 INSERT INTO asset_search(rowid, asset_id, content)
  VALUES((SELECT id FROM search_keys WHERE asset_id = old.id), new.id,
   rawtonic_fold(new.rel_path || ' ' || new.search_text || ' ' || new.make || ' ' || new.camera || ' ' || new.lens));
END;
CREATE TRIGGER assets_ad AFTER DELETE ON assets BEGIN
 DELETE FROM asset_search WHERE rowid = (SELECT id FROM search_keys WHERE asset_id = old.id);
 DELETE FROM search_keys WHERE asset_id = old.id;
END;
PRAGMA user_version=41;

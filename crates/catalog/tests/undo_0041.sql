DROP TRIGGER assets_ai;
DROP TRIGGER assets_au;
DROP TRIGGER assets_ad;
CREATE TEMP TABLE kept_search AS SELECT asset_id, content FROM asset_search;
DROP TABLE asset_search;
DROP TABLE search_keys;
CREATE VIRTUAL TABLE asset_search USING fts5(asset_id UNINDEXED, content, tokenize='trigram case_sensitive 1');
INSERT INTO asset_search(asset_id, content) SELECT asset_id, content FROM temp.kept_search ORDER BY asset_id DESC;
DROP TABLE temp.kept_search;
CREATE TRIGGER assets_ai AFTER INSERT ON assets BEGIN
 INSERT INTO asset_search(asset_id, content)
  VALUES(new.id, rawtonic_fold(new.rel_path || ' ' || new.search_text || ' ' || new.make || ' ' || new.camera || ' ' || new.lens));
END;
CREATE TRIGGER assets_au AFTER UPDATE OF rel_path, search_text, make, camera, lens ON assets BEGIN
 DELETE FROM asset_search WHERE asset_id = old.id;
 INSERT INTO asset_search(asset_id, content)
  VALUES(new.id, rawtonic_fold(new.rel_path || ' ' || new.search_text || ' ' || new.make || ' ' || new.camera || ' ' || new.lens));
END;
CREATE TRIGGER assets_ad AFTER DELETE ON assets BEGIN
 DELETE FROM asset_search WHERE asset_id = old.id;
END;
PRAGMA user_version=40;

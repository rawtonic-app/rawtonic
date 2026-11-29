-- The virtual copies (the versions beside a photograph's primary one),
-- found without walking every version: the value lists, smart albums and
-- the Library search list copies as items of their own (`query::COPY_ITEMS`),
-- and a library has far fewer copies than photographs (measured on 50,000
-- photographs and 500 copies: the copy scan of a value list 30-55 ms →
-- 15-28 ms; notes: benchmark-results/metaf1-2026-11-29).
CREATE INDEX IF NOT EXISTS versions_copies ON versions(asset_id) WHERE is_primary=0;
PRAGMA user_version=39;

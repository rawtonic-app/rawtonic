-- Lens names from maker-note lens IDs (LENSID1: Pentax DNG, Canon CR3): the
-- facts reader now names a lens some files only state as an ID. Present
-- photographs whose facts were read before and that have no lens (and none
-- imported from another catalog, `lens_import`) are read again once by the
-- background pass, which replaces only capture facts, never a rating anyone
-- gave (`facts::write_facts`). A lens already named stays as it is. No table
-- changes.
UPDATE assets SET facts_read=0
 WHERE facts_read=1 AND lens='' AND lens_import IS NULL AND missing=0;
PRAGMA user_version=40;

-- Lens names from maker-note lens IDs (LENSID1: Pentax DNG, Canon CR3): the
-- facts reader now names a lens some files only state as an ID. Present
-- photographs whose facts were read before and that have no lens (and none
-- imported from another catalog, `lens_import`; an empty one is none) are
-- read again once by the background pass, which replaces only capture facts,
-- never a rating anyone gave (`facts::write_facts`). A lens already named
-- stays as it is, `lens_import` is not touched. No table changes.
UPDATE assets SET facts_read=0
 WHERE facts_read=1 AND lens='' AND (lens_import IS NULL OR lens_import='') AND missing=0;
PRAGMA user_version=40;

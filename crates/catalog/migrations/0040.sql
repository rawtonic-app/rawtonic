-- Lens names from maker-note lens IDs (LENSID1: Pentax DNG, Canon CR3): the
-- facts reader now names a lens some files only state as an ID. Present
-- photographs whose facts were read before and that have no lens (and none
-- imported from another catalog, `lens_import`; an empty one is none) are
-- marked `facts_read=2`: the background pass reads their file again and
-- writes only the lens (`facts::fill_facts`), nothing else the library holds
-- changes. A lens already named stays as it is, `lens_import` is not
-- touched. Photographs that are offline now are marked too: the pass reads
-- them once they are back. No table changes.
UPDATE assets SET facts_read=2
 WHERE facts_read=1 AND lens='' AND (lens_import IS NULL OR lens_import='');
PRAGMA user_version=40;

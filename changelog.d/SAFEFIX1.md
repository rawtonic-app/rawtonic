### Fixes

- Library copies keep the right XMP edits for each photo, including RAW and JPEG pairs.
- Resuming an interrupted export completes missing mask files without duplicating the photo.
- Moving a photo onto another hard link now stops before either catalog entry can lose ratings or albums.
- Editing a JPEG beside a linked RAW keeps the RAW photo’s XMP edits intact.
- If Undo cannot put every file back, it now tells you which step failed.
- Saving edits keeps metadata another writer just saved in the same catalog.
- Photos whose names differ only in capitalization keep separate XMP files where the drive allows it.
- Edits made while an XMP file is being written stay marked for the next sync.

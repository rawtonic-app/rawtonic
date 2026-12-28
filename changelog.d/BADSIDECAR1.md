### Fixes

- Saved edits that are there but cannot be read (a file cut off by a sync, no permission, a network drive that fails for a moment) are no longer taken for "no edits". For photos outside a library, the next edit, paste, rating or keyword replaced that file, and with it whatever could still be rescued. Rawtonic now says which file it is, shows the photo without its edits and writes nothing over it; the other photos of a batch are still changed.

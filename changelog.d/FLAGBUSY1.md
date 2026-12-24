### Fixes

- Flags set while Rawtonic is still reading newly added photos were sometimes refused with "database is locked" and lost. They now wait for the other work and are saved. The same goes for text fields such as title and copyright, and for adding photos to albums, removing them, and moving or deleting albums. If the library stays busy for more than five seconds, Rawtonic still reports that the change was not saved.

### Fixes

- The Library shows pasted settings on many photos sooner. On an M4 Pro, a repeated paste onto 31 photos took 3.7 instead of 5.4 to 5.8 s with one recipe and 2.2 instead of 3.8 s with another, until the last picture was made. Each picture now starts as soon as its own settings are saved, and with more than 8 GB of memory the app keeps the decoded photos in view ready. The finished pictures are identical byte for byte. The first paste after the start takes as long as before.
- When settings change again while Library pictures are still being made (a second paste, an undo, a slider), an older picture can no longer replace the newer one.

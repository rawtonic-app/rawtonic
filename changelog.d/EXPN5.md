### Fixes

- Command-line export with "Replace if changed": **the list of your libraries is read when the export starts, before the run is set up**, so a library that is opened while the export is being prepared is respected even when it leaves the list again before the next read. A photo of a library is also recognised when its camera JPEG is reached through another path (a folder mounted twice, a hard link), and when the list of your libraries disappears during a long export, the file is kept instead of being replaced. No exported file changes.

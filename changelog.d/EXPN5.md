### Fixes

- Command-line export with "Replace if changed": **the list of your libraries is now read when the export starts, not after the batch was prepared.** A library that was open at that moment is respected for the whole run, also when it leaves the list again while the export is being set up. A library's camera JPEG is recognised as well when it is reached through another path under its own name (a folder that is mounted twice, a hard link), and when the list of your libraries disappears during the export, the file is kept instead of being replaced. No exported file changes.

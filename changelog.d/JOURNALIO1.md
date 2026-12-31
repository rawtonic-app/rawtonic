### Fixes

- Windows: after "Save & Relaunch", the new start now waits for the old one to close (up to 5 seconds) before opening its databases. This addresses an occasional "disk I/O error" from the file operation journal.

### Fixes

- Windows: after "Save & Relaunch" the new start no longer fails now and then to open the file operation journal ("disk I/O error"). It now waits for the old instance to end, and no file operation runs on a journal that could not be recovered.

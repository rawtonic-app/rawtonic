### Fixes

- Coming back in Develop to a large RAW left right after an edit is usually quicker: Rawtonic finishes its tone measurement in the background once the app is quiet and reuses it. If you come back before that, the switch still waits for it once. A photo switch also gets its turn sooner while the grid tile of the photo edited before is measured.

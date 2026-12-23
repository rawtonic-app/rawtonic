### Fixes

- Coming back in Develop to a large RAW left right after an edit reuses its tone measurement when Rawtonic has finished it in the background meanwhile, instead of always measuring again. Before that, the switch still waits for it once. While the grid tile of the photo edited before is measured, the next photo can take its turn between the steps.

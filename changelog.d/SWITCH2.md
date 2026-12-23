### Fixes

- Coming back in Develop to a large RAW left right after an edit reuses its tone measurement when Rawtonic has finished it in the background meanwhile, instead of always measuring again. Before that, the switch still waits for it once. While the grid tile of the photo edited before is measured, the next photo can take its turn between the steps.
- Moving another slider while the grid tile of the last edit is still being drawn no longer waits for that tile's measurements. Measured on a Mac at Fit for Shadows to Contrast and Rotation to Offset X: at most 7 ms slower than in beta.4, before up to 87 ms.

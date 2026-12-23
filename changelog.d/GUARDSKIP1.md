### Fixes

- On RAW edits with lowered Highlights or raised Shadows, Rawtonic measured the photo after each edit to keep halos and spots away, also where that measurement changed nothing in our tests. It now measures only when Highlights are lowered together with a raised Exposure or a changed white balance or camera profile. The other edits skip that wait: on one 24-megapixel RAW on an M5 Pro, the final picture came 11 instead of 55 ms after letting go of Highlights and 12 instead of 89 ms after Shadows.

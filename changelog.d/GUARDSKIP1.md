### Fixes

- On RAW edits with lowered Highlights or raised Shadows, Rawtonic measured the photo after each edit to keep halos and spots away, also where that measurement never changed the picture. It now measures only when Highlights are lowered together with a raised Exposure or a changed white balance or camera profile. The other edits skip that wait and look the same.

### Fixes

- **Slider keys on Linux: a held letter no longer starts a new hold after Ctrl ended it.** If you pressed Ctrl while holding a slider key (for example Q) and kept holding the letter, the key's auto-repeat started a new hold on Linux (X11), so the arrow keys changed Exposure instead of zooming. The letter now has to be let go and pressed again to start a hold.

### Fixes

- macOS: **after leaving the photo-only full screen (F) the photograph is fitted to the window again.** In about two of five tries it stayed at the larger full-screen size, because macOS dropped the last redraw while the window was still animating. The display now redraws once the window is visible again.

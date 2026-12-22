### Fixes

- On Linux, and on macOS and Windows with Direct WGPU Render off, letting go of a tone, geometry or lens slider on a new RAW edit no longer waits until the app has measured the photo's tones: the photo shows at once as it looked while dragging, and the final fine-tuning follows a moment later. The same holds zoomed in between the fitted view and 100 %.
- The first time you lower Highlights or raise Shadows on a photo, the photo no longer waits for that measurement either. The first move of Whites or Blacks still does.
- With the Crop panel open on Linux, or with Direct WGPU Render off, the geometry and lens sliders no longer measure the photo's tones again on every step of a drag.

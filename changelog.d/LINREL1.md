### Fixes

- On Linux, and on macOS and Windows with Direct WGPU Render off, a new RAW edit no longer has to measure the photo's tones before its preview is rendered after you let go of a tone, geometry or lens slider. The preview first keeps the tones of the drag, and the measurement follows in the background.
- The first time you lower Highlights or raise Shadows on a photo, the preview is rendered before that measurement too. The first typed value of Whites or Blacks still waits for it.
- With the Crop panel open on Linux, or with Direct WGPU Render off, geometry and lens sliders no longer measure the photo's tones again on every step of a drag.

### Fixes

- On Linux, and on macOS and Windows with Direct WGPU Render off, the app no longer measures the photo's tones before it shows the photo after you let go of a tone, geometry or lens slider on a new RAW edit. The photo shows as it looked while dragging, and the final fine-tuning follows. Measured on Linux with an NVIDIA RTX 3080.
- The first time you lower Highlights or raise Shadows on a photo, that measurement also follows after the photo is shown. The first typed value of Whites or Blacks still waits for it.
- With the Crop panel open on Linux, or with Direct WGPU Render off, geometry and lens sliders no longer measure the photo's tones again on every step of a drag.

### Fixes

- On Windows computers with AMD graphics, measuring a photo for Shadows, Highlights, Whites and Blacks now reuses the shader its preview already has. Before, raising Shadows on a new raw edit asked for a shader over the app's size limit for these drivers and stopped the preview and every export with "This photo's edits are too complex for this graphics chip's driver".

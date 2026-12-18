### Fixes

- On Macs with macOS 15 or later, the photo processing is now compiled so that invalid in-between values (such as zero divided by zero) are kept instead of being optimised away by the graphics driver. This may help against the black preview with coloured blocks reported on an M1 Mac after changing Exposure on dark photos. Photos can look very slightly different in single pixels.

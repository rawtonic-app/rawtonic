### Fixes

- On Macs with macOS 15 or later, invalid in-between values in the photo processing (such as zero divided by zero) are now kept and handled as the floating-point standard defines, instead of depending on how the graphics driver optimised the code. This may help against the black preview with coloured blocks reported on an M1 Mac after changing Exposure on dark photos. Photos can look very slightly different in single pixels.

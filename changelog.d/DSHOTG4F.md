### Fixes

- **The native multi-photo view handles moves between displays of different scales.** Each layout carries the scale of its cells, so the native view can place them even when the editor placement arrives separately. Covered by regression tests for the page-size calculation and message payload. The move was not tested on physical displays.

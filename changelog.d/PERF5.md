### Highlights

- Refine Edge, preview preparation and large selections need less CPU time. On Linux, Refine Edge at a 16-pixel radius took 57 ms before and 31 ms after on the same test photos and compiler settings. In focused tests, preparing an edit with 28 MB of AI bitmap and depth data went from 16 ms to under 0.01 ms, and filtering 12,000 library rows for 5,000 selected paths went from 116 ms to 0.70 ms. All 13 full-resolution test exports and their mask bitmaps matched byte for byte.

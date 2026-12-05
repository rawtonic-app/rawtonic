### Fixes

- **An object click plans memory for the photo's full-size working copy it may rebuild.** On a photo whose object encoding was already made, a click could build the photo's full-size working copy again (about 290 MB for a 24 MP photo) without telling Rawtonic's memory planner; it now reserves it. A click on a photo still loading now waits for the photo to finish loading before it plans its memory, so the photo's size is known. A click is still never refused, and the selection itself does not change.

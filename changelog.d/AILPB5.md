### Fixes

- Computers with little memory: **a batch export started while the app prepares an AI model or a photo in the background no longer runs all its photos one at a time.** The export counted only the memory free at its start, while that background work briefly held some of it; it now counts the memory that background work gives back when it ends, so the batch can export two photos at once as it does when started a few seconds later. Each photo still starts only when there is memory for it.

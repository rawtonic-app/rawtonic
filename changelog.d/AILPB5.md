### Fixes

- Computers with little memory: **a batch export started while the app prepares an AI model or a photo in the background can now export two photos at once when memory allows it.** The export counted only the memory free at its start, while that background work briefly held some of it; it now also counts the memory that background work gives back when it ends. Each photo still starts only when there is memory for it, so with too little memory photos still run one at a time.

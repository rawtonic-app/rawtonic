### Fixes

- Windows, computers where AI selections and exports take turns (integrated AMD graphics): **an export's graphics setup now always waits for free memory beside an AI model the app prepares in the background.** When the export's first photo reached its render before the setup made ahead had started (it waits for running shader compiles), that photo set up the graphics itself (about 400 MB) without checking for room. It now sets them up the same way, waiting for room as the setup made ahead does; without such a preparation nothing waits.

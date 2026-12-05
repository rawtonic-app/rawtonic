### Fixes

- Windows, computers where AI selections and exports take turns (integrated AMD graphics): **when an export's first photo is ready before the export has set up its graphics, it now waits for free memory for them beside an AI model the app prepares in the background**, as the setup made ahead already did. Before, that photo set up the graphics itself (about 400 MB) without checking for room. Without such a preparation nothing waits.

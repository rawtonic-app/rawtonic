### Fixes

- Command-line export with "Replace if changed": **the list of your libraries is now read again right before a file is replaced, not only when the export starts.** A library opened, or given the output folder, during a long export is now respected, and a photo of it is kept as the app does. If the list cannot be read, only the libraries known at the start are checked, and the export says so.

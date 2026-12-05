### Fixes

- **"Replace if changed" no longer overwrites an earlier export you edited while the new one was rendering.** If you opened the previous JPEG in Develop and saved an edit (or added it to a library) during a long export, such as one with Super Resolution, the export replaced the file under your edit, because it checked for edits only before rendering. It now checks again right before replacing; the export of that photo then stops with a message and leaves the edited file as it was, and exporting again keeps both files.

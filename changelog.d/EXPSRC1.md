### Fixes

- If the drive with the originals is disconnected during an export, photos already in progress are no longer written without their camera data or at another brightness and counted as exported. They fail with the message that the original cannot be found, no file is left behind, and Try again exports them once the drive is back. The same holds for an original that is replaced by another file during its export.
- A photo whose saved edits are there but damaged or unreadable now fails to export with a message, instead of being exported as if it had no edits. This applies to the app and the command line.

### Fixes

- On a Mac, a drive formatted as exFAT that filled up during an export or an import could keep a cut-off file under the final name, and Try again put the good one beside it as "_1". A photo is now either there complete or not at all, also when the drive is pulled out, and Try again uses the planned name. Files are no longer written twice on such drives, so exports and imports also need less free space there.
- On a Mac, photos on an exFAT drive that had no XMP file yet never got one and stayed at "XMP not updated". They get it now, and photos an earlier version left that way get theirs the next time the library is opened.

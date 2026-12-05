### Fixes

- In the import dialog the example file name of a RAW+JPEG pair now uses the RAW, as the import names the pair, even when the JPEG is shown first. Looking at a photograph in Develop no longer lets a card's capture-time reading go on after an import has started or the card is ejected, and Eject waits for the file that reading has open (at most five seconds, so a stalled card cannot hold it; files other programs have open still make the system refuse).

### Fixes

- On Linux, updated the library Rawtonic uses for D-Bus, the message service it needs to pass a second start on to the open window. In the old version, a message from another program could end Rawtonic's connection to that service or use up its memory (RUSTSEC-2026-0740).

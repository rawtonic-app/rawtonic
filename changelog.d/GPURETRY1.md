### Fixes

- If Rawtonic was ended by force or crashed while it was still preparing the graphics, and no other graphics backend can start on that computer, the next start now tries the usual one again by itself, so photos can be developed and exported at once instead of only after another restart. If that attempt crashes too, the start after it stays without graphics, with the message and the reset button as before.

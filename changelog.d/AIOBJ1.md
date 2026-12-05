### Fixes

- **A click or box for an object selection now counts all the memory it uses.** On a photo whose object encoding was already made, a click could build the photo's full-size working copy again (about 290 MB for a 24 MP photo) without telling Rawtonic's memory planner, and a click on a photo still loading planned its memory before the photo's size was known. The click now waits for the photo to finish loading, then reserves that working copy too. A click is still never refused, and the selection itself does not change.

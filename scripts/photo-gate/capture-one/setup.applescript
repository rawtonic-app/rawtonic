-- Run only after permission to operate the foreground Capture One process.
-- Args: process ID and the absolute path (with trailing slash) of the
-- gatec1 scratch session folder containing Capture/ and Output/.
on run argv
  set expectedPID to item 1 of argv as integer
  set scratchFolder to item 2 of argv
  tell application "System Events" to set inFront to frontmost of (first application process whose unix id is expectedPID)
  if not inFront then error "Capture One is not in front"
  with timeout of 15 seconds
    tell application "/Applications/Capture One.app"
      if version is not "16.6.6.9" or (count of documents) is not 1 then error "Unexpected Capture One state"
      set d to document "gatec1.cosessiondb"
      set actualFolder to folder of d
      if (my folderPath(actualFolder)) is not scratchFolder then error "Wrong session folder"
      set c to collection "Capture" of d
      set synchronizing of c to true
      if exists (recipe "GATEC1 16.6.6.9" of d) then error "Scratch recipe already exists"
      set r to make new recipe at d with properties {name:"GATEC1 16.6.6.9"}
      tell r
        set output format to TIFF
        set bits to 16
        set TIFF compression to Uncompressed
        set color profile to "sRGB Color Space Profile"
        set scaling method to Long_Edge
        set scaling unit to pixels
        set primary scaling value to 1200
        set root folder type to output location
        set output sub folder to "gatec1-16.6.6.9"
        set output name format to "[Bildname]"
        set sharpening to no output sharpening
        set include GPS to false
      end tell
      return {output format, bits, color profile, scaling method, scaling unit, primary scaling value, root folder type, output sub folder, output name format} of r
    end tell
  end timeout
end run

on folderPath(theFolder)
  return POSIX path of theFolder
end folderPath

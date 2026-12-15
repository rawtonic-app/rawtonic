-- Run only after permission to operate the foreground Capture One process.
-- Args: process ID, absolute gatec1 session folder with trailing slash,
-- edit (def, exp+2, hl-100, sh+100), and photo ID (empty for all).
on run argv
  set expectedPID to item 1 of argv as integer
  set scratchFolder to item 2 of argv
  set editName to item 3 of argv
  set onlyPhoto to item 4 of argv
  if editName is not in {"def", "exp+2", "hl-100", "sh+100"} then error "Unknown edit"
  my checkForeground(expectedPID)
  with timeout of 15 seconds
    tell application "/Applications/Capture One.app"
      if version is not "16.6.6.9" or (count of documents) is not 1 then error "Unexpected Capture One state"
      set d to document "gatec1.cosessiondb"
      set actualFolder to folder of d
      if (my folderPath(actualFolder)) is not scratchFolder then error "Wrong session folder"
      set outputFolder to output of d
      if (my folderPath(outputFolder)) is not (scratchFolder & "Output/") then error "Wrong output folder"
      set r to recipe "GATEC1 16.6.6.9" of d
      if output format of r is not TIFF or bits of r is not 16 or primary scaling value of r is not 1200 then error "Wrong recipe"
      set output sub folder of r to "gatec1-16.6.6.9/" & editName
      set existing files of r to skip
      set targets to {}
      set readings to ""
      repeat with im in images of collection "Capture" of d
        set rawPath to path of im
        if rawPath does not start with (scratchFolder & "Capture/") then error "RAW outside the scratch Capture folder"
        set rawName to name of im
        if onlyPhoto is "" or rawName starts with (onlyPhoto & ".") then
          if (count of variants of im) is not 1 then error "Expected one variant per RAW"
          my checkForeground(expectedPID)
          set v to first variant of im
          reset adjustments v
          set a to adjustments of v
          if editName is "exp+2" then set exposure of a to 2
          if editName is "hl-100" then set highlight adjustment of a to -100
          if editName is "sh+100" then set shadow recovery of a to 100
          set readings to readings & rawName & tab & (exposure of a) & tab & (highlight adjustment of a) & tab & (shadow recovery of a) & linefeed
          set end of targets to contents of v
        end if
      end repeat
      if (count of targets) is 0 then error "No scratch variants to export"
      my checkForeground(expectedPID)
      if version is not "16.6.6.9" then error "Wrong Capture One version before export"
      if (count of targets) is 1 then
        set jobID to process (item 1 of targets) recipe (name of r)
      else
        set jobID to process targets recipe (name of r)
      end if
      if jobID starts with "ERROR" then error jobID
      return jobID & linefeed & readings
    end tell
  end timeout
end run

on checkForeground(expectedPID)
  tell application "System Events" to set inFront to frontmost of (first application process whose unix id is expectedPID)
  if not inFront then error "Capture One is not in front"
end checkForeground

on folderPath(theFolder)
  return POSIX path of theFolder
end folderPath

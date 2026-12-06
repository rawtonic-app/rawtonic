# Privacy

Rawtonic is a desktop app. Photos, catalogs, sessions and edits stay on
your computer and in the folders you choose. Rawtonic has no accounts or
telemetry, and its makers receive no data from it unless you send a report
yourself or switch on anonymous usage statistics (both below). Releases up to
0.1.0-alpha.17 let a bundled component, Microsoft's ONNX Runtime, report
usage data to Microsoft (see *ONNX Runtime* below).

## Update checks

At startup, Rawtonic checks for new releases at most once every 24 hours.
This is on by default and is its only automatic network access, apart from
the usage statistics if you switch them on (below). Turn off
“Check for updates at startup” in Preferences → General to stop it. “Check now”
requests a check even when the startup check is off. Inside a Flatpak neither the startup check nor “Check now” sends anything: Flatpak delivers the updates.

On Windows the same notice comes before the first check: the installers
(NSIS and MSI) show it on their first page, and a copy no installer introduced
(the portable zip, a silent install) shows it once on its first start. Nothing
goes online before it was shown; the portable copy waits until you close it.

Each check sends one GET to GitHub's public Releases API for
`rawtonic-app/rawtonic`, considering the ten most recent releases. GitHub receives your IP address and a User-Agent of
`Rawtonic/<version>`; no cookies, identifiers, photos, paths or settings are sent.
Requests time out after 10 seconds; failures count toward the 24-hour interval.
Startup failures are silent; a failed manual check shows a short message. Alpha/beta builds include pre-releases; stable builds ignore
them by default. “Download” opens the installer for your computer in your
browser, which downloads it from GitHub; Rawtonic picks it from the file names in
the same response, using only its own build, processor and, on Linux,
`/etc/os-release`, and opens the release page when no file fits. “What's new”
shows the release notes from the same response; pictures and other remote
content in them are not loaded, and links open in your browser. The “What's new”
shown once after an update comes from the notes bundled with the app and needs
no network access.

### Install update

From the release that introduces it on, the notice offers **Install update**
when that release carries an update package for your copy (macOS app, Linux
AppImage, Windows per-user setup). Nothing is downloaded before you click it,
and the startup check above sends nothing more because of it. After the click,
Rawtonic fetches that release's own `latest.json` from the release's files on
GitHub (`github.com`, which redirects to GitHub's file hosts such as
`release-assets.githubusercontent.com` or `objects.githubusercontent.com`), then
downloads the package it names from the same release. GitHub receives your IP
address and a User-Agent of `Rawtonic/<version>`; no cookies, identifiers,
photos, paths or settings are sent, and redirects to other hosts are refused.
The package is installed only if it carries the signature of Rawtonic's own
update key for exactly that version; otherwise it is discarded. It replaces the
app only when you choose **Restart now**, after your edits are saved; catalogs,
sessions, settings and photos are not touched. Copies installed for all users
(the Windows MSI), the portable zip, Linux packages other than the AppImage and
releases without an update package keep the browser link instead.

## Windows web view

Rawtonic turns off WebView2's background connections to Microsoft's
configuration and component-update services. Windows itself may look up a proxy
configuration (WPAD) on the local network.

## Other network access

Rawtonic otherwise goes online only when you ask it to:

- **AI models.** The first time you use an AI tool (masks, depth-based Relight, AI Denoise,
  object removal, automatic keywords, Check eyes), Rawtonic downloads that tool's model
  from Rawtonic's model pack on GitHub (github.com/rawtonic-app/models)
  and checks its SHA-256. GitHub sees your IP address, as with any
  download. Adding a Relight light starts local depth analysis and downloads the
  depth, face, subject and sky models if they are not installed yet, and for
  photos with people the people-normal model. Content search (the Library search
  box's *Content* mode) downloads its model (1.5 GB, or 1.2 GB when automatic
  keywords already installed the image model) only when you click *Download
  search model* (or, in the Library's Culling panel, *Find misfires and
  documents*, which downloads the same model); it then reads what your
  library's photos show from their thumbnails on your computer and keeps
  that, and the misfire and document scores made from it, in the library's
  catalog.
  On a Mac, object selections also use a faster version of their image
  encoder (128 MB). It downloads only when you make an object selection (a
  click or a box on the photo), also when the earlier version is installed,
  and is then prepared in the background; opening a photo or an existing
  object selection fetches nothing for it.
  On computers with up to 16 GB of memory that run AI on the processor, Subject
  and Background selections use a memory-saving version of the Subject model
  (470 MB). It downloads the first time such a selection is computed, as the
  usual version did: when you make one, also when its mask was already
  computed ahead of your click, and when a photo with a not yet computed one
  (pasted, synced, from a preset) opens. Where the usual version is installed
  it downloads in the background while the installed version keeps working,
  also when you open the masking tools, pick Sky, or make an object selection
  (a click or a box on the photo), so that it is ready before your next Subject
  selection. Opening the masking tools fetches the upgrade only when the usual
  Subject model is already installed. Hovering over the tools or keeping them
  open as you switch photos does not start this download. A Sky layer computed
  when you open a photo, apply a preset, or paste or sync settings may download
  the Sky model it needs.
  The Landscape mask downloads its model (119 MB) only when you open a Landscape
  mask's settings in Develop. Until then a Landscape layer that was pasted, synced
  or came with a preset stays without its mask (opening its photo downloads
  nothing), and exporting that photo stops with a message to open the mask's
  settings.
  The face retouch's Eyes and Teeth download their eye and teeth model
  (57 MB) only when you click *Download eye and teeth model* under Eyes in
  the Retouch panel (or apply a face retouch with Eyes or Teeth to other
  selected photos); until then those sliders wait and nothing is fetched.
  Ticking Super Resolution in the Export dialog (or opening the dialog with a
  preset that has it) downloads its model if it is not installed yet, on
  Windows and Linux with GPU AI on also its 1.2 MB graphics-card version,
  where it runs on the processor its processor version (2.4 MB), and the
  files of its Fast quality (2.4 MB, on macOS with Core ML 1.2 MB), also
  when an export with Super Resolution starts from a recipe in the File
  menu or from the desktop binary's headless `export` command. The standalone
  `rawtonic` CLI uses installed model files.
  No photo is uploaded; the models run on your computer, on its
  graphics card when it can (Windows, Linux: the WebGPU plugin ships with the
  app; apart from Super Resolution's graphics-card version, using the GPU
  downloads nothing).
- **ONNX Runtime (the AI runtime).** Microsoft's ONNX Runtime, which runs
  the models, has usage reporting to Microsoft built into Microsoft's release
  libraries. On Apple silicon Macs, Linux (x86_64 and arm64) and Windows x64,
  Rawtonic ships an ONNX Runtime 1.30.0 that it builds itself from the same
  source with that reporting left out: it contains no uploader, and on Windows no
  event provider in Windows' telemetry group. On Intel Macs and Windows on
  Arm, Rawtonic still ships Microsoft's library. The GPU plugins (WebGPU on
  Windows and Linux, the optional CUDA plugin) are Microsoft's files,
  unchanged. On Linux x86_64, Microsoft's WebGPU plugin running a model in
  Rawtonic's own runtime made no address lookup or connection and wrote no
  reporting files, even with the switches below hidden; the CUDA plugin
  was not measured with it. On Windows the WebGPU plugin's event provider
  is not in Windows' telemetry group (checked in the file, not measured).
  As a second layer, Rawtonic sets the
  runtime's own switches before opening it: `ORT_DISABLE_TELEMETRY` on macOS
  and Linux, and `ORT_RUNNING_UNIT_TESTS` on Windows. On macOS and Linux,
  the switch prevents the uploader from starting. In CPU tests on both
  platforms we observed no address lookup or connection. In Linux tests
  running a model on each of the WebGPU and CUDA plugins we also observed
  no address lookup, connection or new ONNX Runtime reporting files.
  On Windows, the runtime source shows that the switch prevents registration
  of the event provider. Windows measurement is pending.
  Releases up to 0.1.0-alpha.17 did report: on Linux
  (from 0.1.0-alpha.2) and Apple silicon Macs (from 0.1.0-alpha.12) the
  runtime uploaded runtime and system details (OS version, CPU, cores,
  memory), a hashed device ID, and per AI model its file name, hashes,
  hardware and run statistics to `mobile.events.data.microsoft.com`; on
  Windows (from 0.1.0-alpha.10) it wrote similar reports, including the GPU
  plugin's full path, to Windows' event tracing, from which Windows'
  diagnostic data service could send them under your Windows diagnostic data
  setting. Never photos or their paths (details in the changelog). On macOS
  and Linux the runtime kept a device ID and unsent reports in
  `~/Library/Application Support/Microsoft/DeveloperTools/.onnxruntime`
  (macOS) or `~/.cache/Microsoft/DeveloperTools/.onnxruntime` (Linux); other
  programs using ONNX Runtime share that folder, so Rawtonic leaves it, and
  you may delete it.
- **Map.** In the Library's EXIF tool, "Show on map" loads a map of the photo's
  GPS position from openstreetmap.org, which then learns that position and
  your IP address. Nothing is loaded until you click.
- **Links** in the app open in your browser.
- **WebView2 runtime missing (Windows).** If Microsoft's WebView2 runtime is
  not installed (the portable zip does not set it up; the installers do),
  Rawtonic says so in a message box before it opens a window. Only if you
  choose "Yes" there, your browser opens Microsoft's WebView2 page
  (developer.microsoft.com), which then sees your IP address; Rawtonic
  itself downloads nothing.

Tethered shooting talks to the camera over its USB cable only; Rawtonic's
copy of the camera library is built without its network (Wi-Fi/PTP-IP)
driver. The camera test in the tether panel sends its report only when you
choose to (below).

Exported files carry the metadata you choose to keep. Under the explicit
[maintainer decision](docs/decisions/0018-export-rights-retention.md), stripped
exports, including existing strip recipes, retain creator, copyright and usage
terms. Creator contact details (email, phone, website, street address, city,
region, postal code and country) are omitted by default. In Export > Metadata,
"Include creator contact details" explicitly retains them when other metadata
is stripped; both CLIs offer `--keep-creator-contact`. GPS, camera and serial
fields are stripped. Rawtonic's creating-tool name is written. A photo with
areas made by a generative AI tool also records that fact (IPTC Digital Source
Type), as the EU AI Act requires.

**Provenance (C2PA), off by default.** With Export > Provenance (C2PA) on, each
JPEG, PNG, TIFF, WebP, AVIF or JPEG XL (not mask images exported to their own files) carries a signed manifest: Rawtonic's name and version, the file
name and type of the photograph it was developed from, the kinds of edits
(opened, tone and colour, cropped, rotated, local adjustments, retouching,
resized, border or watermark) and each area a generative model made, and,
only if you tick it, the photo's creator as author. From the photo: no
thumbnail or pixels of the original, no slider values, no location, no account. The manifest also
holds your signing certificate, readable by everyone who gets the file: a
certificate made on this computer names the name you typed; an imported one
holds whatever its authority wrote into its subject (organisation, and
possibly a place or an e-mail address). The Export panel shows what goes into
the manifest, the certificate's subject included, before you export. Signing happens on this computer and sends
nothing: there is no time-stamp authority (that would send a hash of each
file to a third party; verifiers then take the certificate's validity
instead), no account and no upload. The private key stays in Rawtonic's data
folder, readable only by your user account, and is deleted when you click
*Remove signing certificate*; an imported certificate's password opens the
file once and is not kept.

## Sending reports to Rawtonic's makers

Three optional ways to send reports exist in this version. Each sends only
when you click Send after seeing exactly what goes out ("Review what will be
sent"; you can go back and change or remove parts), through Rawtonic's own
small relay service (`relay.rawtonic.cc`, run on Cloudflare; design:
`docs/decisions/0017-contribution-channels.md`), without an account. Rawtonic
tries to remove paths, your user and computer name, serial numbers, e-mail
and IP addresses and GPS positions from the text first; this is best effort,
so check the text you see. The relay files each report privately for
Rawtonic's makers (an issue in a private GitHub repository, a screenshot or
photo file in private storage), keeps no IP address, and deletes reports
with their files after 90 days.
After sending you see a report id: "Delete this report now", or an e-mail
with the id to hello@rawtonic.cc, deletes the report at any time. Cloudflare
sees your IP address like any web host. Builds made without the relay cannot
send at all; their dialogs offer only the two ways below.

Every report dialog can also "Copy report" (to paste where you like; nothing
is sent) or "Open on GitHub": it first shows the exact title and text, then
your browser opens GitHub's public issue form with them in its link (no
screenshot or photo file), so GitHub receives that text when the page loads. Nothing is
filed until you submit it there with your own GitHub account.

- **Report a problem** (Help menu on macOS, the "…" menu in Library and
  Develop): the text you write, plus, each switchable: system details
  (graphics card), the last 200 lines of Rawtonic's log (editable), the
  camera make, model and file type of the open photo, a screenshot of
  Rawtonic's window (macOS; off unless you tick it), and the photo's file
  itself (off unless you tick "Attach the photo file"). An attached file is
  uploaded unchanged, with all its metadata — the date, the camera's serial
  number, a GPS position if one was recorded — and may show people; it is
  used only to find the problem, never published, and deleted with its
  report. Rawtonic's
  version, your operating system and its version, and the processor type are
  always included. The screenshot is taken when the dialog opens and is kept
  only in memory.
- **Crash report on the next start.** When Rawtonic stops because of an error
  in its own code (a Rust panic) or a fatal error signal, it keeps a crash
  record on your computer, in its settings folder (`crash-reports`): the
  version, operating system, graphics card, the error message and the place
  in the source code where it happened (the message can be corrected before
  sending), the names of the functions that were
  running with their source file names (no folders), the step of the start
  Rawtonic was in (such as "window" or "GPU device on vulkan"), and the last
  200 lines of the log of that run, with the same removal of personal data.
  On Windows, when Rawtonic ended without such an error (an access violation,
  a stack overflow or an abort in native code, often a graphics driver), the
  next start reads Windows' own entry for that crash of Rawtonic from the
  Windows Application log (only "Application Error" entries for Rawtonic's
  program and that run's process) and keeps the exception code and the file
  name and offset of the module where it happened (no folders). Windows
  writes that entry a few seconds after the crash, so when the next start
  does not find it yet, Rawtonic keeps that run's start time, process
  number, start step, version and graphics card in
  `crash-reports/lost-runs.json` and looks again at the following starts, at
  most three times and for at most seven days; then they are deleted. A
  quit forced from outside or a power loss leaves no record. An error early
  in the start, before Rawtonic has read its settings, is noted in the same
  folder when it exists from an earlier start (not after "Never"). At the
  next start Rawtonic asks once per crash whether to send it. "Not now" keeps the record
  (you can still send it from "Report a problem"), "Never" deletes all
  records and stops recording at once (Preferences → General turns it back
  on).
  Records are deleted after they are sent or after 30 days.
- **Camera test result** (tether panel → Camera test… → Send result…): the
  test's report — camera model and firmware, system, Rawtonic version,
  camera driver and each step's result and timings; no serial number, file
  names, folders, user name or photos — with Rawtonic's version, your
  operating system and its version and the processor type. Its GitHub form is
  the public camera report form, with the report filled in.

**Help support this camera.** When Rawtonic cannot develop a RAW file (an
unsupported camera or RAW mode), it offers a short guide to sharing a sample
on raw.pixls.us, a public collection of RAW samples that open-source decoders
learn new cameras from. Rawtonic sends nothing there: its buttons open
raw.pixls.us's pages in your browser, and you upload the file there yourself
under that site's terms (samples there are public, CC0). A RAW file keeps its
metadata, such as the date, the camera's serial number and a GPS position if
one was recorded. The same guide can open "Report a problem" for that file
instead.

## Anonymous usage statistics

Off unless you switch on "Send anonymous usage statistics once a week" in
Preferences → General. While it is on, Rawtonic keeps on your computer (in its
settings folder, `usage-stats.json`), per calendar week (ISO week, UTC), only:
the camera makes and models of the photos you opened, each once (no counts),
only for bodies on the camera list of Rawtonic's RAW decoder and by the name
that list gives (a name a file's metadata was edited to carry is not kept);
which tools from a fixed list you used at all (yes or no — no counts, values,
times or photos); Rawtonic's version, your operating system and its version,
the processor type and the maker of your graphics card (Apple, AMD, Intel,
NVIDIA, Qualcomm or other). At the first start of a later week Rawtonic sends
each finished week at most once to its relay (`relay.rawtonic.cc`), about
30 seconds after the start (a week that could not reach the relay at all is
tried at the next start); a week not sent within two weeks of its end is
deleted unsent. A send carries no id, no session or install number, and no time finer
than the week. The relay only adds one to a counter per value (for example
"camera Sony ILCE-7M3, week 43") and keeps neither the send itself nor your IP
address, and its makers see a value only when at least ten sends counted it
that week. This limits what is kept; it does not make a send anonymous in
transit: Cloudflare, which runs the relay, sees your IP address like any web
host, and an unusual combination of cameras and system could stand out
there. "Show what is sent" in Preferences
shows every week waiting to be sent at any time, in plain words or as its
exact data, and the last one sent. Switching it off deletes everything kept and drops a send under
way (data already handed to the network at that moment may still arrive);
nothing more is sent, and switching it on again starts from nothing kept. If
the choice or the deletion cannot be saved, Preferences says so. Statistics cannot be deleted one by one afterwards, as they are only
counters.

RAW sample uploads to Rawtonic are not part of this version.

Questions: open an issue at https://github.com/rawtonic-app/rawtonic.

The local app log keeps the current session and four previous sessions
(`app.log`, `app.1.log` through `app.4.log`). These archives stay on your
computer; reports include only the scrubbed tail shown in the review dialog.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/rawtonic-horizontal-colour-on-dark.svg">
    <img src="docs/brand/rawtonic-horizontal-colour.svg" alt="Rawtonic" width="360">
  </picture>
</p>

<p align="center">
  A free, open-source <b>RAW developer</b> for photographers.<br>
  <b>Ingest → select → develop → retouch → deliver</b>, on your own Mac, Linux or Windows PC, with your originals left untouched.
</p>

<p align="center">
  <a href="https://github.com/rawtonic-app/rawtonic/releases"><img alt="Release" src="https://img.shields.io/github/v/release/rawtonic-app/rawtonic?include_prereleases&label=release&color=e8590c"></a>
  <img alt="Status: beta" src="https://img.shields.io/badge/status-beta-e8590c">
  <img alt="Platform: macOS Apple Silicon (Intel experimental), Linux x86-64 and Windows x64 (unsigned)" src="https://img.shields.io/badge/platform-macOS%20Apple%20Silicon%20(Intel%20experimental)%20%C2%B7%20Linux%20x86--64%20%C2%B7%20Windows%20x64%20(unsigned)-1f6feb">
  <img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-blue">
</p>

<p align="center">
  <a href="#download"><b>Download</b></a> ·
  <a href="#from-card-to-client">Workflow</a> ·
  <a href="#what-it-does">Features</a> ·
  <a href="#keyboard">Keyboard</a> ·
  <a href="#bug-reports--feedback">Feedback</a> ·
  <a href="#license">License</a>
</p>

<p align="center">
  <a href="docs/images/readme-develop.jpg">
    <img src="docs/images/readme-develop.jpg" alt="Rawtonic Develop: a Dolomites landscape with sky and foreground layers, white balance and exposure controls, histogram and filmstrip" width="860">
  </a>
</p>

> [!WARNING]
> **Rawtonic is a beta.** With it the alpha series ends and Rawtonic is meant for everyday work, but features are still missing and you will run into bugs; the ones we know of are listed under [Status and known limitations](#status-and-known-limitations). Keep your originals backed up, as with any new software. Rawtonic never changes your RAW files: edits live beside them, in a library database and XMP sidecars.

## About

Most serious RAW software now comes with a subscription, a cloud account or both, and the free alternatives are capable but rarely feel at home in a paid shoot. I wanted a RAW developer that holds its own against the big professional editors in image quality, speed and workflow, and that I own outright. So I am building one, and sharing it.

Rawtonic is a one-person project that I work on in my spare time. Some weeks a lot happens, and sometimes it takes a while until the next release or a bug fix. Thanks for your patience, and for every bug report: they decide what gets fixed first.

### How it's built

Rawtonic is vibe-coded: almost all of its code is written by AI coding agents (Claude and Codex) working under my direction. I decide what gets built and how it should behave, and I test it on my own photographs and hardware. What keeps that honest:

- **A second model reviews code changes** before it is merged into `main` (`scripts/review.sh`), on top of the automated checks (`scripts/check.sh`).
- **Changes to saved edits are stated.** Until 1.0, an update can change how saved edits look. The [changelog](CHANGELOG.md) names what changes under “Changes to existing edits.”
- **Quality claims are measured.** Tools are compared with leading RAW editors on real photographs; where Rawtonic falls short, the gap is recorded and the tool is not called finished.
- **Your files are protected by design.** RAW files are never modified or deleted, and every file write goes through no-overwrite, atomic helpers.

## Download

Download [**Rawtonic 0.1.0-beta.8**](https://github.com/rawtonic-app/rawtonic/releases/tag/v0.1.0-beta.8) or browse [all releases](https://github.com/rawtonic-app/rawtonic/releases).

Rawtonic runs on **macOS** (Apple Silicon; Intel experimental), **Linux** (x86-64) and **Windows** (x64, unsigned).

### macOS

Download `Rawtonic_0.1.0-beta.8_aarch64.dmg` for Apple Silicon (M1 and later), macOS 14 Sonoma or later. Open it and drag **Rawtonic** to **Applications**. The app is signed with an Apple Developer ID and notarized by Apple, so it opens with a double-click.

For Intel Macs there is an experimental `Rawtonic_0.1.0-beta.8_x86_64.dmg`. So far it has run only under Rosetta 2 on Apple Silicon, not on an Intel Mac; please [report](https://github.com/rawtonic-app/rawtonic/issues) how it runs on yours.

### Linux

Download `Rawtonic_0.1.0-beta.8_amd64.AppImage` for x86-64, make it executable and start it:

```sh
chmod +x Rawtonic_0.1.0-beta.8_amd64.AppImage
./Rawtonic_0.1.0-beta.8_amd64.AppImage
```

It runs on current distributions (Ubuntu 22.04 or later, Debian 12, Fedora and others with glibc 2.35 or later). If it does not start, install FUSE 2 (`sudo apt install libfuse2t64` on Ubuntu 24.04, `libfuse2` on older Ubuntu and Debian) or start it with `--appimage-extract-and-run`. The very first start can take a minute or two before the first photo appears while the graphics driver prepares Rawtonic's shaders; later starts are quick.

To update, use [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) or [Gear Lever](https://flathub.org/apps/it.mijorus.gearlever): the AppImage names its GitHub releases as its update source, and they download only the changed parts.

### Windows (unsigned)

Choose one of these downloads for Windows 10 or 11 (x64, tested on Windows 11).

- `Rawtonic_0.1.0-beta.8_x64.msi` — **the recommended download.** It installs for all users into Program Files, so Windows asks for administrator permission. If you installed Rawtonic earlier with the `-setup.exe`, uninstall that copy first in Settings → Apps and leave **Delete the application data** unticked, so your libraries, edits and settings stay; the MSI says so and stops otherwise.
- `Rawtonic_0.1.0-beta.8_x64-setup.exe` — installs for your user only, without administrator rights.
- `Rawtonic_0.1.0-beta.8_x64-portable.zip` — portable, no installation: unpack it anywhere (a USB drive works) and start `Rawtonic\rawtonic-app.exe`. It needs the Microsoft Edge WebView2 Runtime, which Windows 11 includes and Edge installs on Windows 10. Settings and libraries are kept in your user profile, not beside the app.

The downloads are **unsigned**. To check a download before running it: in PowerShell, `Get-FileHash .\Rawtonic_0.1.0-beta.8_x64.msi` (or the file you chose) must print the same SHA-256 as `SHA256SUMS-windows.txt` (upper- or lower-case does not matter). This catches download corruption; it does not verify the publisher. Uninstall an installed Rawtonic in Settings → Apps.

Rawtonic needs a GPU with a Vulkan or DirectX 12 driver; PCs with only Microsoft's software renderer are not supported yet. On a laptop with a Radeon 680M integrated GPU, the first use of some slider combinations took a little over a minute to compile graphics pipelines with AMD’s Windows driver, and exporting two photos at a time used more memory than exporting one at a time.

#### If Windows blocks the download

Unsigned programs from a new publisher are often held back by the browser, Microsoft Defender or SmartScreen, although nothing is wrong with them. Before each release, every download is scanned with Microsoft Defender (freshly updated signatures) on a Windows build machine; the results are in the release's build log. That is evidence, not a promise that your PC's protection agrees, so check the SHA-256 as above before you allow a file.

1. **The browser holds it back.** Edge: open Downloads (Ctrl+J), click **…** beside the file, then **Keep** → **Show more** → **Keep anyway**. Chrome: in Downloads, choose **Keep** (or **Download dangerous file**).
2. **Windows Security removed it.** Open **Windows Security** → **Virus & threat protection** → **Protection history**, select the entry for the Rawtonic file, then **Actions** → **Restore** (or **Allow**). Then check its SHA-256 with `Get-FileHash`.
3. **SmartScreen says "Windows protected your PC"** when you start it: click **More info**, then **Run anyway**.
4. **Still blocked?** Try another of the three downloads, and please [tell us](https://github.com/rawtonic-app/rawtonic/issues) which file was blocked and by what, so we can report it to Microsoft as a false positive.

The downloads will be code-signed through the SignPath Foundation programme for open-source projects once it accepts Rawtonic; the [code signing policy](docs/CODE_SIGNING.md) is prepared but not in effect yet.

### Update from inside Rawtonic

On macOS, Linux and Windows with the per-user installer, choose **Install update** in the update notice. Rawtonic checks the download's signature and installs it when you choose **Restart now**. On Windows, if you choose **Restart Anyway** during an export, the app offers to resume the export after the update. Windows copies installed with the MSI and portable copies get a download link. You can turn off the daily startup check in Settings.

### Other systems

Other systems are not supported yet; you can try to [build from source](docs/DEVELOPMENT.md).

## New in beta.8

**Before you update:** photos you started editing in beta.4 or earlier can look visibly different, even if you kept working on them later. If you need the old look of a finished photo, export it with your current version first, best as a 16-bit TIFF. More under [Changes to existing edits](CHANGELOG.md#changes-to-existing-edits).

Your edits are safer. If the edit file of a photo outside a library is damaged, or a sync service changes it while you work, Rawtonic tells you and your next edit no longer writes over it. Edits you have just made get time to be saved when the computer shuts down or you sign out. Paste, Auto and Reset reach every selected photo, even while one of them is still loading.

Upright, Vertical and Horizontal corrections from a Lightroom catalog arrive with their direction and strength, and the import lists the settings it left out. Masks, Heal, Clone and Remove stay on their subject when you change perspective or lens correction. Dragging a slider at 100 % in a large window follows your hand more closely, and a click on the photo goes to 100 % or to the zoom level you chose last.

## From card to client

### 1 · Bring the shoot in

Start a **session** for a portrait sitting, a wedding or a product shoot. **Import** copies the photographs from the card, checks every copy against the original before it counts as safe, and can write a backup to a second drive at the same time. The import dialog shows the photos in the order they were taken, under a header for each day (a click on a day's header picks all of its photos; sorting by file name is one menu away), and imports them in the order you see. You can check photos at 100 % for focus (Z or a click, real pixels, not an enlarged preview) rate them and choose which to import before anything is copied; inserting a memory card opens the import with that card, and it can be ejected once every photo is copied and verified. The card is never changed. You can also drag photographs from the Finder or your file manager straight onto the window. Besides RAW files, Rawtonic opens JPEG, TIFF, PNG, WebP, JPEG XL and AVIF, and on macOS HEIC/HEIF (iPhone `.heic`, camera `.hif`). JPEG, PNG and TIFF files with a camera RAW extension open by their contents, as do HEIF files on macOS. Shooting tethered into a folder? **Hot folder** picks up each new file as it arrives (optionally from subfolders too) and can apply a preset or the previous photo's settings, a rating and keywords straight away; it keeps watching when you reopen the session, and picks up what arrived while Rawtonic was closed.

Use a **catalog** for a growing photo collection. Imports copy into its own `Photos/year/date` folders by default; you can also keep photos in their existing folders. Albums organize photographs without moving them. Moved, renamed, added or deleted files outside Rawtonic? **Synchronize Folder** finds the changes, follows moved photos with their edits and lets you review everything before it is applied. The library menu can create a **portable copy** for another computer, make a **full verified backup**, or **restore a backup** into a new folder—including external originals and required edit resources.

**Session Folders…** sets where a session's captures, selects and exports go, inside the session folder or on another drive. **Find Duplicates** lists photos whose files hold identical image data, even under other names, and moves only the ones you mark to the Trash; visually similar photos are not found. **Empty Trash** on a session's or catalog's Trash folder moves its contents to the computer's Trash, with Undo; deleting permanently is a separate, explicit step. **Export as Catalog…** takes a job to another computer, and **Import from Catalog…** brings the edits made there back, with a review first and one Undo step.

Already have a Lightroom Classic catalog or a Capture One session or catalog (`.cocatalog` too)? Rawtonic can import it, with ratings, labels, keywords, albums, smart collections, virtual copies, snapshots, stacks (Lightroom) and translated edits. Capture One's local adjustment layers come along: gradients, filled masks and Luma Ranges as editable masks, brush, colour range and AI masks as fixed bitmaps; where Rawtonic has a profile for the lens, Capture One's lens distortion correction becomes that profile with the same amounts. Lightroom imports keep all eight Point Color ranges (also on masks) and Upright as Lightroom solved it (Guided with its guide lines), and from edits made before process version 2012 they keep Exposure and approximate explicit tone curves (the old default Medium Contrast curve is left out).

### 2 · Find the keepers

<p align="center">
  <a href="docs/images/readme-library.jpg"><img src="docs/images/readme-library.jpg" alt="Library workspace showing the album Best of the year filtered by a Sony camera search: landscapes and cats with ratings and picks" width="860"></a>
</p>

The **Library** shows the whole shoot. Rate with 1–5, pick and reject with P and X, add colour labels, then filter down to the frames that matter. Press E or Space to see a photograph large in the **loupe**, with its keywords and metadata beside it; G goes back to the grid. A double-click (or D) opens it in Develop. Stepping through a series shows the next photo at once, from its camera JPEG. **Stacks** group a burst or bracket under one top photo (⌘/Ctrl+G; S collapses), and **Auto-Stack** groups bursts and brackets from the camera data. For other shots it uses the time between frames and, by default, whether indexed photos look alike. The **Culling** panel suggests misfires, documents and photos with closed eyes. Filter by suggestion and choose what to reject in one undoable step. Group keepers into albums and add keywords, captions and copyright while you are at it. Everything is written to standard XMP sidecars, so other software sees your ratings too.

### 3 · Develop

The **Develop** room uses neutral greys around the photo, with a filmstrip (under the photo, or docked beside it as a vertical grid with its own quick filter), a histogram, a vectorscope (A) that shows where the colour under the pointer lies and which hues clip, up to 20 numbered sample points with live readings and a photo you pin as the reference for a signed colour comparison, and compact tool tabs. Point at a tool section header to see its presets, copy and targeted adjustment controls where available. Work from the overall light and colour down to the details, compare with **Before/After** (Y), line up a series side by side in the **multi view** (N) and edit them all at once, see the photograph alone in **full screen** (F, also from the Library; I shows its facts), step back through **History** (⌥/Alt-click a tool group's name to open just that group), copy settings across a series and save your own presets. Adaptive presets compute selections such as sky, subject and people for each photo, including photos you apply the preset to in the Library and never open in Develop. Drag a slider to explore, move the pointer away from it while dragging for a finer drag, step it with the arrow keys, or type a number to be exact (Tab commits it and moves to the next value); hold a slider's letter key, shown in its tooltip, to step that slider with the arrow keys or the wheel. Hold a supported adjustment slider’s name to preview its default until you let go. Switch **Styles & presets** to Grid to see thumbnails of the open photo with each preset applied. In Develop and the Library loupe, press **Z**, or click the photo in Develop or the loupe, to switch between Fit and your last chosen zoom level (100 % by default). The zoom levels in the viewer’s **⋯** menu range from 25 to 1600 %. On a Mac a two-finger swipe pans the zoomed photo and a pinch zooms. In the Library grid a pinch changes the size of the thumbnails. A **second window** (Window ▸ Second Window, ⇧F) shows the photo live on another display, with its own zoom and a lock that keeps one photo while you move on. The **Profile** browser shows the open photo with every camera profile and look; hover to preview, click to apply. **Match Light** gives a series the exposure and white balance that make it look lit like a reference photo. **Develop defaults** set what unedited photos start with — globally, per camera model or per single camera body — and Reset goes back to them.

<p align="center">
  <a href="docs/images/readme-filmstrip.jpg"><img src="docs/images/readme-filmstrip.jpg" alt="Develop with the filmstrip docked to the right of the photo as a two-column grid with its quick filter, a cat photograph open" width="860"></a>
  <br><sub>The filmstrip docked beside the photo (View ▸ Panels): a vertical grid with its own quick filter, leaving the photo the full height.</sub>
</p>

<table>
<tr>
<td width="50%" valign="top">
<a href="docs/images/readme-color.jpg"><img src="docs/images/readme-color.jpg" alt="Colour grading of a lighthouse at golden hour: cool shadows, warm highlights"></a>
<br><b>Colour.</b> White balance from the RAW, a colour editor, colour grading for shadows, midtones and highlights, black-and-white mixing and your own camera profiles or LUTs.
</td>
<td width="50%" valign="top">
<a href="docs/images/readme-masks.jpg"><img src="docs/images/readme-masks.jpg" alt="A one-click subject mask on a portrait shown as a red overlay, loose hair strands included"></a>
<br><b>Local adjustments.</b> Brush, linear and radial masks, colour and luminance ranges, and one-click masks for the subject, sky, background, depth or people. Each layer can also hold its own Color editor ranges.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<a href="docs/images/readme-multiview.jpg"><img src="docs/images/readme-multiview.jpg" alt="Multi view: eleven photographs (landscapes, cats and a still life) with orange frames, Edit all selected enabled"></a>
<br><b>Multi view.</b> Compare up to twelve selected photographs side by side, with a reference photo and a locked zoom, and edit them all at once.
</td>
<td width="50%" valign="top">
<a href="docs/images/readme-relight.jpg"><img src="docs/images/readme-relight.jpg" alt="Relight in a before/after split: left the portrait's original light, right the Side light pattern added from the right, its light guide on the face"></a>
<br><b>Relight</b> <i>(experimental)</i>. Light a photograph again after the shoot. Before/after split: on the left the original light, on the right a side light added from the right with one click on a light pattern.
</td>
</tr>
</table>

### 4 · Retouch and merge

<p align="center">
  <a href="docs/images/readme-retouch.jpg"><img src="docs/images/readme-retouch.jpg" alt="Face retouch on a studio portrait: small blemishes healed and dark circles softened, skin texture kept" width="860"></a>
</p>

**Portrait retouch.** Rawtonic finds the faces and heals blemishes, evens out skin, softens dark circles and shine, each with one slider, for everyone in the photo or one person at a time, and keeps the skin's texture. **Eyes** lets you adjust the iris and the whites of the eyes. **Teeth** lets you brighten and whiten teeth. Heal, clone and remove distractions by hand where you need to; when you retouch with a brush, a ring on the photo shows it and a right-click on the photo sets its size right there. **Find dust** marks sensor dust on flat areas and turns it into ordinary heal spots, and can add the same spots to other photos from the same camera.

**Relight** _(experimental)_. Add up to four lights to a photograph after the fact. Rawtonic estimates the depth, the people's surfaces and the photo's own lighting, so a new light brightens a face's shadow side, the original light can be turned down and the subject casts its shadow on the background.

**Merge.** Combine brackets into an HDR, stitch panoramas (also from brackets), or focus-stack a macro series. The result is a new RAW (DNG) that you develop like any other photograph.

### 5 · Deliver

<p align="center">
  <a href="docs/images/readme-export.jpg"><img src="docs/images/readme-export.jpg" alt="Export dialog with three recipes ticked: high quality, web and a 16-bit Adobe RGB TIFF for print" width="860"></a>
</p>

Save **export recipes** for full-size delivery, web sizes, social media or TIFFs for retouching, and tick several to produce every version in one go, each with its own size, format, colour space, sharpening, watermark and folder. **Export with Previous** uses the library’s last export recipes, settings and folders for the selected photos without opening the dialog. **Super Resolution** enlarges a photo 2× with an AI model as it is exported. The **export queue** survives a restart: resume an interrupted job and retry failed photographs when you are ready. **Provenance (C2PA)** can add a signed record of the source photo and kinds of edits to the main JPEG, PNG, TIFF, WebP, AVIF or JPEG XL file of an export. It is off by default and signing happens on your computer.

## What it does

- **Originals stay yours.** Your RAW files are never modified or deleted. Ingest verifies every copy; edits live in a portable session or catalog and XMP sidecars.
- **Fast, on the graphics card.** The photograph is rendered on the GPU (on a Mac natively beneath the interface), so sliders, brushes and masks respond while you drag.
- **Light.** Exposure, contrast, highlights, shadows, whites and blacks, levels, point and region curves, clarity, structure, dehaze.
- **Colour.** RAW white balance, a colour editor that can match a sampled or typed target colour, colour grading, vibrance, black-and-white mix, camera profiles, CUBE LUTs, soft proofing for print and web colour spaces.
- **Detail.** Sharpening (hold Option/Alt while dragging Masking to see the mask), noise reduction, AI Denoise\* (Full or Fast quality; also for Fujifilm X-Trans), chromatic aberration removal and defringing.
- **Local adjustments.** Brush, linear and radial masks, colour and luminance ranges, subject, sky, background, depth and people masks\* (skin, hair, eyes, lips, clothes …), and layer opacity. The Landscape mask\* selects sky, mountains, water, vegetation, natural ground, artificial ground and architecture.
- **Adaptive presets.** Sky, Subject, People and depth selections can be computed for each photo when you apply a preset in the Library. Five adaptive presets are built in.
- **Camera files.** Opens Sony ILX-LR1 RAWs and shows camera names for Ricoh GR, GR II, GR III, GR IIIx and GR IV Monochrome DNGs and Sigma fp and fp L DNGs.
- **Geometry.** Crop, straighten, automatic and guided perspective correction, automatic lens corrections.
- **Retouch.** Heal and clone with spots or brush strokes, Find dust, object removal\*, automatic face retouch\* with Eyes and Teeth and a protection brush for freckles and moles.
- **Relight\*** _(experimental)_. Up to four added lights with patterns; the photo's own light can be turned down.
- **Merge.** HDR, panorama, HDR panorama and focus stacking to a DNG; collages.
- **Film.** The Negative tool turns a scanned colour or black-and-white negative into a positive in Develop, without extra copies (film base found automatically or picked, print exposure, print grade, density balance), and after a film sync **Auto per frame** levels the selected negatives one by one in one step; grain with five structures (even, soft, clumped, speckled, gritty) and vignette.
- **Library.** A metadata browser (capture date, camera, lens and a column of your choice); ratings, flags, labels, keywords (hierarchies such as Animals > Dogs, with a Keyword List and drag-and-drop onto a keyword) and IPTC in XMP sidecars; stacks and Auto-Stack; find duplicates; Culling suggestions\* for misfires, documents and closed eyes; Shift Capture Time; Match Light; catalogs, albums and smart albums; removing photos from the library while their files stay on disk; search by what a photo shows (Content search\*, sorts by match); import from Lightroom Classic and Capture One. The grid remembers your thumbnail size between launches.
- **Output.** Super Resolution (2× enlargement at export\*); proof sheets (File › Proof Sheet…: numbered contact sheets as PDF or JPEG for clients); JPEG, TIFF, PNG, WebP, JPEG XL and AVIF in sRGB, Display P3, Adobe RGB or ProPhoto RGB; output sharpening for screen and print; watermarks and borders; metadata you choose to keep and optional signed provenance (C2PA).
- **Private by design.** No account or telemetry. An optional startup update check is the only automatic network access ([privacy](PRIVACY.md)).

<sub>\* Optional AI tools. They run on your computer, never in the cloud; each model is downloaded once, the first time you use the tool (see <a href="docs/MODELS.md">AI models</a>). Areas filled by a generative model are marked as such in exported files.</sub>

## Keyboard

| Keys                         | Action                         |
| :--------------------------- | :----------------------------- |
| **G** / **E** / **D**        | grid / loupe / Develop         |
| ← / →                        | previous / next photograph     |
| Home / End                   | first / last photograph        |
| **1**–**5** / **0**          | star rating / clear it         |
| **P** / **X** / **U**       | pick / reject / clear the flag in the open library (⇧X also rejects) |
| **6**–**9**                  | red / yellow / green / blue label |
| **Caps Lock**                | auto-advance (also in the Photo menu) |
| **Y**                        | toggle before / after split    |
| **⇧Y**                       | cycle Off / left-right / top-bottom / side by side |
| ⇧⌘Y / ⇧Ctrl+Y, **⌥Y** / Alt+Y, **⇧⌥Y** / Shift+Alt+Y | before / after split left-right, split top-bottom, side by side (again: off) |
| hold **\\**                  | whole photograph before        |
| ⌘\\ / Ctrl+\\                | whole photograph before, on until pressed again |
| **N**                        | multi view of the selection    |
| ⌘F / Ctrl+F                  | open Library search, also from Develop |
| ⇧⌘N / Ctrl+Shift+N           | new snapshot |
| **Z**                        | switch between Fit and the last chosen zoom level in Develop and Library loupe |
| ⌥⇧⌘E / Ctrl+Alt+Shift+E     | Export with Previous           |
| ⌘G / Ctrl+G, ⇧⌘G / ⇧Ctrl+G  | group into a stack / unstack   |
| **S** / **⇧S**               | collapse or expand a stack / move a photo to the top of its stack |
| ⌘' / Ctrl+'                  | new virtual copy               |
| **⇧\\**                      | camera preview (the JPEG in the RAW) |
| **F**                        | photograph alone, full screen  |
| **⇧F**                       | second window (another display) |
| **I** (Develop, full screen) | photograph info                |
| ⌃⌘F (macOS) / **F11**        | window full screen             |
| **⇧Return** / **⌘Return**    | pin / clear the reference      |
| **C** / **R** / **B**        | crop / straighten / brush      |
| **M**                        | show or hide the mask overlay  |
| **[** / **]**                | mask brush, Heal, Clone or Remove brush: smaller / larger (mask brush with ⇧: hardness) |
| **A**                        | scopes (with the mask brush: Auto Mask) |
| **J**                        | clipping warnings              |
| **Alt+X**                    | proof margin                   |
| **Tab** (on the photograph)  | hide or show the panels        |
| **Shift+F10** (on a Develop tool group header) | open the tool group menu |
| **Return** (in the Color editor's hex target field) | apply the typed target colour |
| ⌘Z / ⇧⌘Z                     | undo / redo                    |

The before / after button’s menu (chevron or right-click) chooses Off, Split left-right, Split top-bottom or Side by side. Side by side shows the whole photograph twice, before on the left and after on the right, at the same zoom and pan; the wheel zooms both from either pane. The divider follows a drag or the arrow keys along its axis (Shift for a larger step), Home/End moves to an edge, and double-click centres it. The choice and divider position are remembered per session or catalog, while zoom and pan stay in place when switching modes.

To see one tool's part of the edit, hold its reset button with ⌥/Alt pressed (or hold it for a moment without): the photograph shows without that tool — on the active layer only when a layer is selected — until you let go. Nothing is reset and no history step is made; a short click still resets the tool.

The before / after split shows in the single view only: turning on the multi view turns the split off, and turning on the split leaves the multi view.

On Windows and Linux, **Ctrl** takes the place of **⌘** (Ctrl+Z, Ctrl+Return …), and F10 or Alt opens the menu. Menus show most commands' keys; on macOS and Windows they are named as your keyboard layout types them (Linux keeps the US names for punctuation keys). The keys follow what photographers already know from the big editors, and most shortcuts can be changed in Settings.

## Status and known limitations

Rawtonic's goal: culling a large shoot, developing a series and exporting it should each work at least as well as in the better of the leading professional editors, shown by measurement or side-by-side use. Everything else should be clean and free of picture errors, with known gaps listed here. In this beta:

- **macOS on Apple Silicon and Linux (x86-64 AppImage); Windows x64 (unsigned).** The Intel Mac build is experimental (not yet run on Intel hardware). Windows GUI testing has covered one NVIDIA graphics card and one AMD Radeon 680M laptop; on that laptop (display scaling 200 %) the second window of the multi view stayed black, while the multi view in the main window worked. On Linux, Develop shows its preview through the web view rather than directly on the GPU, so it is not quite as immediate as on a Mac, and it has been tested on fewer systems (NVIDIA on KDE Wayland; exports also on Ubuntu, Debian and Fedora); some Intel graphics users report startup failures on Linux and Windows. Editing on older Intel graphics on Linux has had limited testing.
- **Cameras.** The focus is on professional and popular cameras and phones of the last ten years (Canon, Nikon, Sony, Fujifilm, Panasonic, OM System/Olympus, Leica, DJI, iPhone ProRAW and other DNGs). Older or rarer cameras may open with less accurate colour, or not at all. Nikon _High Efficiency_ and _High Efficiency★_ NEFs use the patent-protected TicoRAW codec. Rawtonic’s built-in decoder shows the embedded camera preview for these files. To develop or export the photo, convert it to DNG with Adobe DNG Converter. On macOS 27 or later, you can also try enabling **Apple RAW 9 Engine** in Preferences to use Apple’s decoder. For new photos, set the camera to Lossless compressed RAW. The built-in decoder also cannot read Sigma X3F, GoPro GPR and Sony pixel-shift ARQ files, the lossy DNG files of some Blackmagic cinema cameras, or the RAW files of some small action and hobby cameras (for example SJCAM and GITUP): they show an error or only the camera's own preview, and cannot be exported.
- **Importing from Lightroom or Capture One** brings over metadata, albums, smart collections, virtual copies, snapshots, stacks (Lightroom) and most edits, but not everything: Remove spots, Lightroom's history steps, virtual copies' names and album membership, the strokes and colour ranges behind Capture One's brush, colour range and AI layers (their masks come over as fixed images) and some smart-collection rules (edited status, GPS, flash, aspect ratio, virtual-copy status, last modified and video) don't transfer, Lightroom's curves from before process version 2012 are approximated, Upright is not yet imported for some RAWs set to another aspect ratio in the camera, and photos can look different. Lightroom HDR settings are kept on import, and the photos are shown and exported in SDR. The import lists the settings it left out, but it does not yet tell you when a photo used Lightroom's AI Denoise.
- **Batch export.** In a test exporting 20 full-size edited RAWs as JPEGs on an M5 Pro, Rawtonic took 9.3–10 s. The fastest editor in the same test took 5.7 s.[^batch-export] Exports with raised Shadows have become slower since, by about a fifth against beta.1 in our tests on a Mac mini M4 Pro.
- **Landscape mask.** There is no Snow part yet. Snow on a mountain top in cloud can be picked up as sky. Lightroom Landscape masks that use Snow are skipped on import.
- **Eyes and Teeth.** Eye adjustments can leave a glow around the lids. The masks can miss narrowed or hair-covered eyes and deeply shadowed teeth.
- **Colour targets.** Some colours far outside sRGB can only move part of the way to the target. The readout shows how close the edit got.
- **Saturated blues.** Strongly saturated blue light, such as LED walls or stage lights, can come out greener and darker than it should be. There is no general fix in the Color Mixer yet; pushing Vibrance or Exposure to the maximum on such light can also leave blue fringes around the bright areas.
- **Existing edits.** Until 1.0, saved edits can look different after an update. In beta.8, edits started in beta.4 or earlier can look visibly different, most of all where Highlights, Shadows, Whites or Blacks were moved. Edits started in beta.5, beta.6 or beta.7 keep their look, except that a Sharpening Radius above 1 now looks sharper. There is no switch back to the old look. See [Changes to existing edits](CHANGELOG.md#changes-to-existing-edits).
- **Highlights.** At −100, some photos can show a milky veil. Ease the slider back if bright areas lose detail.
- **Older batch edits.** Edits from alpha.12 or earlier can retain the older colour noise treatment in saturated blue light. Reset noise reduction to use the current treatment.
- **Raised Shadows.** At Shadows +100, a light halo can appear next to blown-out highlights. Use less Shadows (around +50) or a mask. On new RAW edits since beta.5, raised Shadows lift the midtones less, closer to Camera Raw.
- **Highlights after raising Exposure.** After raising Exposure by two stops, lowering Highlights can still leave bright areas lighter than in Camera Raw. Check small brightness shifts across an exposure series.
- **Printing.** Print and proof sheets use the standard colour handling; a printer or paper profile is not supported yet. For colour-critical prints, export and print from your print software.
- **Upright Full.** Automatic perspective correction can crop away more of the frame than other leading editors.
- **High ISO and AI Denoise.** Fine colour edges at high ISO can look less clean than in leading editors. AI Denoise is slower on first use and at 50 can leave more noise.
- **AI masks on computers with 16 GB of memory or less.** Subject and Sky selections wait for memory or use a slower low-memory mode, and Rawtonic stayed above its memory floor in 11 runs of a 50 MP RAW workflow on one 14 GB Windows laptop. The memory guard does not cover model loading or Apple’s Core ML. The first Subject selection on a Mac after installing or updating can take about 40 seconds while macOS prepares the model. On a Windows laptop that computes the AI on the processor, the first Select Subject click on a photo whose mask is not computed yet can take 15 to 20 seconds (a mask made before answers at once), and an AI object click beside an export took about 9 to 17 seconds instead of about 6, while that export took about 5 to 10 seconds longer.
- **Monitor profiles on Windows.** Develop and the Library thumbnails follow the selected monitor profile, but saturated primaries were off in a test on one Windows laptop.
- **Raised Dehaze** adds less local contrast than Camera Raw at the same value, and on warm-lit surfaces its hue still turns a little more towards yellow.
- **First use of the tone sliders on Linux with an NVIDIA card.** After an update, it can take a minute or more until the finished picture is there, while the graphics driver prepares the sliders. On one RTX 3080, with development builds before beta.8, that took about one minute after the first use of Shadows, and a first export a little over two minutes. Other slider combinations can need this once more; after that they respond normally.
- **First use of the tone sliders on Windows with AMD graphics.** On one Radeon 680M laptop, with a 24-megapixel photo and raised Shadows, the first picture after an update took 34 to 40 seconds and about 6 GB of memory, the first export 48 seconds and about 4.5 GB. Other slider combinations can take longer. After that it is quick.
- **Geometry and lens sliders, and 100 %.** In a large window these sliders redraw the photo only several times per second, about seven for Vertical on a Mac mini M4 Pro, and slower on photos with many repairs. Dragging at 100 % is not yet as smooth as with the whole photo in view. With 8 GB of memory or a separate graphics card, the sharp picture at 100 % can still follow about a second after you let go of a slider.
- **First paste after a start.** The first time you paste settings onto many photos after starting Rawtonic, it usually takes just under 4 seconds until every photo shows the new look (31 photos on a Mac mini M4 Pro). Later pastes take about one to two seconds.
- **Masks under perspective.** Under a strong Vertical or Horizontal correction, the inner edge of a soft, long radial mask can sit a little off; its outline stays on the subject. The handles of a round radial mask can jump around its outline when you change the perspective.
- **Bright skies.** In some photos the brightest part of a colourful sky, such as a sunset, can turn almost white with a visible edge.
- **Damaged edit files in a library.** For photos in a library, the library itself keeps the edits. If the edit file beside such a photo is damaged, Rawtonic replaces it from the library, and anything that was only in the damaged file is lost.
- **Drives disconnected while in use.** If the drive with your originals goes away at the moment Rawtonic is reading a photo from it, the app can quit. If an exFAT or network drive goes away just as an export or an import gives a file its final name, an empty file can stay behind.
- **Integrated graphics.** Glow, Halation and film grain together exceeded the drag-time goal in a render test on a Radeon 680M. Their cost while dragging in the app has yet to be measured.
- **Relight is experimental.** The original light's own cast shadows stay in the photo, and the subject's shadow on the background does not touch the ground. A new light from the side opposite the light already in the photo can leave a flat grey patch with a hard edge on the cheek that is already lit; setting Original light to 100 % instead makes the new light act more gently. Lower Strength if you see a peach rim along hair or the jaw.
- **Tethering is experimental.** The Tether tool (session bar) connects a camera on USB through libgphoto2 in a separate helper process, fires it, shows its settings and live view and copies each photo into Capture. It has been tested on a Mac with a Sony a7 III and a7 IV and a Fujifilm X-H2S and GFX 50R (capture, settings, focus, cable pulled and plugged in again, long series); Fujifilm live view does not work yet, Canon cameras are not supported yet, and other cameras and Linux have not been tried with a body. The tether panel's **Camera test** checks a camera step by step and makes an anonymous report you can send in one click (after seeing exactly what is sent) or paste into a camera report; tested and reported cameras are listed in [docs/TETHER_CAMERAS.md](docs/TETHER_CAMERAS.md). The hot folder works with your camera maker's tethering app.
- Expect rough edges in the interface, missing shortcuts and the occasional crash. Please [report them](#bug-reports--feedback).

[^batch-export]: Test on November 16, 2026 on a MacBook Pro M5 Pro (24 GB), on AC power, with Metal and four export workers. Rawtonic build `05c0dab6` exported 20 NEFs (16–36 MP) at full size as JPEGs at quality 90 in sRGB. All editors exported the same exposure, contrast, highlights, shadows, noise reduction and sharpening adjustments.

## Bug reports & feedback

Please [**open a GitHub issue**](https://github.com/rawtonic-app/rawtonic/issues/new) for bugs, questions and feature ideas, rather than an e-mail. Issues keep the details, screenshots and follow-ups in one place, other photographers with the same problem can find them, and you are notified when a fix ships.

A useful bug report says which Rawtonic version you run (Settings → About), your system (macOS version and Mac model, or Windows or Linux version and graphics card), and, for photos that don't open or look wrong, the camera model and file type (for example Sony `.ARW`).

## Support

Rawtonic is free and open source, built in my spare time. If it helps you on a shoot and you would like to keep it going, you can buy me a coffee. Every bit is appreciated. ☕

[![Support me on Ko-fi](https://img.shields.io/badge/Support%20me-Ko--fi-FF5E5B?logo=kofi&logoColor=white)](https://ko-fi.com/nielsfranke)

## For developers

Rawtonic is written in Rust (Tauri, wgpu) with a React interface. See the [development guide](docs/DEVELOPMENT.md) to build and run it from source, the [architecture](docs/ARCHITECTURE.md) and [contributing](CONTRIBUTING.md). The `rawtonic` command-line tool creates sessions, ingests, rates and exports with the same renderer as the app.

## License

[GNU AGPL-3.0-or-later](LICENSE). Rawtonic is free software: use, study, modify and share it. If you distribute a modified version, you must release your changes under the same license and make the source available.

Contributions are welcome under a simple [Contributor License Agreement](CLA.md).

Rawtonic's editor started from [RapidRAW](https://github.com/CyberTimon/RapidRAW) by Timon Käch (commit `a82251f`), whose copyright and license notices are kept; see [NOTICE](NOTICE) and [third-party notices](THIRD_PARTY_NOTICES.md). This product includes DNG technology under license by Adobe.

Rawtonic is an independent project and is not affiliated with, endorsed or sponsored by Adobe, Capture One, Fujifilm or any camera maker. Their names are trademarks of their owners and appear only to say what Rawtonic imports from or works with ([trademarks](TRADEMARKS.md)).

Screenshots show demo projects with photographs from pixls.us PlayRaw and Pexels ([photography credits and image licenses](docs/images/CREDITS.md)).

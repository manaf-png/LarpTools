# Design notes

How the app works and why, where the code alone does not show it.

## Windows integration

- **Files dropped in**: Slint 1.19's `DropArea` works inside the app only; its winit backend has no
  code for files from other apps. Used winit's `DroppedFile` event instead, so the whole window is the
  drop target.
- **Results dragged out**: Windows OLE (`SHDoDragDrop`) with the same data object Explorer uses.
- **Video preview**: ffmpeg writes scaled raw frames to a pipe. Works as planned.
- **OCR and notifications without MSIX**: both work. Notifications need an app id registered under
  `HKCU\Software\Classes\AppUserModelId`, which the app does at start.

## Structure

- All raw Windows calls are in `crates/core/src/win.rs`, the one module allowed to use `unsafe`. The
  app crate calls it, so "Windows integration" sits in core rather than in the app.
- Icons are glyphs from the icon font that ships with Windows (Segoe Fluent Icons, or Segoe MDL2
  Assets on Windows 10). No icon files are copied.
- The clipboard uses `arboard`: Slint has no public clipboard API and the QR tool copies pictures.
- PDFium is build 8230. `pdfium-render` 0.9.8 has bindings up to 8179, and the PDF tests pass with the newer library.
- The app loads Windows libraries from System32 only (`/DEPENDENTLOADFLAG` and `SetDefaultDllDirectories`), because
  the portable exe often runs from Downloads, where any website can put a DLL. Its current folder is System32 as well,
  because the bundled programs search that too. So every path in the app must be a full path.
- Dependencies are built with `opt-level = 2` in debug builds, otherwise hashing and images crawl.
- Times and page ranges are not remembered between files, because they belong to one file.

## Video and audio

- **AAC method pinned to `twoloop`**: the default in ffmpeg 9.1 (`nmr`) can loop forever on mono sound
  that follows silence. A test covers it.
- "720p" and the like set the short side, so upright phone clips keep a sensible size.
- HDR clips are converted to normal colour when they are re-encoded to H.264.
- Reverse Video always works in pieces of about 400 MB of raw frames, so memory stays bounded.
- Ogg covers are written as a `METADATA_BLOCK_PICTURE` tag, because ffmpeg cannot write them itself.

## Images

- Pictures go to ImageMagick through stdin and stdout, because it reads `%` and `[` in file names as
  commands. It also means any path length works.
- ImageMagick can read HEIC but not write it, so tools that keep the file type save HEIC input as JPG.
- Remove Metadata cuts the private sections out of JPG and PNG files directly, so the pixels are not
  re-encoded. Only pictures with a rotation tag, and other types, go through ImageMagick.
- Compressing a PNG means fewer colours (High is lossless), because PNG has no quality setting.

## PDF

- All qpdf arguments go through stdin (`qpdf @-`), so passwords and file names never show in the
  process list.
- qpdf does not merge bookmarks, so they are read with PDFium and written back with `lopdf`.
- Add Password sets a random owner password that nobody sees. If it were the same as the open
  password, the printing and copying limits would never apply.
- Watermark, Page Numbers and Compress save an unprotected copy when the input had a password, and the
  result says so.
- Watermark text covers Latin, Greek and Cyrillic. Other scripts are refused with a clear message,
  because they need fonts and shaping that PDFium does not do.
- Compress PDF leaves CMYK, indexed, JPEG 2000 and fax images as they are.

## Download and developer tools

- A link travels through the app as if it were a file path. The list, queue, retry and errors then work
  the same as for files.
- yt-dlp runs with `--ignore-config` and without plugins, so a user's own setup cannot change results.
- YouTube sometimes answers with a bot check. The app says so and does not try to get around it.
- "Prefer H.264" can mean a lower resolution than the newest formats offer. The option says so.
- JSON: when a key appears twice in one object, only the last one is kept.

## Interface

- Slint does not scroll to a control that gets keyboard focus, so small wrappers in `theme.slint` do.
- "Preview" in Clean Up Audio plays a ten second stretch with one-pass loudness, so it starts at once.
  The saved file uses the two-pass version.
- Developer tools show results as you type and have no Start button. UUID has "Generate again".
- `--shots` exists in debug builds only.
- File dialogs run on their own thread. Inside winit's event handler the window cannot repaint, and on a
  slow PC the app and the dialog froze together.
- The see-through window is Windows' own acrylic backdrop (11 22H2 and later); older versions get a solid
  window and no switch for it. High contrast always turns it off.
- Snow is 36 plain rectangles moved 25 times a second, and only while the window is in front.
- The exe does not declare the UTF-8 code page. Nothing needs it, and on a fresh Windows the file window sometimes
  hung while listing PDFs with it (1 of 4 runs, 0 of 4 without). The link is likely, not proven.

## Installer

- The app exe is named after `APP_NAME`; the Cargo package stays `workbench`.
- yt-dlp updates itself in the install folder, which needs no admin rights in a per-user install.
- Uninstalling keeps settings, logs and results.
- The exe and setup are not signed, so Windows SmartScreen may warn when they are shared.

## Portable exe

- `build.ps1` also makes one exe that needs no installation: the app with the bundled programs added to
  its end as a zip. The first start unpacks them to `%LOCALAPPDATA%\LarpTools\components-<version>-<size>`,
  because Windows can only run programs that are files on disk. Later starts use that folder.
- Settings and logs stay in `%LOCALAPPDATA%\LarpTools` for both versions.

## Speed

- Measured with `cargo run --release --example bench -- <folder>`; run it before and after a change.
- Batches work on up to six files at once, except video (one video already fills the processor) and
  downloads. More than six gained little and costs about 250 MB for each 12 megapixel photo.
- Split PDF cuts equal parts in one qpdf run. It was one run per page.
- H.264 stays on the processor. The graphics card is about five times faster, but the same settings give
  a different size and quality, so that would have to be a choice for the user.

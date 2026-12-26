# LarpTools

**48 file tools for Windows in one app. Free, offline, and nothing leaves your PC.**

Compress a video, turn a PDF into pictures, clean the location out of your photos or read the text in a screenshot,
without uploading anything to a website. No account, no watermark, no telemetry. The network is used only for a download
or an update you start yourself.

![Home page](docs/home.png)

## Download

Get it from the [Releases page](../../releases). It needs Windows 10 or 11, 64-bit, and everything else is included.

- **Setup**: a normal installation with a Start menu entry. No admin rights needed.
- **Portable**: one file, nothing to install.

The files are not signed yet, so Windows may say "unknown publisher". The release page explains how to check your
download. This is a beta: please open an issue if something does not work.

## What it does

| | Tools |
|---|---|
| **Video** | compress, convert, trim, resize, mute, GIF, extract audio, speed, merge, rotate, crop, extract frames, reverse, media info |
| **Audio** | convert, trim, normalize, volume, speed, clean up, merge |
| **Images** | compress, convert (also from HEIC and AVIF), resize, rotate, crop, remove metadata, GIF, text from images |
| **PDF** | merge, split, compress, rotate, remove pages, add or remove a password, watermark, page numbers, images to PDF, PDF to images, extract text |
| **Download** | save videos or their sound from a link |
| **Developer** | QR code, JSON, Base64, hashes, UUID, URL encoding |

- **Your originals are safe.** Files are never changed or replaced. Results go to `Downloads\LarpTools`.
- **Made for batches.** Drop in many files or a whole folder. One bad file does not stop the rest.
- **Looks how you like.** Light and dark, four colours, a see-through window on Windows 11, and light snow.

![Watermark PDF with a live preview](docs/watermark.png)

## Build it yourself

You need Windows 10 or 11 x64 and:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id Rustlang.Rustup -e
winget install --id JRSoftware.InnoSetup -e
```

Then, in a folder with a short path:

```powershell
powershell -ExecutionPolicy Bypass -File tools\fetch-binaries.ps1
powershell -ExecutionPolicy Bypass -File build.ps1
```

`fetch-binaries.ps1` downloads pinned versions of ffmpeg, yt-dlp, deno, qpdf, ImageMagick and PDFium and checks their
SHA-256. `build.ps1` runs format, lint and tests, then makes two programs and
`SHA256SUMS.txt` in `dist`:

- `LarpTools-<version>-setup.exe`, a normal Windows installer with a Start menu entry and an uninstaller. It installs
  for the current user and needs no admin rights.
- `LarpTools-<version>-portable.exe`, the whole app in one file. The first start takes a little longer, because it
  unpacks its programs to `%LOCALAPPDATA%\LarpTools`.

`-SkipChecks` leaves out the checks.

## Run from source

```powershell
cargo run -p workbench
```

Settings and logs are in `%LOCALAPPDATA%\LarpTools`. Results go to `Downloads\LarpTools\<date>`. Uninstalling keeps
both.

Debug builds can save pictures of their own pages, which is handy after a change to the interface:

```powershell
cargo run -p workbench -- --shots shots dark home Video light PDF
```

## Layout

- `crates/core`: every tool and service, with no interface code. Tests are in `crates/core/tests`.
- `crates/app`: the Slint interface (`ui/`) and the code that connects it to core.
- `crates/core/src/win.rs`: the only place with raw Windows calls and `unsafe`.
- `APP_NAME` in `crates/core/src/lib.rs` renames the app, its folders and the installer.
- `DECISIONS.md` explains choices that are not obvious from the code.

## Add a tool

1. In the matching file in `crates/core/src/tools/`, write a struct and implement `Tool` for it: `info`, `options`,
   `run`, and `validate` or `hint` when they help.
2. Add it to `TOOLS` in `crates/core/src/tools/mod.rs`. The card, the page, the options and search come from that.
3. Get output paths from `ctx.output(...)` and finish with `commit()`. That gives temp files, safe names and clean-up on
   cancel. Run programs through `process` so that Cancel works.
4. Add an end-to-end test that opens the result. The helpers in `tests/common` also check that inputs stay unchanged.

After changing dependencies, run `tools\licences.ps1` to rebuild `THIRD_PARTY.md`.

## Licence

The code of LarpTools itself is under the [MIT licence](LICENSE). The bundled programs keep their own licences, some of them
GPL: see [THIRD_PARTY.md](THIRD_PARTY.md).

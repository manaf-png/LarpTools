<div align="center">
  <img src="crates/app/ui/icon.png" alt="LarpTools icon" width="96" />
  <h1>LarpTools 🥐</h1>
  <p><b>48 file tools for Windows in one app. Free, offline, and your files never leave your PC.</b></p>
  <a href="../../releases"><img src="https://img.shields.io/github/v/release/manaf-png/LarpTools?include_prereleases&label=version&style=flat-square" alt="Version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/manaf-png/LarpTools?label=licence&style=flat-square" alt="Licence"></a>
  <a href="#speed"><img src="https://img.shields.io/badge/written%20in-Rust-orange?style=flat-square" alt="Written in Rust"></a>
  <a href="#quick-start"><img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-blue?style=flat-square" alt="Platform: Windows 10 and 11"></a>
</div>

<p align="center">
  <img src="docs/home.png" alt="LarpTools home page with the video and audio tools" width="1000" />
</p>

## Features

- **All in one window**: Video, audio, image, PDF, download and developer tools, with one search box
- **Private**: No uploads, no account, no telemetry, and no watermark unless you add one
- **Safe for your originals**: Files are never changed or replaced, results are saved as new files
- **Written in Rust**: One native Windows program, fast to open and without a browser engine inside
- **Made for batches**: Drop in many files or a whole folder, and one bad file does not stop the rest
- **Nothing else to install**: The programs it needs are included
- **Looks how you like**: Light and dark, four colours, a see-through window on Windows 11, and light snow

## Quick Start

LarpTools needs Windows 10 or 11, 64-bit.

**1. Download it** from the [Releases page](../../releases).

| File | For |
|---|---|
| **Setup** | A normal installation with a Start menu entry. No admin rights needed. |
| **Portable** | One file, nothing to install. The first start takes a little longer. |

**2. Open it.** The files are not signed yet, so Windows may say "unknown publisher". If you trust this page, choose **More info**, then **Run anyway**. To check your download first, compare its hash with `SHA256SUMS.txt` on the release page:

```powershell
Get-FileHash .\LarpTools-<version>-setup.exe
```

**3. Pick a tool, drop your files in, and start.** Results go to `Downloads\LarpTools`.

> This is a beta. If something does not work, please [open an issue](../../issues) and say which tool, which file type and what the message said.

## Good to Know

- **Network**: it is used only for a download or an update you start yourself
- **Search**: press `Ctrl+K` and type what you want to do, such as "mp3" or "combine"
- **Results**: drag one straight into another app, or choose a different folder for them in Settings
- **Limits**: HEIC photos can be opened but not saved as HEIC, and PDF watermarks support Latin, Greek and Cyrillic letters

## Speed

LarpTools is written in Rust. It works on up to six photos, songs or PDFs at once and uses several processor cores for large PDFs.

These are times from before and after that work went in, measured with version 1.0.0 on one PC with a Ryzen 5 5600. Yours may be faster or slower.

| Job | Before | Now | |
|---|---|---|---|
| Split a 200-page PDF | 11.9 s | **0.38 s** | 31x faster |
| Remove metadata from 12 photos | 3.7 s | **0.69 s** | 5.4x faster |
| Convert 12 photos to WebP | 13.6 s | **2.6 s** | 5.2x faster |
| Compress 12 photos | 6.2 s | **1.2 s** | 5.1x faster |
| Normalize 12 songs | 28.2 s | **6.0 s** | 4.7x faster |
| Convert 12 songs to MP3 | 11.0 s | **2.6 s** | 4.2x faster |
| Compress a 200-page PDF | 3.6 s | **1.1 s** | 3.1x faster |
| Turn a 200-page PDF into pictures | 5.2 s | **2.5 s** | 2.1x faster |

Photos were 12 megapixels and songs three minutes long. Video tools use the whole processor for one video at a time.

## Features in Detail

All 48 tools, by group.

### Video

| 14 tools | |
|---|---|
| **Compress Video** | Make a video file smaller while it still looks good |
| **Convert Video** | Change a video to MP4, MOV, MKV, WebM or AVI |
| **Trim Video** | Keep only the part you want, with a preview |
| **Resize Video** | Change the picture to 4K, 1080p, 720p, 480p or your own width |
| **Mute Video** | Take the sound out without touching the picture |
| **Video to GIF** | Turn part of a video into a looping GIF |
| **Extract Audio** | Save the sound as MP3, M4A, WAV or FLAC |
| **Change Video Speed** | Play it faster or slower, with the sound in sync |
| **Merge Videos** | Join clips into one MP4, in the order you choose |
| **Rotate Video** | Turn a sideways clip upright, or mirror it |
| **Crop Video** | Cut to a square, upright or wide shape from the centre |
| **Extract Frames** | Save pictures from a video: every few seconds, a set number, one moment or all |
| **Reverse Video** | Play a clip backwards, picture and sound |
| **Media Info** | See the codec, size, bitrate, frame rate and tracks of a video or audio file |

### Audio

| 7 tools | |
|---|---|
| **Convert Audio** | Change to MP3, M4A, WAV, FLAC or OGG, and keep tags and cover |
| **Trim Audio** | Keep only the part you want, with an optional fade in and out |
| **Normalize Volume** | Bring recordings to the same comfortable loudness (-16 LUFS) |
| **Change Volume** | Make audio louder or quieter by a set amount |
| **Change Audio Speed** | Play it faster or slower without changing the pitch |
| **Clean Up Audio** | Reduce hiss and rumble, and set a good loudness |
| **Merge Audio** | Join audio files into one, in the order you choose |

### Images

| 8 tools | |
|---|---|
| **Compress Images** | Make JPG, PNG and WebP files smaller, by quality or to a target size |
| **Convert Images** | Change to JPG, PNG, WebP, BMP or TIFF, also from HEIC and AVIF |
| **Resize Images** | Make pictures smaller or larger by percentage, width or longest side |
| **Rotate Images** | Turn pictures or mirror them |
| **Crop Images** | Drag a box around the part to keep, and use it for several pictures |
| **Remove Metadata** | Take out GPS location, camera, dates and other hidden details |
| **Images to GIF** | Turn pictures into an animated GIF |
| **Text from Images** | Read the text in photos, scans and screenshots |

### PDF

| 12 tools | |
|---|---|
| **Merge PDFs** | Join files into one and keep the bookmarks |
| **Split PDF** | Cut into single pages, equal parts or your own page ranges |
| **Compress PDF** | Shrink the pictures while text stays sharp and selectable |
| **Rotate PDF** | Turn all pages or only some of them |
| **Remove Pages** | Click the pages you do not need and save the rest |
| **Add Password** | Lock a PDF with AES-256 encryption |
| **Remove Password** | Save an unlocked copy, if you know the password |
| **Watermark PDF** | Write a see-through text over every page, such as DRAFT |
| **Page Numbers** | Print a number on every page, where and how you like |
| **Images to PDF** | Put pictures or scans into one PDF, one per page |
| **PDF to Images** | Save each page as a PNG or JPG picture |
| **Extract Text** | Get the text to copy or save, also from scanned pages |

<p align="center">
  <img src="docs/watermark.png" alt="Watermark PDF with a live preview" width="1000" />
</p>

### Download

| 1 tool | |
|---|---|
| **Download Video** | Save videos or their sound from a link, with many sites and playlists |

Some sites, YouTube among them, limit downloads at times. Update yt-dlp in Settings, or try again later. Download only what you have the right to.

### Developer

| 6 tools | |
|---|---|
| **QR Code** | Make a QR code for a link, a text or your Wi-Fi |
| **JSON Formatter** | Make JSON readable or compact, and find mistakes in it |
| **Base64** | Turn text or files into Base64, and back |
| **Hash Files** | Get the checksum of files or text, and compare it with one you were given |
| **UUID Generator** | Make one or thousands of unique ids |
| **URL Encode / Decode** | Make text safe for links, or read encoded links |

## For Developers

<details>
<summary><strong>Build it yourself</strong></summary>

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

`fetch-binaries.ps1` downloads pinned versions of ffmpeg, yt-dlp, deno, qpdf, ImageMagick and PDFium and checks their SHA-256. `build.ps1` runs format, lint and tests, then makes two programs and `SHA256SUMS.txt` in `dist`:

- `LarpTools-<version>-setup.exe`, a normal Windows installer with a Start menu entry and an uninstaller. It installs for the current user and needs no admin rights.
- `LarpTools-<version>-portable.exe`, the whole app in one file. The first start takes a little longer, because it unpacks its programs to `%LOCALAPPDATA%\LarpTools`.

`-SkipChecks` leaves out the checks.

</details>

<details>
<summary><strong>Run from source</strong></summary>

```powershell
cargo run --manifest-path crates/app/Cargo.toml
```

Settings and logs are in `%LOCALAPPDATA%\LarpTools`. Results go to `Downloads\LarpTools\<date>`. Uninstalling keeps both.

Debug builds can save pictures of their own pages, which is handy after a change to the interface:

```powershell
cargo run --manifest-path crates/app/Cargo.toml -- --shots "$PWD\shots" dark home Video light PDF
```

</details>

<details>
<summary><strong>Layout</strong></summary>

- `crates/core`: every tool and service, with no interface code. Tests are in `crates/core/tests`.
- `crates/app`: the Slint interface (`ui/`) and the code that connects it to core.
- `crates/core/src/win.rs`: the only place with raw Windows calls and `unsafe`.
- `APP_NAME` in `crates/core/src/lib.rs` renames the app, its folders and the installer.
- [DECISIONS.md](DECISIONS.md) explains choices that are not obvious from the code.

</details>

<details>
<summary><strong>Add a tool</strong></summary>

1. In the matching file in `crates/core/src/tools/`, write a struct and implement `Tool` for it: `info`, `options`, `run`, and `validate` or `hint` when they help.
2. Add it to `TOOLS` in `crates/core/src/tools/mod.rs`. The card, the page, the options and search come from that.
3. Get output paths from `ctx.output(...)` and finish with `commit()`. That gives temp files, safe names and clean-up on cancel. Run programs through `process` so that Cancel works.
4. Add an end-to-end test that opens the result. The helpers in `tests/common` also check that inputs stay unchanged.

After changing dependencies, run `tools\licences.ps1` to rebuild `THIRD_PARTY.md`.

</details>

## Credits

Made by [manaf-png](https://github.com/manaf-png), with [Claude](https://github.com/claude) as co-author.

## Licence

The code of LarpTools itself is under the [MIT licence](LICENSE). The bundled programs keep their own licences, some of them GPL: see [THIRD_PARTY.md](THIRD_PARTY.md).

Found a bug or missing something? [Open an issue](../../issues). For a security problem, see [SECURITY.md](SECURITY.md). Thanks for trying the beta 🥐

# LarpTools

48 file tools for Windows in one window: video, audio, images, PDF, download and developer tools.
Everything runs on your PC. No uploads, no account, no watermark on results, no telemetry. The network is used only
for a download or an update you start yourself.

Settings has light and dark themes, four colours, a see-through window on Windows 11, and light snow.

![Home page](docs/home.png)

![Watermark PDF with a live preview](docs/watermark.png)

## Build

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

LarpTools's own code is under the [MIT licence](LICENSE). The bundled programs keep their own licences, some of them
GPL: see [THIRD_PARTY.md](THIRD_PARTY.md).

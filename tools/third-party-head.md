# Third-party software

This app stands on the work of others. The programs below are bundled unchanged from their official
releases, and run as separate programs.

| Component | Version | Licence | Source |
|---|---|---|---|
| FFmpeg (gyan.dev "essentials" build with x264 and x265) | 9.1 | GPL-3.0 | https://github.com/FFmpeg/FFmpeg, build details: https://www.gyan.dev/ffmpeg/builds |
| yt-dlp | 2026.12.12 | Unlicense; the Windows exe includes GPL-3.0 parts | https://github.com/yt-dlp/yt-dlp |
| Deno | 2.9.10 | MIT | https://github.com/denoland/deno |
| qpdf | 12.4.4 | Apache-2.0 | https://github.com/qpdf/qpdf |
| ImageMagick | 7.1.2-39 | ImageMagick License | https://github.com/ImageMagick/ImageMagick |
| PDFium (bblanchon build) | 8179 | Apache-2.0 and BSD-3-Clause | https://pdfium.googlesource.com/pdfium |
| Slint | 1.19.1 | Slint Royalty-free License 2.0 | https://slint.dev |

ImageMagick comes with `vcomp140.dll` from the Microsoft Visual C++ Redistributable, and qpdf with its runtime files.

**FFmpeg is under the GPL** because this build includes GPL libraries: x264, x265, Xvid, Rubber Band and vid.stab. If you
pass this app on to others, the GPL asks you to offer the matching source code with it. The FFmpeg source is attached to
each release as `ffmpeg-9.1.tar.xz` and is also at https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz. The libraries and their
versions are listed at https://www.gyan.dev/ffmpeg/builds/#libraries.

The licence files of FFmpeg, ImageMagick and PDFium are next to each program in the `bin-tools` folder.

## Deno licence

```text
MIT License

Copyright 2018-2026 the Deno authors

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

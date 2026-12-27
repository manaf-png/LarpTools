# Downloads pinned third-party binaries into bin-tools/ and checks every SHA-256.
# To update one: change the URL and hash together, then run again with -Force.
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'

$root = Split-Path $PSScriptRoot -Parent
$dest = Join-Path $root 'bin-tools'
$gh = 'https://github.com'
# Files = archive paths (wildcards) to keep.
$items = @(
    @{ Name = 'ffmpeg'; Url = "$gh/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip"
       Sha = 'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd'
       Files = 'bin\ffmpeg.exe', 'bin\ffprobe.exe', 'LICENSE*' }
    @{ Name = 'yt-dlp'; Url = "$gh/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe"
       Sha = '4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6'; Files = 'yt-dlp.exe' }
    @{ Name = 'deno'; Url = "$gh/denoland/deno/releases/download/v2.9.10/deno-x86_64-pc-windows-msvc.zip"
       Sha = 'a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d'; Files = 'deno.exe' }
    @{ Name = 'qpdf'; Url = "$gh/qpdf/qpdf/releases/download/v12.4.4/qpdf-12.4.4-msvc64.zip"
       Sha = '1923ff288877af3ed67dcf3cfa2ef17eebb7e7b230f6775beeb2aa85dbd6cdad'
       Files = 'bin\qpdf.exe', 'bin\*.dll' }
    @{ Name = 'imagemagick'; Url = "$gh/ImageMagick/ImageMagick/releases/download/7.1.2-39/ImageMagick-7.1.2-39-portable-Q16-HDRI-x64.7z"
       Sha = '5b7190371cac57d7670bab39b2b7b346149e918e86462519fcc0f1e1f917a895'
       Files = 'magick.exe', '*.xml', '*.icc', 'LICENSE.txt', 'NOTICE.txt' }
    @{ Name = 'pdfium'; Url = "$gh/bblanchon/pdfium-binaries/releases/download/chromium%2F8230/pdfium-win-x64.tgz"
       Sha = '87e9e231c61305fb571cd18e2fa19f9d95a2f3604bd2214a82153da9bfaebdfa'; Files = 'bin\pdfium.dll', 'LICENSE' }
)

$tmp = Join-Path ([IO.Path]::GetTempPath()) "wb-fetch-$PID"
New-Item -ItemType Directory -Force $tmp, $dest | Out-Null
try {
    foreach ($i in $items) {
        $out = Join-Path $dest $i.Name
        $stamp = Join-Path $out '.sha256'
        if (-not $Force -and (Test-Path $stamp) -and (Get-Content $stamp) -eq $i.Sha) { "$($i.Name): already here"; continue }
        "$($i.Name): downloading"
        $file = Join-Path $tmp ([IO.Path]::GetFileName(([Uri]$i.Url).LocalPath))
        Invoke-WebRequest $i.Url -OutFile $file -UseBasicParsing
        $got = (Get-FileHash $file -Algorithm SHA256).Hash
        if ($got -ne $i.Sha) { throw "$($i.Name): SHA-256 mismatch. Expected $($i.Sha), got $got" }
        $x = Join-Path $tmp $i.Name
        New-Item -ItemType Directory -Force $x | Out-Null
        if ($file -like '*.exe') { Copy-Item $file $x }
        else {
            & "$env:SystemRoot\System32\tar.exe" -xf $file -C $x
            if ($LASTEXITCODE) { throw "$($i.Name): could not extract $file" }
        }
        # Many zips wrap everything in one folder.
        $top = @(Get-ChildItem $x)
        if ($top.Count -eq 1 -and $top[0].PSIsContainer) { $x = $top[0].FullName }
        if (Test-Path $out) { Remove-Item $out -Recurse -Force }
        New-Item -ItemType Directory -Force $out | Out-Null
        foreach ($f in $i.Files) { Copy-Item (Join-Path $x $f) $out }
        Set-Content $stamp $i.Sha -Encoding ascii
    }
    # Our own limits instead of the open policy that ImageMagick ships.
    Copy-Item (Join-Path $PSScriptRoot 'imagemagick-policy.xml') (Join-Path $dest 'imagemagick\policy.xml')
} finally { Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue }
"Done: $dest"


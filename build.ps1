# Checks, builds and packs a setup exe and a portable exe into dist\. Run tools\fetch-binaries.ps1 first.
param([switch]$SkipChecks)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# PowerShell ignores case and steps see these parameters, so they must not be called $name.
function Invoke-Step([string]$StepTitle, [scriptblock]$StepBody) {
    Write-Host "== $StepTitle" -ForegroundColor Cyan
    & $StepBody
    if ($LASTEXITCODE) { throw "$StepTitle failed" }
}

if (-not (Test-Path bin-tools\ffmpeg\ffmpeg.exe)) { throw 'Run tools\fetch-binaries.ps1 first.' }
$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 is missing: winget install --id JRSoftware.InnoSetup -e' }

if (-not $SkipChecks) {
    Invoke-Step 'Format' { cargo fmt --check }
    Invoke-Step 'Lint' { cargo clippy --locked --all-targets -- -D warnings }
    Invoke-Step 'Test' { cargo test --locked }
}
$meta = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
# The compiler writes source paths into the exe, and those contain the Windows user name.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$remap = ($cargoHome, 'cargo'), ($meta.target_directory, 'target'), ($PSScriptRoot, 'src') |
    ForEach-Object { "'--remap-path-prefix=$($_[0])=$($_[1])'" }
$flags = "target.x86_64-pc-windows-msvc.rustflags=[$($remap -join ', ')]"
Invoke-Step 'Build' { cargo build --release --locked -p workbench --config $flags }
$exe = Join-Path $meta.target_directory 'release\workbench.exe'
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
if ($text.Contains($env:USERPROFILE) -or $text.Contains($env:USERPROFILE.Replace('\', '/'))) { throw 'The exe still contains your user folder.' }

$version = ($meta.packages | Where-Object name -eq 'workbench').version
$name = [regex]::Match((Get-Content crates\core\src\lib.rs -Raw), 'APP_NAME: &str = "([^"]+)"').Groups[1].Value

# Short path: Inno Setup does not like very long ones.
$stage = Join-Path ([IO.Path]::GetTempPath()) "wb-stage-$PID"
try {
    New-Item -ItemType Directory -Force $stage, dist | Out-Null
    Copy-Item $exe (Join-Path $stage "$name.exe")
    Copy-Item bin-tools $stage -Recurse
    Copy-Item tools\imagemagick-policy.xml (Join-Path $stage 'bin-tools\imagemagick\policy.xml')
    Get-ChildItem $stage -Recurse -Force -Filter .sha256 | Remove-Item -Force
    # ImageMagick needs this Microsoft file, which a fresh Windows does not have.
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -products * -latest -property installationPath
    $vcomp = Get-Item "$vs\VC\Redist\MSVC\*\x64\*.OpenMP\vcomp140.dll" | Select-Object -Last 1
    if (-not $vcomp) { throw 'vcomp140.dll was not found in the Visual Studio Build Tools.' }
    Copy-Item $vcomp (Join-Path $stage 'bin-tools\imagemagick')
    Copy-Item THIRD_PARTY.md (Join-Path $stage 'bin-tools\THIRD_PARTY.txt')
    Invoke-Step 'Portable' {
        $zip = Join-Path $stage 'pack.zip'
        & "$env:SystemRoot\System32\tar.exe" -a -cf $zip -C $stage bin-tools
        if ($LASTEXITCODE) { return }
        # exe, zip, zip length, marker: read back by crates\core\src\portable.rs
        $out = [IO.File]::Create((Join-Path $PSScriptRoot "dist\$name-$version-portable.exe"))
        try {
            foreach ($f in (Join-Path $stage "$name.exe"), $zip) {
                $in = [IO.File]::OpenRead($f)
                try { $in.CopyTo($out) } finally { $in.Dispose() }
            }
            $out.Write([BitConverter]::GetBytes([long](Get-Item $zip).Length), 0, 8)
            $out.Write([Text.Encoding]::ASCII.GetBytes('WBPACK01'), 0, 8)
        } finally { $out.Dispose() }
        Remove-Item $zip
    }
    Invoke-Step 'Installer' { & $iscc /Qp "/DAppName=$name" "/DAppVersion=$version" "/DStage=$stage" installer\setup.iss }
} finally { Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue }
$sums = Get-Item "dist\$name-$version-*.exe", 'dist\ffmpeg-*.tar.xz' | ForEach-Object { "$((Get-FileHash $_ -Algorithm SHA256).Hash.ToLower())  $($_.Name)" }
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'dist\SHA256SUMS.txt'), ($sums -join "`n") + "`n")
Get-Item "dist\$name-$version-*.exe" | ForEach-Object { "{0}  {1:N0} MB" -f $_.FullName, ($_.Length / 1MB) }

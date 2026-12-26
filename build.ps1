# Checks, builds and packs one setup exe into dist\. Run tools\fetch-binaries.ps1 first.
param([switch]$SkipChecks)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Invoke-Step([string]$Name, [scriptblock]$Step) {
    Write-Host "== $Name" -ForegroundColor Cyan
    & $Step
    if ($LASTEXITCODE) { throw "$Name failed" }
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
Invoke-Step 'Build' { cargo build --release --locked -p workbench }

$meta = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq 'workbench').version
$name = [regex]::Match((Get-Content crates\core\src\lib.rs -Raw), 'APP_NAME: &str = "([^"]+)"').Groups[1].Value

# Short path: Inno Setup does not like very long ones.
$stage = Join-Path ([IO.Path]::GetTempPath()) "wb-stage-$PID"
try {
    New-Item -ItemType Directory -Force $stage, dist | Out-Null
    Copy-Item (Join-Path $meta.target_directory 'release\workbench.exe') (Join-Path $stage "$name.exe")
    Copy-Item bin-tools $stage -Recurse
    Get-ChildItem $stage -Recurse -Force -Filter .sha256 | Remove-Item -Force
    Copy-Item THIRD_PARTY.md (Join-Path $stage 'THIRD_PARTY.txt')
    Invoke-Step 'Installer' { & $iscc /Qp "/DAppName=$name" "/DAppVersion=$version" "/DStage=$stage" installer\setup.iss }
} finally { Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue }
Get-Item "dist\$name-$version-setup.exe" | ForEach-Object { "{0}  {1:N0} MB" -f $_.FullName, ($_.Length / 1MB) }

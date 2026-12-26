# Rebuilds THIRD_PARTY.md. Run after changing dependencies. Needs: cargo install cargo-about --features cli
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$crates = Join-Path ([IO.Path]::GetTempPath()) "crates-$PID.md"
Push-Location $root
try {
    cargo about generate -m crates/app/Cargo.toml -c about.toml tools/crates.hbs -o $crates
    if ($LASTEXITCODE) { throw 'cargo about failed' }
    $text = (Get-Content tools/third-party-head.md -Raw -Encoding utf8) + "`n## Rust crates`n`n" + (Get-Content $crates -Raw -Encoding utf8)
    $text = ($text -replace "`r`n", "`n").TrimEnd() + "`n"
    [IO.File]::WriteAllText((Join-Path $root 'THIRD_PARTY.md'), $text)
} finally { Pop-Location; Remove-Item $crates -ErrorAction SilentlyContinue }

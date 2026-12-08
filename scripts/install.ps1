# Builds Po (the `local` profile of Cargo.toml) and installs it into Cargo's binary folder
# (already on the PATH): `po` can then be launched from any folder, in any terminal.
# Run again after every change to Po: the `local` profile is optimised but quick to rebuild
# after a small change (no link-time optimisation, many units, incremental); published builds
# keep `release`.
#
#   pwsh -File scripts/install.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

cargo build --profile local -p po --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
# Where Cargo builds: `target` beside the sources, unless a config or CARGO_TARGET_DIR puts it
# elsewhere (a faster disk).
$built = (cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json).target_directory

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$bin = Join-Path $cargoHome 'bin'
New-Item -ItemType Directory -Force $bin | Out-Null
$target = Join-Path $bin 'po.exe'

# Windows refuses to overwrite a running executable but allows renaming it: an open Po
# session keeps running the old version, new ones pick up the new one.
# Each old copy gets a unique name (a session may still hold the previous one);
# copies that no session uses anymore are deleted along the way.
Get-ChildItem $bin -Filter 'po.old*.exe' | ForEach-Object {
    try { Remove-Item $_.FullName -Force -ErrorAction Stop } catch {}
}
if (Test-Path $target) {
    $old = Join-Path $bin ("po.old-{0}.exe" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
    Move-Item $target $old -Force
}
Copy-Item (Join-Path $built 'local\po.exe') $target
Get-ChildItem $bin -Filter 'po.old*.exe' | ForEach-Object {
    try { Remove-Item $_.FullName -Force -ErrorAction Stop } catch {}
}

Write-Host "installed: $target"
& $target --version

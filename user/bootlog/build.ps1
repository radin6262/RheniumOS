$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS Boot Log"
Write-Host "========================================"

Set-Location $AppDir

Write-Host ""
Write-Host "Cleaning Boot Log..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for Boot Log"
}

Write-Host ""
Write-Host "Building Boot Log..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for Boot Log"
}

$BuiltBootLog = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\BootLog"

$OutputBootLog = Join-Path `
    $AppDir `
    "BootLog"

if (-not (Test-Path $BuiltBootLog)) {
    throw "Boot Log ELF was not found at: $BuiltBootLog"
}

Copy-Item `
    -Path $BuiltBootLog `
    -Destination $OutputBootLog `
    -Force

if (-not (Test-Path $OutputBootLog)) {
    throw "Failed to copy Boot Log ELF to: $OutputBootLog"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Boot Log build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputBootLog
Write-Host ""

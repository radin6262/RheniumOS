$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS USB Debug"
Write-Host "========================================"

Set-Location $AppDir

Write-Host ""
Write-Host "Cleaning USB Debug..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for USB Debug"
}

Write-Host ""
Write-Host "Building USB Debug..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for USB Debug"
}

$BuiltUsbDebug = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\UsbDebug"

$OutputUsbDebug = Join-Path `
    $AppDir `
    "UsbDebug"

if (-not (Test-Path $BuiltUsbDebug)) {
    throw "USB Debug ELF was not found at: $BuiltUsbDebug"
}

Copy-Item `
    -Path $BuiltUsbDebug `
    -Destination $OutputUsbDebug `
    -Force

if (-not (Test-Path $OutputUsbDebug)) {
    throw "Failed to copy USB Debug ELF to: $OutputUsbDebug"
}

Write-Host ""
Write-Host "========================================"
Write-Host " USB Debug build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputUsbDebug
Write-Host ""

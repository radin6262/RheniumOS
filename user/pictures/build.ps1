$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS Pictures"
Write-Host "========================================"

# ============================================================
# Go to Pictures project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean Pictures only
# ============================================================

Write-Host ""
Write-Host "Cleaning Pictures..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for Pictures"
}

# ============================================================
# Build Pictures
# ============================================================

Write-Host ""
Write-Host "Building Pictures..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for Pictures"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltPictures = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\Pictures"

$OutputPictures = Join-Path `
    $AppDir `
    "Pictures"

if (-not (Test-Path $BuiltPictures)) {
    throw "Pictures ELF was not found at: $BuiltPictures"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltPictures `
    -Destination $OutputPictures `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputPictures)) {
    throw "Failed to copy Pictures ELF to: $OutputPictures"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Pictures build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputPictures
Write-Host ""

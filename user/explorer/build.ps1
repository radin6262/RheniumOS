$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS File Explorer"
Write-Host "========================================"

# ============================================================
# Go to Explorer project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean Explorer only
# ============================================================

Write-Host ""
Write-Host "Cleaning File Explorer..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for File Explorer"
}

# ============================================================
# Build Explorer
# ============================================================

Write-Host ""
Write-Host "Building File Explorer..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for File Explorer"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltExplorer = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\Explorer"

$OutputExplorer = Join-Path `
    $AppDir `
    "Explorer"

if (-not (Test-Path $BuiltExplorer)) {
    throw "Explorer ELF was not found at: $BuiltExplorer"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltExplorer `
    -Destination $OutputExplorer `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputExplorer)) {
    throw "Failed to copy Explorer ELF to: $OutputExplorer"
}

Write-Host ""
Write-Host "========================================"
Write-Host " File Explorer build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputExplorer
Write-Host ""

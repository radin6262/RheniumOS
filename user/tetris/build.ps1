$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS Tetris"
Write-Host "========================================"

# ============================================================
# Go to Tetris project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean Tetris only
# ============================================================

Write-Host ""
Write-Host "Cleaning Tetris..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for Tetris"
}

# ============================================================
# Build Tetris
# ============================================================

Write-Host ""
Write-Host "Building Tetris..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for Tetris"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltTetris = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\Tetris"

$OutputTetris = Join-Path `
    $AppDir `
    "Tetris"

if (-not (Test-Path $BuiltTetris)) {
    throw "Tetris ELF was not found at: $BuiltTetris"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltTetris `
    -Destination $OutputTetris `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputTetris)) {
    throw "Failed to copy Tetris ELF to: $OutputTetris"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Tetris build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputTetris
Write-Host ""

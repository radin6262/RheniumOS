$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS System Info"
Write-Host "========================================"

# ============================================================
# Go to System Info project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean System Info only
# ============================================================

Write-Host ""
Write-Host "Cleaning System Info..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for System Info"
}

# ============================================================
# Build System Info
# ============================================================

Write-Host ""
Write-Host "Building System Info..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for System Info"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltSystemInfo = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\SystemInfo"

$OutputSystemInfo = Join-Path `
    $AppDir `
    "SystemInfo"

if (-not (Test-Path $BuiltSystemInfo)) {
    throw "System Info ELF was not found at: $BuiltSystemInfo"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltSystemInfo `
    -Destination $OutputSystemInfo `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputSystemInfo)) {
    throw "Failed to copy System Info ELF to: $OutputSystemInfo"
}

Write-Host ""
Write-Host "========================================"
Write-Host " System Info build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputSystemInfo
Write-Host ""

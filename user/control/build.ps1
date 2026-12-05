$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS Control Panel"
Write-Host "========================================"

# ============================================================
# Go to Control Panel project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean Control Panel only
# ============================================================

Write-Host ""
Write-Host "Cleaning Control Panel..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for Control Panel"
}

# ============================================================
# Build Control Panel
# ============================================================

Write-Host ""
Write-Host "Building Control Panel..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for Control Panel"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltControlPanel = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\ControlPanel"

$OutputControlPanel = Join-Path `
    $AppDir `
    "ControlPanel"

if (-not (Test-Path $BuiltControlPanel)) {
    throw "Control Panel ELF was not found at: $BuiltControlPanel"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltControlPanel `
    -Destination $OutputControlPanel `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputControlPanel)) {
    throw "Failed to copy Control Panel ELF to: $OutputControlPanel"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Control Panel build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputControlPanel
Write-Host ""

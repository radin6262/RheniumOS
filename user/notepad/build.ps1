$ErrorActionPreference = "Stop"

$AppDir = $PSScriptRoot
$TargetDir = Join-Path $AppDir "target"

Write-Host "========================================"
Write-Host " Building RheniumOS Notepad"
Write-Host "========================================"

# ============================================================
# Go to Notepad project
# ============================================================

Set-Location $AppDir

# ============================================================
# Clean Notepad only
# ============================================================

Write-Host ""
Write-Host "Cleaning Notepad..."
Write-Host ""

cargo clean `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo clean failed for Notepad"
}

# ============================================================
# Build Notepad
# ============================================================

Write-Host ""
Write-Host "Building Notepad..."
Write-Host ""

cargo build `
    --release `
    --target x86_64-unknown-none `
    --target-dir $TargetDir

if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed for Notepad"
}

# ============================================================
# Locate generated ELF
# ============================================================

$BuiltNotepad = Join-Path `
    $TargetDir `
    "x86_64-unknown-none\release\Notepad"

$OutputNotepad = Join-Path `
    $AppDir `
    "Notepad"

if (-not (Test-Path $BuiltNotepad)) {
    throw "Notepad ELF was not found at: $BuiltNotepad"
}

# ============================================================
# Copy final ELF beside the source
# ============================================================

Copy-Item `
    -Path $BuiltNotepad `
    -Destination $OutputNotepad `
    -Force

# ============================================================
# Verify
# ============================================================

if (-not (Test-Path $OutputNotepad)) {
    throw "Failed to copy Notepad ELF to: $OutputNotepad"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Notepad build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "Output:"
Write-Host $OutputNotepad
Write-Host ""

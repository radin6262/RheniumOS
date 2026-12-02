Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass


$ErrorActionPreference = "Stop"

$ProjectRoot = $PSScriptRoot

Write-Host "========================================"
Write-Host " Building RustyOS Userspace Applications"
Write-Host "========================================"
Write-Host ""

# ============================================================
# Build File Explorer first
#
# The kernel embeds it:
#
#     include_bytes!("../../user/explorer/Explorer")
#
# so it must exist before `cargo build`.
# ============================================================

Write-Host "[1/5] Building File Explorer..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\explorer\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "File Explorer build failed"
}

Write-Host ""
Write-Host "[1/5] File Explorer build complete."
Write-Host ""

# ============================================================
# Build Terminal second
# ============================================================

Write-Host "[2/5] Building Terminal..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\terminal\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Terminal build failed"
}

Write-Host ""
Write-Host "[2/5] Terminal build complete."
Write-Host ""

# ============================================================
# Build Launcher third
# ============================================================

Write-Host "[3/5] Building Launcher..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\launcher\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Launcher build failed"
}

Write-Host ""

# ============================================================
# Build Notepad fourth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/notepad/Notepad")
# ============================================================

Write-Host "[4/5] Building Notepad..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\notepad\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Notepad build failed"
}

Write-Host ""

# ============================================================
# Build Tetris fifth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/tetris/Tetris")
# ============================================================

Write-Host "[5/5] Building Tetris..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\tetris\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Tetris build failed"
}

Write-Host ""
Write-Host "========================================"
Write-Host " Userspace build complete!"
Write-Host "========================================"
Write-Host ""
Write-Host "File Explorer:"
Write-Host "  $ProjectRoot\user\explorer\Explorer"
Write-Host ""
Write-Host "Terminal:"
Write-Host "  $ProjectRoot\user\terminal\Terminal"
Write-Host ""
Write-Host "Launcher:"
Write-Host "  $ProjectRoot\user\launcher\Launcher"
Write-Host ""
Write-Host "Notepad:"
Write-Host "  $ProjectRoot\user\notepad\Notepad"
Write-Host ""
Write-Host "Tetris:"
Write-Host "  $ProjectRoot\user\tetris\Tetris"
Write-Host ""

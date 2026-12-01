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

Write-Host "[1/3] Building File Explorer..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\explorer\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "File Explorer build failed"
}

Write-Host ""
Write-Host "[1/3] File Explorer build complete."
Write-Host ""

# ============================================================
# Build Terminal second
# ============================================================

Write-Host "[2/3] Building Terminal..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\terminal\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Terminal build failed"
}

Write-Host ""
Write-Host "[2/3] Terminal build complete."
Write-Host ""

# ============================================================
# Build Launcher third
# ============================================================

Write-Host "[3/3] Building Launcher..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\launcher\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Launcher build failed"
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

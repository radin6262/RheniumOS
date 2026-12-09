Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass


$ErrorActionPreference = "Stop"

$ProjectRoot = $PSScriptRoot

Write-Host "========================================"
Write-Host " Building RheniumOS Userspace Applications"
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

Write-Host "[1/10] Building File Explorer..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\explorer\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "File Explorer build failed"
}

Write-Host ""
Write-Host "[1/10] File Explorer build complete."
Write-Host ""

# ============================================================
# Build Terminal second
# ============================================================

Write-Host "[2/10] Building Terminal..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\terminal\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Terminal build failed"
}

Write-Host ""
Write-Host "[2/10] Terminal build complete."
Write-Host ""

# ============================================================
# Build Launcher third
# ============================================================

Write-Host "[3/10] Building Launcher..."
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

Write-Host "[4/10] Building Notepad..."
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

Write-Host "[5/10] Building Tetris..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\tetris\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Tetris build failed"
}

# ============================================================
# Build Pictures sixth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/pictures/Pictures")
# ============================================================

Write-Host "[6/10] Building Pictures..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\pictures\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Pictures build failed"
}

Write-Host ""

# ============================================================
# Build Control Panel seventh
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/control/ControlPanel")
# ============================================================

Write-Host "[7/10] Building Control Panel..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\control\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Control Panel build failed"
}

Write-Host ""
Write-Host "[7/10] Control Panel build complete."
Write-Host ""

# ============================================================
# Build System Info eighth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/sysinfo/SystemInfo")
# ============================================================

Write-Host "[8/10] Building System Info..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\sysinfo\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "System Info build failed"
}

Write-Host ""
Write-Host "[8/10] System Info build complete."
Write-Host ""

# ============================================================
# Build USB Debug ninth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/usbdebug/UsbDebug")
# ============================================================

Write-Host "[9/10] Building USB Debug..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\usbdebug\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "USB Debug build failed"
}

Write-Host ""
Write-Host "[9/10] USB Debug build complete."
Write-Host ""

# ============================================================
# Build Boot Log tenth
#
# The kernel embeds it as well:
#
#     include_bytes!("../../user/bootlog/BootLog")
# ============================================================

Write-Host "[10/10] Building Boot Log..."
Write-Host ""

& powershell `
    -ExecutionPolicy Bypass `
    -File (Join-Path $ProjectRoot "user\bootlog\build.ps1")

if ($LASTEXITCODE -ne 0) {
    throw "Boot Log build failed"
}

Write-Host ""
Write-Host "[10/10] Boot Log build complete."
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
Write-Host "Pictures:"
Write-Host "  $ProjectRoot\user\pictures\Pictures"
Write-Host ""
Write-Host "Control Panel:"
Write-Host "  $ProjectRoot\user\control\ControlPanel"
Write-Host ""
Write-Host "System Info:"
Write-Host "  $ProjectRoot\user\sysinfo\SystemInfo"
Write-Host ""
Write-Host "USB Debug:"
Write-Host "  $ProjectRoot\user\usbdebug\UsbDebug"
Write-Host ""
Write-Host "Boot Log:"
Write-Host "  $ProjectRoot\user\bootlog\BootLog"
Write-Host ""

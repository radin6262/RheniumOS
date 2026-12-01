<#
.SYNOPSIS
    Builds RustyOS and flashes it onto a USB drive.

.DESCRIPTION
    Builds the UEFI disk image (kernel + FAT files volume), then either saves
    it as rusty-usb.img or writes it raw to a physical drive.

    Writing to a physical drive needs an elevated PowerShell session:

        Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','.\makeusb.ps1','-Drive','1'

.EXAMPLE
    .\makeusb.ps1
    Build and save .\rusty-usb.img.

.EXAMPLE
    .\makeusb.ps1 -List
    List physical drives without writing anything.

.EXAMPLE
    .\makeusb.ps1 -Drive 2
    Build and write the image to physical drive 2 (asks for confirmation).

.EXAMPLE
    .\makeusb.ps1 -Drive 2 -Force -Image .\rusty-usb.img
    Write an existing image to drive 2 without asking again.
#>

param(
    [int]$Drive = -1,
    [string]$Image = "",
    [switch]$List,
    [switch]$Force
)

Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass

$ErrorActionPreference = "Stop"

$ProjectRoot = $PSScriptRoot

# ============================================================
# Helpers
# ============================================================

function Write-Step {
    param([string]$Text)

    Write-Host ""
    Write-Host "==> $Text"
}

function Test-Administrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()

    $principal = New-Object Security.Principal.WindowsPrincipal($identity)

    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Find-RustyImage {
    $build = Join-Path $ProjectRoot "target\debug\build"

    if (-not (Test-Path $build)) {
        return $null
    }

    $found = Get-ChildItem -Path $build -Recurse -Filter "rusty-uefi.img" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1

    if ($null -eq $found) {
        return $null
    }

    return $found.FullName
}

function Show-Drives {
    Write-Host "Physical drives:"
    Write-Host ""

    Get-Disk |
        Sort-Object Number |
        ForEach-Object {
            $sizeGb = if ($_.Size -gt 0) { [math]::Round($_.Size / 1GB, 1) } else { 0 }

            $flags = @()

            if ($_.IsBoot) { $flags += "boot" }
            if ($_.IsSystem) { $flags += "system" }
            if ($_.BusType -eq "USB") { $flags += "usb" }

            $suffix = if ($flags.Count -gt 0) { " [" + ($flags -join ",") + "]" } else { "" }

            Write-Host ("  {0,2}  {1,-40} {2,8} GB  {3}{4}" -f $_.Number, $_.FriendlyName, $sizeGb, $_.BusType, $suffix)
        }

    Write-Host ""
    Write-Host "Use: .\makeusb.ps1 -Drive <number>"
}

# ============================================================
# List mode
# ============================================================

if ($List) {
    Show-Drives
    exit 0
}

# ============================================================
# Build
# ============================================================

if ([string]::IsNullOrWhiteSpace($Image)) {
    Write-Step "Building RustyOS"

    Push-Location $ProjectRoot

    try {
        & cargo build

        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed"
        }
    }
    finally {
        Pop-Location
    }

    $Image = Find-RustyImage

    if ($null -eq $Image) {
        throw "rusty-uefi.img was not found under target\debug\build"
    }
}
elseif (-not (Test-Path $Image)) {
    throw "image not found: $Image"
}

$Image = (Resolve-Path $Image).Path

$imageBytes = (Get-Item $Image).Length

Write-Host ""
Write-Host "Image: $Image"
Write-Host ("Size:  {0:N1} MiB" -f ($imageBytes / 1MB))

# ============================================================
# Save to a file
# ============================================================

if ($Drive -lt 0) {
    $destination = Join-Path $ProjectRoot "rusty-usb.img"

    Write-Step "Saving $destination"

    Copy-Item -Path $Image -Destination $destination -Force

    Write-Host ""
    Write-Host "Done."
    Write-Host ""
    Write-Host "To flash a USB drive, list the drives and pick the right number:"
    Write-Host "  .\makeusb.ps1 -List"
    Write-Host "  .\makeusb.ps1 -Drive <number>"
    Write-Host ""
    Write-Host "You can also write rusty-usb.img with Rufus, balenaEtcher or dd."
    Write-Host ""

    exit 0
}

# ============================================================
# Flash a physical drive
# ============================================================

if (-not (Test-Administrator)) {
    throw "writing to a physical drive needs an elevated PowerShell session (Run as administrator)"
}

$disk = Get-Disk -Number $Drive -ErrorAction SilentlyContinue

if ($null -eq $disk) {
    Show-Drives
    throw "no physical drive numbered $Drive"
}

if ($disk.IsBoot -or $disk.IsSystem) {
    throw "drive $Drive holds the system or boot volume; refusing to overwrite it"
}

if ($disk.BusType -ne "USB") {
    Write-Host ""
    Write-Host "WARNING: drive $Drive is not a USB drive (bus type: $($disk.BusType))." -ForegroundColor Yellow
}

$sizeGb = if ($disk.Size -gt 0) { [math]::Round($disk.Size / 1GB, 1) } else { 0 }

Write-Host ""
Write-Host "Target: drive $Drive - $($disk.FriendlyName) - $sizeGb GB - $($disk.BusType)" -ForegroundColor Yellow
Write-Host "This ERASES every partition and file on that drive." -ForegroundColor Yellow

if (-not $Force) {
    $answer = Read-Host "Type YES to continue"

    if ($answer -ne "YES") {
        Write-Host "Aborted."
        exit 1
    }
}

# ============================================================
# Dismount the drive's volumes so Windows releases them
# ============================================================

Write-Step "Dismounting volumes on drive $Drive"

Get-Partition -DiskNumber $Drive -ErrorAction SilentlyContinue |
    ForEach-Object {
        foreach ($accessPath in $_.AccessPaths) {
            try {
                Remove-PartitionAccessPath -DiskNumber $Drive -PartitionNumber $_.PartitionNumber -AccessPath $accessPath -ErrorAction Stop

                Write-Host "  released $accessPath"
            }
            catch {
                Write-Host "  could not release $accessPath (ignored)"
            }
        }
    }

# ============================================================
# Write the image
# ============================================================

Write-Step "Writing the image"

$bufferSize = 1MB

$source = [System.IO.File]::Open($Image, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)

try {
    $target = New-Object System.IO.FileStream(
        "\\.\PhysicalDrive$Drive",
        [System.IO.FileMode]::Open,
        [System.IO.FileAccess]::ReadWrite,
        [System.IO.FileShare]::None
    )

    try {
        $buffer = New-Object byte[] $bufferSize
        $written = 0L

        while (($read = $source.Read($buffer, 0, $bufferSize)) -gt 0) {
            $target.Write($buffer, 0, $read)

            $written += $read

            $percent = if ($imageBytes -gt 0) { [math]::Round(($written / $imageBytes) * 100, 0) } else { 0 }

            Write-Progress -Activity "Writing RustyOS" -Status "$written / $imageBytes bytes" -PercentComplete $percent
        }

        $target.Flush($true)
    }
    finally {
        $target.Close()
        $target.Dispose()
    }
}
finally {
    $source.Close()
    $source.Dispose()
}

Write-Progress -Activity "Writing RustyOS" -Completed

# ============================================================
# Verify the first megabyte
# ============================================================

Write-Step "Verifying"

$verifySize = [math]::Min([int64]$bufferSize, $imageBytes)

$expected = New-Object byte[] $verifySize
$actual = New-Object byte[] $verifySize

$source = [System.IO.File]::Open($Image, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)

try {
    $source.Read($expected, 0, $verifySize) | Out-Null
}
finally {
    $source.Close()
    $source.Dispose()
}

$target = New-Object System.IO.FileStream(
    "\\.\PhysicalDrive$Drive",
    [System.IO.FileMode]::Open,
    [System.IO.FileAccess]::Read,
    [System.IO.FileShare]::ReadWrite
)

try {
    $target.Read($actual, 0, $verifySize) | Out-Null
}
finally {
    $target.Close()
    $target.Dispose()
}

for ($i = 0; $i -lt $verifySize; $i++) {
    if ($expected[$i] -ne $actual[$i]) {
        throw "verification failed at offset $i"
    }
}

Write-Host "  first $verifySize bytes match"

Write-Host ""
Write-Host "Done. Eject the drive and boot the machine from it (UEFI)." -ForegroundColor Green
Write-Host ""

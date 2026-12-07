Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass


cargo clean

Get-Process rust-analyzer-proc-macro-srv | Stop-Process -Force


cargo build


$RheniumImage = Get-ChildItem `
    "D:\RustProjects\Rusty\target\debug\build" `
    -Recurse `
    -Filter "rhenium-uefi.img" |
    Select-Object -First 1 -ExpandProperty FullName

# A USB mass storage drive so the File Explorer's drive list also shows
# "USB Drive". The build's FAT volume image is copied to a scratch file:
# the bootloader reads the original as its ramdisk, so QEMU must not
# share it with the USB stick.
$FilesImage = Join-Path (Split-Path $RheniumImage) "rhenium-files.img"

$UsbImage = Join-Path $env:TEMP "rhenium-usb.img"

Copy-Item -Path $FilesImage -Destination $UsbImage -Force

# Input comes from the USB stack: qemu-xhci is the controller Rhenium drives,
# and usb-kbd/usb-mouse are attached to its root ports. Remove those three
# -device flags to run against the PS/2 controller instead (the kernel keeps
# both backends).
qemu-system-x86_64 `
    -machine q35 `
    -m 512M `
    -bios "C:\Program Files\qemu\OVMF.fd" `
    -device qemu-xhci,id=xhci `
    -device usb-kbd,bus=xhci.0 `
    -device usb-mouse,bus=xhci.0 `
    -drive "if=none,id=usbstick,format=raw,file=$UsbImage" `
    -device usb-storage,drive=usbstick,bus=xhci.0 `
    -drive "format=raw,file=$RheniumImage" `
    -serial stdio

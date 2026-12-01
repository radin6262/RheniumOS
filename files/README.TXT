RustyOS files volume
====================

Everything in this directory is packed into a FAT16 volume by build.rs and
carried inside rusty-uefi.img. The kernel mounts that volume at boot and the
Terminal reads it:

    ls            list the files
    cat HELLO.TXT print one

Add files or subdirectories here and they appear on the next build.

The files are providied to be packed by makeusb


============== Info ==============
the ramdisk may be modified via the makeusb rusty build tool.

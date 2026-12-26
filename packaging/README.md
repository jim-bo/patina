# Installing Patina

Patina is not signed yet, so each system warns the first time you open it.
This is expected for now.

## macOS (Apple silicon and Intel)

1. Open `patina-<version>-macos-universal.dmg` and drag **Patina** onto
   **Applications**.
2. The first time, macOS says Patina "cannot be opened because Apple cannot
   check it for malicious software" or that it is "from an unidentified
   developer". To open it anyway:
   - **macOS 14 Sonoma and older:** in Finder, right-click (or Control-click)
     Patina in Applications, choose **Open**, then **Open** again in the
     dialog.
   - **macOS 15 Sequoia and newer:** the right-click route was removed. Try to
     open Patina once, then go to **System Settings > Privacy & Security**,
     scroll down to the message about Patina and click **Open Anyway**, then
     confirm with your password.
   - **Terminal alternative (any version):**
     `xattr -dr com.apple.quarantine /Applications/Patina.app`

You only need to do this once per version.

## Windows (x86_64)

Unzip `patina-<version>-windows-x86_64.zip` anywhere and run `patina.exe`. If
SmartScreen shows "Windows protected your PC", click **More info**, then
**Run anyway**.

## Linux (x86_64)

Either run the AppImage:

```sh
chmod +x patina-<version>-linux-x86_64.AppImage
./patina-<version>-linux-x86_64.AppImage
```

or unpack the tarball and run `./patina`. Both need a working Vulkan or OpenGL
driver. They run on systems with glibc 2.28 or newer, such as Ubuntu 20.04
and Red Hat, Rocky or Alma Linux 8.

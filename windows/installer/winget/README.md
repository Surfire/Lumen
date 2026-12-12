# WinGet Packaging Status

WinGet manifests are intentionally paused because the `Lumen.Lumen` package
identifier is already occupied in `microsoft/winget-pkgs` by another
application:

- https://github.com/microsoft/winget-pkgs/tree/master/manifests/l/Lumen/Lumen

Do **not** re-introduce or submit manifests under `Lumen.Lumen`, and do not
recommend `winget install Lumen.Lumen` in documentation or website copy until a
new unique `PackageIdentifier` has been verified and accepted upstream.

Until then, install Lumen on Windows using the official GitHub Releases
artifacts (`Lumen-<version>-win64-setup.exe` or `Lumen-<version>-win64-portable.zip`):

- https://github.com/Surfire/Lumen/releases/latest

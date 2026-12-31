# OVP Studio 0.6.1 source and supplemental notices

These records supplement the [original 0.6.1 downloads](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.6.1). They leave the binaries, tag and published checksums unchanged. Keep these materials with the matching release.

## Studio and common components

- Get [Studio source at the release commit](https://github.com/TheMarco/OVP-Studio/tree/dbf8f8871575874c7d3e0ad27e2b4bd3b3a1c76c) or [download the source archive](https://github.com/TheMarco/OVP-Studio/archive/dbf8f8871575874c7d3e0ad27e2b4bd3b3a1c76c.tar.gz). Build from the repository root with the pinned toolchain and lockfiles. The [release workflow](https://github.com/TheMarco/OVP-Studio/blob/v0.6.1/.github/workflows/ci.yml) lists the platform prerequisites and build commands.
- Find registry downloads, source revisions and checksums in the [release inventory](https://github.com/TheMarco/OVP-Studio/blob/v0.6.1/SPDX-INVENTORY.json). Restore the pinned dependencies with `cargo fetch --locked` at the repository root and `npm ci` in `apps/desktop`.
- The [Rust supplement](rust.md) supplies the license text and source for 58 entries in the original Cargo notices. For FilmCraft and craft-libs, see the [separate MIT notices and exact Git revisions](../../../THIRD_PARTY_NOTICES.md#filmcraft-and-craft-libraries).
- The four standalone Rust SDK crates use [Apache-2.0](../../../LICENSE-APACHE). See the [shader guide](../../../OVP-Shader-SDK/README.md#license) and [shader license](../../../OVP-Shader-SDK/LICENSE) for the separately packaged shader material.

## Windows x64

Use these records in place of the original ZIP’s incomplete runtime source list.

1. Match the DLL or helper to its SHA-256 and source in [RuntimeFiles.json](RuntimeFiles.json). It covers 121 DLLs, FFmpeg and FFprobe. The three Studio executables come from the Studio source above.
2. Download the exact MSYS2 sources from [Runtime-sources.txt](Runtime-sources.txt). It supplies the 94 package records and corrects the split packages for x264, GCC, gettext and winpthreads. Verify the archive with its detached MSYS2 signature and the digest where provided. Extract it and run `makepkg-mingw -sCLf` in the directory containing the recipe from a UCRT64 shell. Match the installed dependencies to `BuildPackages.txt` and configuration to `FFmpeg-build.txt` in the original ZIP.
3. Include the [supplemental runtime notices](../../windows/RuntimeNotices.txt) with the bundled `Notices/` directory, [GPL text](../../../LICENSE) and [Apache text](../../../LICENSE-APACHE).
4. Include [Microsoft's loader notice](../../WebView2Loader.txt). The x64 loader comes from [Microsoft.Web.WebView2 1.0.3800.47](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47). The installed WebView2 Runtime is separate.

The original [Windows packaging script](https://github.com/TheMarco/OVP-Studio/blob/v0.6.1/scripts/package_windows.sh) builds the portable package. Use the corrected records above for source references.

## Mac arm64

Use the [60 source downloads and Git revisions](mac.md) with the exact recipes and patches in the app’s `Contents/Resources/Notices/` directory. The installed versions and file mapping are in `NativeOrigins.json`. The [app build script](https://github.com/TheMarco/OVP-Studio/blob/v0.6.1/apps/macos/scripts/build_app.sh) documents linking, bundling, library path changes and local signing.

Portions of this software are copyright © 2026 The FreeType Project (https://freetype.org). All rights reserved. See the [FreeType license and BDF and PCF driver notices](../../FreeType.txt).

## Ubuntu 24.04 amd64

See the [Debian packaging script](https://github.com/TheMarco/OVP-Studio/blob/v0.6.1/scripts/package_linux.sh). The package uses distribution libraries. For an installed dependency, run `dpkg-query -W -f='${source:Package}=${source:Version}\n' PACKAGE` and use the reported name and version with `apt source` after enabling matching source repositories. Installed copyright records are in `/usr/share/doc/PACKAGE/copyright`.

# Third-Party Notices & Software Bill of Materials (OVP Studio 0.3.0)

OVP Studio uses [GPL-3.0-or-later](LICENSE). The ovp-time, ovp-format, ovp-domain and ovp-sdk crates declare [Apache-2.0](LICENSE-APACHE). Individual schemas and specifications retain their own notices.

## Finding the source for a build

The [release archive](https://github.com/TheMarco/OVP-Studio/releases) links Studio source by tag. Each package includes the Cargo notices. The SPDX inventory lists source URLs and hashes for locked registry crates.

* macOS includes the installed Homebrew recipes under `Notices/` when available. Find the matching recipe using `NativeOrigins.json`. For FFmpeg, the recipe gives the source URL, checksum, patches and build options. Check `FFmpeg-build.txt` for the executable configuration.
* Windows includes `BuildPackages.txt`, `FFmpeg-build.txt` and `FFmpeg-source.txt` with the installed package version, upstream archive and MSYS2 packaging history. Match the package revision when obtaining patches.
* Linux uses the distribution's FFmpeg package. Use the matching distribution source package and its copyright records.

Before distributing a build, verify the exact corresponding sources for all bundled components, including build scripts and patches, are available alongside the release. A version list alone does not establish that.

The fallback typeface is Manrope Bold (Latin), copyright 2019 The Manrope Project Authors, distributed under the [SIL Open Font License 1.1](website/assets/fonts/Manrope-LICENSE.txt). The renderer uses the decompressed TrueType outlines from the website font.

## Inventory scope

Run `python3 scripts/generate_inventory.py` with Python 3.11 or newer to regenerate the workspace inventory. It covers the Cargo lockfile, the production npm graph, SQLite, FFmpeg and the AAF bridge. Build-only and optional packages appear in the lockfile. The application bundle adds the nested helper and library checksums. `NOASSERTION` marks unresolved licenses or provenance. The inventory does not certify distribution rights or availability of corresponding sources.

The AAF bridge embeds the unmodified pyaaf2 1.7.1 wheel, Copyright (c) 2017 Mark Reid, MIT. See `crates/ovp-io/vendor/pyaaf2-LICENSE`, also included as `Contents/Resources/pyaaf2-LICENSE` in Studio.

The color engine links OpenColorIO 2.1 or newer. Its native CPU processor is built from the installed development package. The XML importer uses the locked xml-rs crate. Linux packages depend on distribution libraries and their local copyright records under `/usr/share/doc`. The Windows packaging script includes MSYS2 license files and a package list. Check the notices and corresponding source for the specific build before distribution.

## Build-specific records

Inside the macOS app, see `Contents/Resources` for the following records.

- `SPDX-INVENTORY.json` lists all locked Rust packages, including optional and build-only components, and checksums of packaged helper binaries and libraries.
- `CargoNotices.txt` includes declarations and available root license, copyright and notice files from the locked registry packages.
- `NativeOrigins.json` maps bundled libraries to their local Homebrew formula, version, license metadata and available notice files under `Notices/`. Formula metadata may describe different build options than the installed executable. Run the included `ffmpeg -version` and `ffmpeg -L` to inspect that build.
- `pyaaf2-LICENSE` covers the embedded Python module. Python itself is supplied by the host.

The workspace also uses bundled SQLite through libsqlite3-sys. The fallback client uses a separate npm lockfile. Development and test dependencies may appear in the source inventory even when the native app does not use them.

## Apple System Frameworks (Linked Dynamically on macOS)
`AppKit`, `SwiftUI`, `Metal`, `QuartzCore`, `CoreVideo`, `VideoToolbox`, `CoreMedia`, `CoreText`, `CoreGraphics`, `CoreAudio`, `AudioToolbox`, `Speech`, `IOSurface`, `Foundation`, `Security`.

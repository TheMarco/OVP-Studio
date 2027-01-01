# OVP Studio 0.10.0 source and notices

The [suite downloads](https://themarco.github.io/NeuralCreativeSuite/#downloads) also include Neural Hub. The kit supplies its own source links, optional help model terms and runtime notices. The separate local model download is optional.

For Studio 0.10.0 use the [Studio source branch](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub) and [Neural Hub source](https://github.com/TheMarco/NeuralCreativeSuite). No 0.10.0 installers are published. Build from the project root with the pinned Rust toolchain, `Cargo.lock` and `apps/desktop/package-lock.json`. See the [build instructions](../../../README.md#build-on-apple-silicon) and [platform jobs](../../../.github/workflows/ci.yml) for prerequisites and commands.

## Shared components

- The [workspace inventory](../../../SPDX-INVENTORY.json) lists locked Rust and frontend packages. Restore dependencies with `cargo fetch --locked` from the root and `npm ci` in `apps/desktop`.
- [Third-party notices](../../../THIRD_PARTY_NOTICES.md) identify the FilmCraft and craft-libs revisions, the adapted Premiere fixture, the underlying parser and the libraries used by the app. The [distribution notes](../../README.md) explain the additional notices supplied with the packages.
- Studio uses [GPL-3.0-or-later](../../../LICENSE). The four Rust developer kit crates use [Apache-2.0](../../../LICENSE-APACHE). The [Shader SDK](../../../OVP-Shader-SDK/README.md#license) includes its own license.

## Installer records

- **Mac** — Open the app’s package contents and look in `Contents/Resources`. Use `NativeOrigins.json` and the recipes under `Notices/` to locate the native sources and patches. Check `FFmpeg-build.txt`, `CargoNotices.txt`, `FreeType.txt` and the bundle’s `SPDX-INVENTORY.json` for build options, notices and signed binary checksums.
- **Windows** — Extract the entire ZIP. In the Studio folder, match each bundled library or helper to `RuntimeFiles.json`. Use `Runtime-sources.txt` for corresponding MSYS2 source archives, checksums, recipes and patches. Keep `WebView2Loader.txt`, `RuntimeNotices.txt` and the component notices with the application.
- **Ubuntu** — The Debian package installs its records in `/usr/share/doc/ovp-studio/`. FFmpeg and other system libraries come from the distribution. Match their installed package versions with Ubuntu’s source packages and copyright files.

The [0.9.0 release](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.9.0) includes the corresponding Studio source, installer checksums, offline manual, MCP guide and SDKs. The collaboration tools use the existing local bridge. They ship without an LLM, model weights or an account with an AI provider.

The shared help work is a local development preview on `codex/shared-help` in both source trees. Use the matching checkouts to build it. Studio ships [offline retrieval](../../../crates/neural-help/LICENSE), manual and guides. Neural Hub carries the optional local inference helper, source references and model terms. No weights ship with either app. Hub has a separate broker and SwiftUI application. Studio links the Hub SDK. Its bundled Lucide artwork retains the [Lucide license](https://github.com/TheMarco/NeuralCreativeSuite/blob/main/catalog/LICENSE-lucide).

For earlier builds, see the [0.8.0 index](../0.8.0/README.md) and the [0.6.1 supplement](../0.6.1/README.md).

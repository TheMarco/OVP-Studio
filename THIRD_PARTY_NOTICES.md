# Third-Party Notices & Software Bill of Materials (OVP Studio)

OVP Studio uses [GPL-3.0-or-later](LICENSE). The ovp-time, ovp-format, ovp-domain and ovp-sdk crates declare [Apache-2.0](LICENSE-APACHE). The separately packaged Shader SDK retains the repository license. Individual schemas and specifications retain their own notices.

## Finding the source for a build

For Studio 0.10.0, use the matching Studio source archive and the [platform source and notice index](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub-preview/licenses/releases/0.10.0). The packages include the records that identify their native libraries and helpers.

The [release archive](https://github.com/TheMarco/OVP-Studio/releases) links Studio source by tag. See the [0.8.0 index](https://github.com/TheMarco/OVP-Studio/tree/main/licenses/releases/0.8.0) and the [0.6.1 source index and supplemental notices](https://github.com/TheMarco/OVP-Studio/tree/main/licenses/releases/0.6.1) for the original downloads. The SPDX inventory lists source URLs and hashes for locked registry crates. Unmodified MPL-covered crate sources are available at the versioned download URLs in that inventory.

* macOS includes the installed Homebrew recipes under `Notices/` when available. Find the matching recipe using `NativeOrigins.json`. For FFmpeg, the recipe gives the source URL, checksum, patches and build options. Check `FFmpeg-build.txt` for the executable configuration.
* On Windows, use `RuntimeFiles.json` to identify each DLL, its package and archive. `Runtime-sources.txt` lists the exact source archives, including MSYS2 build recipes and patches. See `RuntimeNotices.txt`, `Notices/` and `WebView2Loader.txt` for notices. Use the linked supplement above for the original 0.6.1 ZIP.
* Linux uses the distribution's FFmpeg package. Use the matching distribution source package and its copyright records.

Before distributing a build, verify the exact corresponding sources for all bundled components, including build scripts and patches, are available alongside the release. A version list alone does not establish that.

The fallback typeface is Manrope Bold (Latin), copyright 2019 The Manrope Project Authors, distributed under the [SIL Open Font License 1.1](website/assets/fonts/Manrope-LICENSE.txt). The renderer uses the decompressed TrueType outlines from the website font.

The Mac build uses FreeType. Portions of this software are copyright © 2026 The FreeType Project (https://freetype.org). All rights reserved. See `FreeType.txt` for the FreeType License and BDF and PCF driver notices.

## Ask Studio development builds

The optional local help feature is under development after 0.9.0. The `ovp-help-model` helper is GPL-3.0-or-later. It links the MIT-licensed llama.cpp and ggml runtime. [Source and attribution](licenses/ask-studio/README.md) cover the exact revision and the ggllm.cpp and YaRN contributions. Packaged copies include the original MIT notices under `licenses/ask-studio/` and the matching runtime source is a separate release asset.

Liquid AI, Inc. supplies the optional LFM3-1.7B model directly through [its Hugging Face repository](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF). Studio distributes no model weights. Read the [LFM Open License v1.0](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/blob/cd0c74c575b5c416f3011b5b4c298077f26ca8c2/LICENSE) before downloading. Its commercial terms apply separately from Studio’s GPL. The license and model manifest accompany the downloaded model. The packaged `licenses/ask-studio/` folder contains the same full license, model manifest and license guidance even when the model is absent.

## Website demonstration

*One Timeline* is a narrated, scripted demonstration of the Studio MCP bridge. The film and the Live gallery image use Dreamina video generated from original OpenAI images. The film features synthetic narration with ElevenLabs’ George voice and original music and effects generated with OpenAI Sound. The typeface is Manrope. The website publishes the finished material. The Studio software license does not grant rights to the providers’ services, voices or models. See the [Dreamina terms](https://dreamina.capcut.com/clause/dreamina-terms-of-service), [ElevenLabs terms](https://elevenlabs.io/terms-of-use) and [OpenAI terms](https://openai.com/policies/terms-of-use/).

## Inventory scope

Run `python3 scripts/generate_inventory.py` with Python 3.11 or newer to regenerate the workspace inventory. It covers the Cargo lockfile, the production npm graph, SQLite, FFmpeg and the AAF bridge. Build-only and optional packages appear in the lockfile. The application bundle adds the nested helper and library checksums. `NOASSERTION` marks unresolved licenses or provenance. The inventory does not certify distribution rights or availability of corresponding sources.

The AAF bridge embeds the unmodified pyaaf2 1.7.1 wheel, Copyright (c) 2017 Mark Reid, MIT. See `crates/ovp-io/vendor/pyaaf2-LICENSE`, also included as `Contents/Resources/pyaaf2-LICENSE` in Studio.

The color engine links OpenColorIO 2.1 or newer. Its native CPU processor is built from the installed development package. The XML importer uses the locked xml-rs crate. Linux packages depend on distribution libraries and their local copyright records under `/usr/share/doc`. The Windows packaging script includes MSYS2 license files and a package list. Check the notices and corresponding source for the specific build before distribution.

## Build-specific records

Inside the macOS app, see `Contents/Resources` for the following records.

- `SPDX-INVENTORY.json` lists all locked Rust packages, including optional and build-only components, and checksums of packaged helper binaries and libraries.
- `CargoNotices.txt` includes registry package declarations, source URLs, published notice files and reviewed supplements for crates whose archives omit those files.
- `NativeOrigins.json` maps bundled libraries to their local Homebrew formula, version, license metadata and available notice files under `Notices/`. Formula metadata may describe different build options than the installed executable. Run the included `ffmpeg -version` and `ffmpeg -L` to inspect that build.
- `pyaaf2-LICENSE` covers the embedded Python module. Python itself is supplied by the host.

The workspace also uses bundled SQLite through libsqlite3-sys. The fallback client uses a separate npm lockfile. Development and test dependencies may appear in the source inventory even when the native app does not use them.

## Apple System Frameworks (Linked Dynamically on macOS)
`AppKit`, `SwiftUI`, `Metal`, `QuartzCore`, `CoreVideo`, `VideoToolbox`, `CoreMedia`, `CoreText`, `CoreGraphics`, `CoreAudio`, `AudioToolbox`, `Speech`, `IOSurface`, `Foundation`, `Security`.

## FilmCraft and Craft libraries

Studio uses `filmcraft-audio-dsp` from [FilmCraft at df6f86f](https://github.com/storytold/filmcraft/tree/df6f86f4bbcee1177942ffbb1f375d3328f4da70) for beat-aligned music edits and waveform matching on longer recordings. The Premiere import tests also use an adapted FilmCraft project fixture.

Studio uses `craft-prproj` to read Premiere Pro projects and `craft-captions` for TTML, SCC and MCC exchange. These crates bring in `craft-timeline`, `craft-time` and `craft-xml`. All five come from [craft-libs at cdc0c31](https://github.com/storytold/craft-libs/tree/cdc0c31a0585ae0f2d9fe5b9409499134720c44f). The Premiere reader includes a port of [willluecke’s LLM Video Editor parser](https://github.com/willluecke/llm-video-editor/tree/1539ae2be12c0a783df86182dffb08dabef25ba1).

MIT License

Copyright (c) 2026 ArtCraft Team and the FilmCraft contributors

Copyright (c) 2026 ArtCraft Team and the craft-libs contributors

Copyright (c) 2026 willluecke

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Workflow acknowledgements

We thank these projects for the editing and verification ideas we implemented independently in Studio. These features use Studio’s existing engine and FFmpeg. They add no code, artwork or runtime dependencies from the four projects.

- [OpenCut Classic](https://github.com/OpenCut-app/opencut-classic) inspired the interactive Bézier editor and the keyframe clipboard.
- [KDE’s Kdenlive](https://github.com/KDE/kdenlive) inspired clip usage across sequences and background previews of selected ranges.
- [OpenShot](https://github.com/OpenShot/openshot-qt) inspired transitions driven by a still image or a movie.
- [MLT Framework](https://github.com/mltframework/mlt) inspired dynamic loudness leveling, timed flashes and audio pulses for sync checks, and frame comparisons for export quality.

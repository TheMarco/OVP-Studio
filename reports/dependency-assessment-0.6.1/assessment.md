# OVP Studio 0.6.1 · Dependency and licensing assessment

30 December 2026 · [Public release](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.6.1) · [Source at the release](https://github.com/TheMarco/OVP-Studio/tree/dbf8f8871575874c7d3e0ad27e2b4bd3b3a1c76c) · [Package evidence](inventory.csv)

## Decision

**Keep Studio under GPL-3.0-or-later and the four standalone SDK crates under Apache-2.0.** All eight proposed improvements have a plausible implementation using the libraries Studio already distributes. No new editor engine, service, model, media pack or license change is necessary for that route. This assessment covers design and distribution. Implementation and benchmarking remain open.

**Remediate the published Windows package first.** The WebView2 loader lacks its redistribution notice, and six source package names in its runtime manifest do not match MSYS2's actual source package names. Put a corrected notice and source index beside the existing downloads, then ship corrected packages. Also resolve the Cargo notice gaps and Mac attribution questions below. This assessment makes no changes to the published files.

I reviewed the eight proposals against the relevant upstream source files, component licenses, build targets and OVP release contents. The conclusions are engineering recommendations. Legal clearance requires a separate decision. Plugins, assets and dependencies can carry separate terms.

## Eight proposed features

| Feature | Upstream evidence | Recommended OVP implementation | Additional distributed dependencies |
|---|---|---|---|
| Find every use of a source clip | Kdenlive [clip instances by sequence](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/src/bin/projectclip.h#L228-L232) | Index the existing asset references by permitted cut and revision. Return sequence, track, timeline range and source range. Use the same read permissions for UI and MCP. | None |
| Background preview rendering | Kdenlive [preview manager](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/src/timeline2/view/previewmanager.cpp) | Render selected ranges with the current render path. Keep disposable previews outside the project. Invalidate on source, timing, effect or color changes, and never use stale previews for final export. | None. Budget disk space, cancellation and cache correctness. |
| Interactive Bézier easing | OpenCut Classic [curve math](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/apps/web/src/animation/bezier.ts) and [graph control](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/apps/web/src/timeline/components/graph-editor/bezier-graph.tsx) | Extend [OVP easing](../../crates/ovp-plan/src/studio/design.rs#L150) in Rust. Draw handles with SwiftUI and the existing React UI. Preserve authored keys and test cross-platform interpolation. | None. MIT reuse is possible for isolated code with the original notice. |
| Copy selected keyframes | OpenCut Classic [selection](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/apps/web/src/clipboard/handlers/keyframes.ts) and [paste command](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/apps/web/src/commands/timeline/clipboard/paste-keyframes.ts) | Use OVP parameter IDs, relative frame offsets and one undoable transaction. Reject incompatible targets. | None |
| Image and animated transitions | OpenShot [transition model](https://github.com/OpenShot/openshot-qt/blob/8ed4fbb688d6a845d219b1a87cae1d57f28e1efe/src/windows/models/transition_model.py) and [mask processor](https://github.com/OpenShot/libopenshot/blob/ab84b53978e3ac70bba3f772458efd247ffbe4e1/src/effects/Mask.cpp) | Feed a user-supplied grayscale asset into [OVP's transition path](../../crates/ovp-plan/src/spatial.rs). Start with still images. Check timing, relinking and media collection before allowing video masks. | None for already supported media. No upstream artwork. |
| Export synchronization test | MLT [generator](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/producer_blipflash.c) and [detector](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/consumer_blipflash.c) | Generate an original synthetic fixture with timed flashes and short tones. Measure decoded offsets near the start and end after export. Add to the existing [export verification](../../scripts/verify_shader_workflow.py) outside the shipping app. | None |
| Objective render comparison | MLT [VQM](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/qt/transition_vqm.cpp) | Use the existing FFmpeg executable in regression checks. Match frame timestamps, dimensions, color range and pixel format. Compare like-for-like exports using [PSNR](https://ffmpeg.org/ffmpeg-filters.html#psnr) and [SSIM](https://ffmpeg.org/ffmpeg-filters.html#ssim). Do not treat image similarity as a judgment of an intentional edit. | None when filters are available. Check capabilities per platform. |
| Dynamic loudness normalization | MLT [dynamic loudness](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/filter_dynamic_loudness.c) | Build an optional gain envelope using Studio’s [existing 48 kHz analysis and mixer](../../crates/ovp-audio/src/lib.rs#L958). Limit gain changes, protect silence and test peaks, pumping, seeks and preview/export agreement before enabling. | None expected. Validate the audio quality before committing to a design. |

The sync test and quality comparison belong in release verification first. Clip usage is the lowest-risk user-facing change. Preview caching has the greatest risk of showing stale work. New persistent curve or transition fields would require a separate compatibility decision for OVP documents and the SDK.

## What direct reuse would bring in

### OpenCut

The [current editor license](https://github.com/OpenCut-app/editor/blob/e668010778568641babef2cc40be4703ae6916d6/LICENSE) and [Classic license](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/LICENSE) are MIT with different copyright years. The [current README](https://github.com/OpenCut-app/editor/blob/e668010778568641babef2cc40be4703ae6916d6/README.md) directs users to Classic for the established implementation. Use the actual source repository’s notice. The inspected Classic code is credited to OpenCut, 2025–2026.

The math file imports a local animation type. The graph also uses React, local hooks and a [utility](https://github.com/OpenCut-app/opencut-classic/blob/cf5e79e919144200294fb9fed22a222592a0aeea/apps/web/src/utils/ui.ts) importing `clsx` and `tailwind-merge`. The clipboard commands depend on the editor core, timeline, animation model and WASM time utilities. **The math is the only piece I would consider reusing directly.** A new Rust implementation can share the behavior with the native Mac app. If translating source closely, retain the original copyright, permission and disclaimer in source and binary notices. [MIT terms](https://opensource.org/license/mit)

### Kdenlive

Both the [clip implementation](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/src/bin/projectclip.cpp#L1-L10) and [preview manager](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/src/timeline2/view/previewmanager.cpp#L1-L25) use `GPL-3.0-only OR LicenseRef-KDE-Accepted-GPL`. The [KDE alternative](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/LICENSES/LicenseRef-KDE-Accepted-GPL.txt) limits later versions to ones KDE accepts. A combined editor could use GPLv3 today, but those files cannot simply be relabeled as unrestricted GPL-3.0-or-later. Our own original files can keep their existing grants. Keep copied GPL implementation out of the standalone Apache SDK.

The [application build](https://github.com/KDE/kdenlive/blob/c101cb1407a74cfd2a451e9f82687f2f6f7bd480/CMakeLists.txt#L40-L152) draws on Qt 6, KDE Frameworks, MLT 7 with XML and FFmpeg. The selected concepts need none of that C++ UI or project infrastructure in Studio. Prefer an independent implementation. If adopting covered code, retain headers, license texts, modification notices and dates, and account for the combined distribution under [GPLv3 §§4–6 and 14](https://opensource.org/license/gpl-3-0).

### MLT Framework

The supplied link is an organization. This review covers the MLT components relevant to the proposed features. Shotcut and other applications in that organization are outside this dependency path.

- The two blipflash sources and dynamic loudness filter above declare **LGPL-2.1-or-later**. They use MLT services and frame handling. The [plus module](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/CMakeLists.txt#L46-L67) also links threads and can pull in FFTW when found. [FFTW describes its GPL licensing](https://www.fftw.org/faq/section1.html).
- Dynamic loudness uses libebur128 via the system or MLT’s embedded copy. The [embedded source license](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/ebur128/COPYING) is MIT. Its [queue header](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/plus/ebur128/queue/sys/queue.h) carries separate BSD attribution and non-endorsement terms. Recheck the exact version and headers if choosing that library.
- VQM is **GPL-3.0-or-later**, references earlier qsnr work and is [compiled under GPL3 in the Qt module](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/src/modules/qt/CMakeLists.txt#L90-L96). The [top-level build](https://github.com/mltframework/mlt/blob/48352602241c024fcf7716f4d6b95ec262882a84/CMakeLists.txt#L15-L45) enables GPL options. The framework’s top-level LGPL label cannot be used to classify every module.

Studio already links FFmpeg libraries through its [media bridge](../../crates/ovp-media/build.rs). The **Mac 0.6.1 executable** listed `psnr`, `ssim`, `ebur128`, `loudnorm` and `dynaudnorm`. Windows and Ubuntu filter availability remains untested. These filters need separate capability checks and are not proof of an exact match to MLT’s loudness behavior.

### OpenShot

The [Python transition model](https://github.com/OpenShot/openshot-qt/blob/8ed4fbb688d6a845d219b1a87cae1d57f28e1efe/src/windows/models/transition_model.py#L12-L40) is GPL-3.0-or-later and uses Qt bindings and the OpenShot library. The [C++ Mask implementation](https://github.com/OpenShot/libopenshot/blob/ab84b53978e3ac70bba3f772458efd247ffbe4e1/src/effects/Mask.cpp#L9-L24) is LGPL-3.0-or-later. The [library build](https://github.com/OpenShot/libopenshot/blob/ab84b53978e3ac70bba3f772458efd247ffbe4e1/src/CMakeLists.txt) includes OpenShot Audio, Qt, FFmpeg and OpenMP. Other paths can bring in optional dependencies such as ImageMagick and OpenCV. The [audio library](https://github.com/OpenShot/libopenshot-audio/blob/26db7e5a87fd0fb1578f363c5a60205d81e4c339/README.md#L45-L61) identifies GPLv3-or-later terms and JUCE components under GPLv3 or a commercial license. A standalone mask concept does not require this stack.

Use original procedural masks, user-supplied media or assets separately cleared for redistribution. The [OpenShot technique](https://www.openshot.org/files/user-guide/transitions.html#custom-transition) is useful even without its artwork. A close code translation still needs a license review. Independent implementation should use behavioral specifications, original code, original tests and original graphics. [U.S. Copyright Office guidance on ideas and expression](https://www.copyright.gov/help/faq/faq-protect.html)

### If an upstream library becomes necessary

Record the exact commit, files, changes, build flags, notices, runtime dependency tree and source delivery path. LGPL licensing can permit a combined application subject to conditions. Review the specific version, library changes, notice and license text requirements, the user's ability to modify and relink or replace the library, and any relevant installation information. A dynamic library name alone does not establish compliance. Review Mac signing constraints and the ability to run a compatible replacement. [LGPL 2.1 §§2, 4–6](https://opensource.org/license/lgpl-2-1) · [LGPL 3 §§3–4](https://opensource.org/license/lgpl-3-0) · [Qt obligations](https://www.qt.io/development/open-source-lgpl-obligations)

## Findings in the existing 0.6.1 release

These findings predate the four proposed integrations. No dependency from those four projects was added during this review. I found no direct dependency on their editor or framework packages in OVP’s locked inventory or identified native files. Shared low-level libraries such as FFmpeg are already present.

### 1. Windows loader notice · Correct now

The shipped `WebView2Loader.dll` matches both the x64 file in the Rust `webview2-com-sys 0.39.1` package and the x64 file in **Microsoft.Web.WebView2 1.0.3800.47**. SHA-256 is `86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5`. [Microsoft's distribution guidance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) treats this loader separately from the installed WebView2 Runtime.

The SDK's [actual license](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47/License) requires its copyright notice, conditions and disclaimer in documentation or materials accompanying binary distributions. A search of the Windows ZIP's non-executable files found no matching notice. The Rust bindings’ MIT label does not cover the Microsoft DLL. The [Windows packager](../../scripts/package_windows.sh#L27-L39) takes the loader from the Rust build, outside the MSYS2 notice collection path.

**Action.** Publish the precise SDK notice with the Windows download now. Bundle the SDK's complete `LICENSE.txt` under an unambiguous name in the next ZIP, record the DLL in the package inventory and fail packaging if the loader changes without review. Keep the Rust bindings’ separate MIT notices. No new Microsoft runtime needs to be bundled for this fix.

### 2. Windows runtime source references · Correct now

The portable ZIP contains **121 DLLs and five executables**. Of these, 120 DLLs plus FFmpeg and FFprobe map to 94 MSYS2 binary packages. The other files are the loader and three OVP executables. The 94 owners in `Runtime-sources.txt` were all accounted for. The [generator](../../scripts/windows_sources.py#L8-L36) constructs a base name by stripping the architecture prefix. That produces six wrong source package names.

| Installed package suffix | Correct source package | Shipped DLL |
|---|---|---|
| `libx264` | [mingw-w64-x264](https://packages.msys2.org/base/mingw-w64-x264) | `libx264-165.dll` |
| `gettext-runtime` | [mingw-w64-gettext](https://packages.msys2.org/base/mingw-w64-gettext) | `libintl-8.dll` |
| `libgcc` | [mingw-w64-gcc](https://packages.msys2.org/base/mingw-w64-gcc) | `libgcc_s_seh-1.dll` |
| `libgomp` | [mingw-w64-gcc](https://packages.msys2.org/base/mingw-w64-gcc) | `libgomp-1.dll` |
| `libstdc++` | [mingw-w64-gcc](https://packages.msys2.org/base/mingw-w64-gcc) | `libstdc++-6.dll` |
| `libwinpthread` | [mingw-w64-winpthreads](https://packages.msys2.org/base/mingw-w64-winpthreads) | `libwinpthread-1.dll` |

Only FFmpeg and x265 receive archive URLs and pinned hashes in the shipped runtime record. The `libx264` suffix fails the generator’s `x264` check, even though a correct digest is already in the source. The other 92 entries point to package pages, which can move on to newer versions. [MSYS2’s installed libx264 package](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-libx264) confirms the base.

All three codec archive hashes match the pins in the packaging script. I also located the exact JBIG-KIT and Xvid source packages. These are public source links for the installed versions. Archive hashes identify bytes and do not verify detached signatures.

| Source archive | SHA-256 | Evidence |
|---|---|---|
| [FFmpeg 9.1-4](https://repo.msys2.org/mingw/sources/mingw-w64-ffmpeg-9.1-4.src.tar.zst) | `310bf499df2fd9d9ee2c7fc9f9e02ebdbd30503024c7df39ae7e9598e5ead56f` | Exact record shipped. Includes recipe, source and patches. |
| [x264 0.165.r3222.b35605a-3](https://repo.msys2.org/mingw/sources/mingw-w64-x264-0.165.r3222.b35605a-3.src.tar.zst) | `6a4d3620201074edec84681aeb25ffa1eceaa9451f7347ca1448f532634eed55` | Pinned locally, omitted by name mismatch. [Header at recipe commit](https://github.com/mirror/x264/blob/b35605ace3ddf7c1a5d67a2eb553f034aef41d55/x264.h#L10-L14) allows GPLv2 or later. |
| [x265 4.4-1](https://repo.msys2.org/mingw/sources/mingw-w64-x265-4.4-1.src.tar.zst) | `98c99d4f06a5a40c92d9831dfcd06c1972ba2609c3358a2d184715f0a92e78da` | Exact record shipped. `source/x265.h` allows GPLv2 or later. |
| [JBIG-KIT 2.2-1](https://repo.msys2.org/mingw/sources/mingw-w64-jbigkit-2.2-1.src.tar.zst) | `e178cb1bc49ff50d9a8d4040b61f9a4784baf0b25618e8a3a03c09b83f42c0cb` | Package label says `GPL-2.0`. The inspected `libjbig/jbig.c` lines 13–15 explicitly allow later versions. |
| [Xvid 1.3.7-5](https://repo.msys2.org/mingw/sources/mingw-w64-xvidcore-1.3.7-5.src.tar.zst) | `400fb6859dcfbfa3f416098a3ff0cde2ca89daaae587b59dc34d150175d4841a` | Package label says `GPL`. The inspected `xvidcore/src/xvid.c` and `xvid.h` allow GPLv2 or later. |

The last two checks explain why ambiguous package metadata alone is insufficient to declare a GPLv2-only conflict. They do not establish the license of every file in a source archive.

**Action.** Resolve the actual package base and version from the package database when packaging. Pin package metadata, source archives, patches, hashes and build instructions alongside each release. Keep the DLL-to-package mapping and include non-MSYS2 files separately. Test the six split-package cases and a change of package version. The ZIP includes 144 files in its MSYS2 notices directory. Every license path advertised by the matched binary package records was present. Twenty of the 94 owners list no such path. Review those separately rather than treating that count as twenty missing licenses.

### 3. Corresponding source · Verify and publish a durable route

The public release provides the tagged Studio source and release files. Its body has no explicit native-source index. The [existing notices](../../THIRD_PARTY_NOTICES.md#finding-the-source-for-a-build) explain where to look inside each package, including Homebrew recipes and Windows package metadata. Some of those instructions require reconstructing the exact source, and the Windows document contains the errors above. I did not establish a complete, durable corresponding-source route for every bundled covered library.

For an online distribution using [GPLv3 §6(d)](https://opensource.org/license/gpl-3-0), provide equivalent access without extra charge and clear directions by the binaries when using another server. The distributor remains responsible for ensuring availability. Source for the relevant version can include local changes, build scripts and installation material. The applicable version and distribution method matter. [GPLv2 §3](https://opensource.org/license/gpl-2-0) and [LGPL 2.1 §§4–6](https://opensource.org/license/lgpl-2-1) have their own conditions.

**Action.** Add a versioned source page linked beside the Windows and Mac downloads, covering exact build inputs and instructions. Preserve matching sources that may disappear from rolling registries. A mirrored source bundle is a practical choice. Validate availability from a clean environment before redistributing. Keep old tags and hashes intact. A corrected package should have a new, identifiable build and checksums.

### 4. Rust and JavaScript notices · Reconcile the 21 candidates

The [workspace inventory](../../SPDX-INVENTORY.json) contains 657 records, including 648 Cargo entries, five production npm packages, Studio, SQLite, FFmpeg and the pyaaf2 wheel. The 648 comprise 625 registry packages, six Git dependencies and 17 workspace crates. They include optional, development, target-specific and build dependencies. A lockfile is broader than a shipped executable.

The three packaged Cargo notice files all have the same coverage. [The generator](../../scripts/generate_inventory.py#L19-L31) copies matching files at the root of registry packages. **58 of the 625 sections have a header alone.** Of those, 21 unique name/version pairs occur in one or more normal Cargo dependency trees. These are candidates for notice review. A root Apache license, for example, can already supply relevant license text. Some normal edges also lead to procedural macros whose code does not ship.

| Target and package roots | Normal dependency tree including roots | Header-only records in tree |
|---|---:|---:|
| Apple Silicon · FFI, CLI, MCP, SDK validator | 233 | 9 |
| Windows x64 GNU · desktop, CLI, MCP | 376 | 17 |
| Linux x64 GNU · desktop, CLI, MCP | 407 | 16 |

**Action.** In [the CSV](inventory.csv), filter `notice_evidence` to `header only` and exclude `outside normal trees`. Resolve each against the locked source and actual shipped code. Start with MIT-only `uuid-simd`, `vsimd`, `block`, `malloc_buf`, `dlopen2`, `dlopen2_derive` and the three `webview2-com` packages. Retrieve missing copyright and license materials from the matching version, including repository-level notices when necessary. Review `alloc-stdlib` for BSD conditions and `selectors` for MPL source access. Keep evidence for build-only exclusions.

Seven lockfile entries declare MPL-2.0. Where covered code is distributed, preserve applicable notices and supply a route to the corresponding MPL-covered source, including modifications. [Mozilla’s distribution FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/) explains the file-level obligations. All five production npm package names and versions appear in the Windows and Linux notice files. The six FilmCraft and craft-libs Git packages use the existing [separate MIT notices](../../THIRD_PARTY_NOTICES.md#filmcraft-and-craft-libraries). The two upstream copyright lines match the checked MIT texts. Their omission from the registry collector is deliberate.

### 5. Mac, Windows and Ubuntu build differences

| Distribution | Verified | Follow-up |
|---|---|---|
| Mac arm64 | The app inside the read-only disk image matched the release app tree. All 88 packaged binary hashes in its SPDX file matched. Of those, 84 native files map to 60 Homebrew formulas. All referenced recipes and notice paths exist. The four other entries are the engine, CLI, MCP and validator. | Retain exact Homebrew sources, patches and build inputs. Check required notices beyond the top-level files. The 88 hashes cover the recorded helpers and libraries. |
| Windows x64 | The ZIP includes a workspace-level inventory and separate native records. The [release script](../../scripts/package_windows.sh) copies the installed MSYS2 notices broadly. | Link the DLL hashes, corresponding package bases, build flags, licenses and sources to the Windows inventory. Record the loader independently. |
| Ubuntu 24.04 amd64 | The Debian archive lists 24 direct dependencies and two recommendations. It depends on distribution FFmpeg, OpenColorIO, GTK and WebKit packages. Its file list carries no private FFmpeg binary or native shared-library bundle. | Maintain the dependency list and distribution copyright references. System-installed components vary by machine. The package does include Rust binaries and frontend code, so the notice review still applies. |

**FreeType on Mac.** The native origin record selects FTL for `libfreetype.6.dylib` 2.15.0. Its sole recorded notice is an overview pointing to further terms. I did not find an explicit product credit in Studio’s own accompanying docs. The [FreeType project](https://freetype.org/license.html) offers alternatives. If retaining FTL, explicitly acknowledge FreeType in product documentation and package the complete [FTL text](https://spdx.org/licenses/FTL.html). Verify any separate driver notices. Record a different license selection only after checking the exact build.

**FFmpeg.** Mac records 9.0.2 with `--enable-gpl` and the Homebrew declaration GPL-2.0-or-later. Windows records 9.1-4 with `--enable-gpl` and `--enable-version3`. [MSYS2 declares GPL-3.0-or-later](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-ffmpeg). Neither captured configuration contains `--enable-nonfree`. The Windows and Linux workspace-level SPDX files leave the generic FFmpeg entry unresolved. The Windows build evidence can fill that gap. A distro dependency on Linux needs different treatment. Individual linked libraries still require review. [FFmpeg license and configure options](https://ffmpeg.org/doxygen/trunk/md_LICENSE.html)

### 6. Standalone SDK and assets

The [SDK packager](../../scripts/package_sdk.py#L12-L55) includes the [validator](../../OVP-Developer-Kit-v5/Cargo.toml), [time](../../crates/ovp-time/Cargo.toml), [format](../../crates/ovp-format/Cargo.toml) and [domain](../../crates/ovp-domain/Cargo.toml) crates. All four declare Apache-2.0. The release SDK lock contains 169 packages, including those four. It does not include the GPL editor crates, the FilmCraft Git packages or any of the proposed editor engines. Keep the SDK independent. [Apache’s compatibility explanation](https://www.apache.org/licenses/GPL-compatibility.html) describes why adding Apache code to a GPLv3 application differs from placing GPL code in an Apache library.

The SDK ZIP has a root Apache license. It also contains the shader kit, legacy documents, sample materials and optional vision setup files. The separately downloadable shader ZIP has no file named for a license, notice or copying terms. State the intended terms for shader examples, schemas, documentation and sample assets explicitly before encouraging reuse. Confirm ownership first. A dependency lock or a help-page reference does not mean all the referenced software is being redistributed. Existing [Manrope and pyaaf2 notices](../../THIRD_PARTY_NOTICES.md#inventory-scope) should remain with the app.

No OpenShot mask images, OpenCut stickers, templates, fonts or project logos are needed. For new assets, document authorship, attribution and redistribution rights independently. Copyright licenses do not by themselves establish that all codec patent rights are covered for every territory or distribution model. Commercial distribution and codec patent questions merit a separate legal determination. [FFmpeg’s patent discussion](https://ffmpeg.org/legal.html)

## Release checklist

1. Attach accurate loader attribution and a corrected native source index to the current downloads. Preserve the release tag and original hashes.
2. Correct the Windows base-name resolution and make loader/codec notice checks part of packaging. Keep matching source artifacts available.
3. Reconcile the 21 Cargo candidates, Mac FreeType credit, Windows packages without an advertised notice path and missing or ambiguous source declarations. Record each license choice and evidence for exclusions.
4. Clarify the rights for redistributing standalone shader examples and other SDK content. Keep GPL editor code outside the Apache crates.
5. For any of the eight changes, prefer existing OVP code and independently authored fixtures. Where code is reused, commit the exact upstream revision, file attribution and required notices with that change. Recheck both application packages and the standalone SDK after dependency changes.

## Evidence and limits

- Release baseline was [v0.6.1](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.6.1), GitHub release 504208002. I compared all ten asset digests with the live release, including the checksum file. All nine listed payloads also matched that checksum file. The local checkout at [2224fd4](https://github.com/TheMarco/OVP-Studio/commit/2224fd4a295656fa701fba373ad7a0a4e166495c) adds credits, help and a regenerated SDK archive. I used the **released** SDK archive when checking the package.
- The [907-row evidence file](inventory.csv) joins several views. It contains 657 workspace records, 88 Mac file records, 126 Windows file records, 26 Linux package relationships and 10 release assets. Several rows describe the same dependency in different packages. Each SHA-256 belongs to the row’s subject. Cargo registry checksums come from the inventory. MSYS2 source archive hashes are in the table above. Use this CSV alongside the existing SPDX document.
- Cargo scope came from locked, offline `cargo tree` normal-edge queries for `aarch64-apple-darwin`, `x86_64-pc-windows-gnu` and `x86_64-unknown-linux-gnu` with the roots above. The SDK flag indicates lockfile inclusion. Build tools, procedural macros, optional components, embedded sources and linker elimination can change what is actually shipped. A present notice path does not establish that its contents satisfy every condition.
- The [MSYS2 UCRT64 package index](https://repo.msys2.org/mingw/ucrt64/ucrt64.files) used for filename and package metadata had SHA-256 `c5fb8f362788921291c490338c553a656f92f6a732cc4f827a9c804a617a974e`. It matched 92 installed owner versions. I matched the remaining two DLLs byte-for-byte against archived [libass](https://repo.msys2.org/mingw/ucrt64/mingw-w64-ucrt-x86_64-libass-0.17.5-1-any.pkg.tar.zst) and [libunibreak](https://repo.msys2.org/mingw/ucrt64/mingw-w64-ucrt-x86_64-libunibreak-7.0-1-any.pkg.tar.zst) packages. Package metadata is reproduced as declared, including ambiguous labels. Windows source links in the CSV use the corrected bases or inspected archives.
- The analysis pins upstream files for the eight features. It does not clear unrelated modules, every possible optional build, the entire MLT organization, unbundled models or third-party user media. No upstream application was built. I did not rebuild each native library, verify every detached signature or establish complete source availability for all dependencies. Reassess changed commits and actual build configurations before distribution.

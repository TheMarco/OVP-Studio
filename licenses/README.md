# Distribution notices

Start with the [0.10.0 source and notice index](releases/0.10.0/README.md) for the preview. Earlier records include the [0.9.0 index](releases/0.9.0/README.md), the [0.8.0 index](releases/0.8.0/README.md) and the [0.6.1 supplement](releases/0.6.1/README.md) for the earlier downloads. The files here are inputs for packaging and for the source index. See [Third-party notices](../THIRD_PARTY_NOTICES.md) for Studio’s licensing and component credits.

## Ask Studio development builds

[Runtime notices and model terms](ask-studio/README.md) are separate. The packaged GPL helper statically links MIT-licensed llama.cpp and ggml. The optional model has a separate license and is downloaded directly from Liquid AI on request. All search and reading features work without it. Keep weights, partial downloads and private model directories out of releases.

Build with `python3 scripts/help_runtime.py`. The matching source asset is the unchanged `llama.cpp-<commit>.tar.gz` in `target/help-runtime-source/`. Its SHA-256 must match [runtime.json](ask-studio/runtime.json). Run `python3 scripts/test_release_notices.py` and check the installed licenses with the platform checks below. Review any new static components and original notices when changing the runtime pin.

## Rust

`scripts/generate_inventory.py` collects notice files from each locked registry archive. [The supplemental map](cargo/supplements.json) covers exact name/version pairs where the published crate lacks those files. It records a license available under the crate's declaration and points to the corresponding text. Crates offering Apache-2.0 as an alternative use the bundled Apache text when that option is selected.

Upstream links in the map point to the release commit from the crate’s VCS record or to the resolved version tag. The original `block` and `malloc_buf` packages identify their author in Cargo metadata and declare MIT. Their supplement preserves that attribution and supplies the MIT text without assigning an invented copyright date. The objc2 supplement retains the author’s licensing notes alongside the MIT terms. The CC0 and MPL texts come from the locked `dunce` and `cssparser` packages.

Run `python3 scripts/generate_inventory.py --check` after changing the lockfile. For a new missing notice, check the actual upstream version and add its text and mapping. The check also identifies unused mappings.

## Native packages

- [FreeType](FreeType.txt) includes the project credit and the license sections from `docs/FTL.TXT`, `src/bdf/README` and `src/pcf/README` in FreeType 2.15.0. See the [Mac source index](releases/0.6.1/mac.md) for the release hash and recipe.
- [WebView2](WebView2Loader.txt) reproduces the [Microsoft SDK notice](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47/License). Check the x64 DLL against the matching NuGet package when updating the loader. The packaging script pins the DLL and notice independently.
- [Windows runtime notices](windows/RuntimeNotices.txt) supplement the MSYS2 package notices. [Source digests](windows/sources.json) identify the exact MSYS2 archives used for review. The Windows package also contains the root GPL and Apache texts. Review changed archives and license terms when updating the runtime.

Run `python3 scripts/test_release_notices.py` for focused regression checks. For a new distribution, keep the versioned download links and build records with its release. Use the generated Windows runtime manifests and the Mac app’s bundled recipes to identify exact versions, patches and checksums. Check that the source archives remain available before publishing.

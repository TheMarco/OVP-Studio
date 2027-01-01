# Releasing OVP Studio

Documentation ships with every release, including previews and patch fixes. Prepare it on the same branch as the code. A small fix can have a one-sentence release summary and a link to the affected workflow.

## 1. Review what changed

Find the previous **published** tag with `gh release list --exclude-drafts`. Studio publishes previews, so the GitHub “latest” shortcut can miss the newest version. Compare the tag with the candidate using `git log --oneline <previous-tag>..HEAD` and `git diff --stat <previous-tag>`. Include work from all intervening commits.

Follow each change from the person using the editor to the files they receive. Describe what they can do, where the control is, which platforms support it and anything they must do when upgrading. Verify actual menu names and permissions with the shipping clients. Leave accurate historical requirements, previous notices and format versions intact.

| Review on every release | Where to make the change |
| --- | --- |
| Download, overview, highlights, install and build commands, platform differences, troubleshooting and roadmap | [README](README.md) and [roadmap](ROADMAP.md) |
| Homepage, examples, FAQ, download cards, social preview, screenshots, video captions and alternative text | [Site sources](website/README.md) and [templates](website/templates). Replace visuals when they no longer show the shipping workflow. |
| What’s new, upgrade and backup advice, step-by-step workflows, shortcuts, recovery, credits and help links | [Shared chapters](website/templates/chapters.html). These generate the online manual and the offline help used by both editors. |
| Agent tools, permissions, prompts, schema changes, new defaults, protocol examples and compatibility | [MCP guide](OVP-Developer-Kit-v5/MCP-GUIDE.md), [SDK guide](OVP-Developer-Kit-v5/README.md), [format reference](OVP-Developer-Kit-v5/OVP-Architecture-v5.md), schemas, samples and [shader SDK](OVP-Shader-SDK/README.md) as affected |
| App and installer metadata, quick start, Help and About links | Workspace and desktop manifests, lockfiles, [Mac scripts](apps/macos/scripts), [Windows](scripts/package_windows.sh) and [Ubuntu](scripts/package_linux.sh) packaging |
| Credits for borrowed code, inspiration, fixtures, media, fonts and dependencies | README, site, help, both apps’ [Credits](apps/StudioCredits.json), [third-party notices](THIRD_PARTY_NOTICES.md), [distribution notes](licenses/README.md), inventory and a matching [release source index](licenses/releases). Keep earlier indexes available. |
| GitHub release notes | Give the highlights, fixes, limitations, platform requirements, upgrade steps, source and download links. Check these against the tagged commit. |

## 2. Generate and check the candidate

Use Python 3.11 or newer from the repository root. The SDK refresh uses the workspace Rust toolchain and the offline Cargo dependency cache. The installer scripts use numeric versions such as `0.8.0` and matching tags such as `v0.8.0`. Mark a preview with GitHub’s prerelease flag. Set the workspace version in `Cargo.toml` and update the corresponding app metadata. Edit the hand-written highlights in the README, homepage and manual before generating files.

```sh
python3 scripts/release_docs.py --refresh
git diff --check
git status --short
```

This regenerates `OVP-Developer-Kit-v5/Studio-Help.html` and `OVP-Developer-Kit-v5.zip`, builds `website/dist/` and checks the pages and downloads. Commit the generated help and SDK ZIP plus `crates/ovp-help/guide/manual.json` with their sources. Run `cargo test --locked -p ovp-help --tests` after manual changes. The site output stays untracked. Inspect the site on desktop and mobile, then try manual search, the changed instructions, sample downloads and the offline Help menu.

Run `python3 scripts/release_docs.py` from the candidate checkout. It checks the existing files without regenerating tracked content. It compares the three release summaries with the preceding reachable version tag, ignoring changes to version numbers and HTML tags. Check the printed tag. If your checkout is shallow or the previous public tag differs, fetch the right tag and pass `--previous vX.Y.Z` to both commands. If no tag is available, the local check reports that the comparison was skipped. Resolve that before release.

Run the [platform checks](.github/workflows/ci.yml) and [notice checks](licenses/README.md). Package from the checked commit. Verify that installed Help and the MCP guide match the candidate on Mac, Windows and Ubuntu. Check the Mac quick start, signatures, installer names, extracted archives, checksums and matching source.

## 3. Publish and verify

For builds with Ask Studio, verify the packaged `ovp-help-model` on each platform and the `licenses/ask-studio/` directory beside the other notices. Confirm the model is absent on first launch, the manual works offline, and the optional model requires explicit license acceptance. Test installing, cancelling, removing and asking a question in an isolated profile on supported hardware. When updating either pin, review [the source and model licenses](licenses/ask-studio/README.md) and rerun the real-model checks. The original llama.cpp archive staged at `target/help-runtime-source/llama.cpp-<commit>.tar.gz` must accompany releases with the helper. Include its SHA-256 in `SHA256SUMS`. The publication check compares the uploaded digest to the runtime pin.

For an authorized release, keep the tag, GitHub release notes and binaries on the verified revision. Attach the three installers, matching source archive, `SHA256SUMS`, the MCP guide, both sample ZIPs, offline help, developer kit and shader SDK from the candidate. Use the [Pages instructions](website/README.md#github-pages) to set all three installer URLs, deploy the default branch and wait for the deployment to finish.

From the checkout that should now be public, with GitHub CLI access, run the read-only comparison.

```sh
python3 scripts/release_docs.py --published
```

It checks the named GitHub release, published documentation and samples, the README, roadmap, notices and guides on both the tag and `main`, four Pages routes and installer links. A staged rollout can show different platform versions. The final comparison expects all three downloads for this release. It checks that installer and source assets exist. Separately download and verify the actual files against the published checksums. Open the public site, follow the download and help links and confirm the shipping experience before calling the release live.

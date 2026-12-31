# OVP Studio website

The home page includes a workspace gallery, the Afterglow motion study, a two-shot trim demo, an exposure comparison and an interactive portrait crop. Follow the [release checklist](../RELEASING.md) for every version. Write the homepage highlights and FAQ alongside the manual’s What’s new section. Link each feature to its instructions. Navigation, upgrade and notice labels use the workspace version. Keep historical download notices tied to their release. Each installer card reads its own version from the linked release tag or filename. The technical reference renders the checked-in [format specification](../OVP-Developer-Kit-v5/OVP-Architecture-v5.md) and copies the versioned schemas and developer kit.

The [manual chapters](templates/chapters.html) supply the website and the offline help included in each app. Give every section an ID and an h2, and each h3 a unique ID. The chapter list and [local search](manual-search.js) use those headings. Search works from a file without a server. The [practice SRT](../OVP-Developer-Kit-v5/examples/north-atlantic.srt) is embedded in offline help and ships separately in its ZIP. After changing the chapters or SDK inputs, run `python3 scripts/release_docs.py --refresh` from the root. Commit the generated offline help and SDK ZIP. The [MCP guide](../OVP-Developer-Kit-v5/MCP-GUIDE.md) ships in the SDK, the app and the MCP resource. The site serves it at `assets/MCP-GUIDE.md` and `llms.txt`. The builder compares these sources and the editable Afterglow project with the SDK before publishing.

[Open the published site](https://themarco.github.io/OVP-Studio/)

## Preview

Run from the repository root with Python 3.11 or newer. No npm install, remote fonts or server runtime are required.

```sh
python3 scripts/release_docs.py
node --check website/app.js
node --check website/manual-search.js
python3 -m http.server 8080 --bind 127.0.0.1 --directory website/dist
```

Visit [the local site](http://127.0.0.1:8080/) or open `website/dist/index.html` directly. Each build replaces the contents of `website/dist/`. Edit the source templates, assets, stylesheet and JavaScript in `website/`.

For local installer testing, build the disk image first and use the command below. It copies the locally signed installer to the ignored preview folder. A normal rebuild removes that copy.

```sh
python3 website/build.py --local-mac /path/to/OVP-Studio-VERSION-arm64.dmg
```

## GitHub Pages

Select **GitHub Actions** as the Pages source in the repository settings. The [workflow](../.github/workflows/website.yml) checks pull requests and deploys the static artifact from the default branch on relevant pushes or a manual run. It derives source links and the Pages URL from the repository. Local test images are excluded from the public build.

- Set the optional repository variables `OVP_MAC_URL`, `OVP_WINDOWS_URL` and `OVP_LINUX_URL` to the direct HTTPS links for the published release assets for each platform when they are ready: a signed, notarized Mac DMG (Apple silicon, macOS 14+), a Windows x64 portable ZIP (unsigned preview, WebView2 required) and an Ubuntu 24.04 x86_64 `.deb`. `build.py` accepts the same links as `--mac-url`, `--windows-url` and `--linux-url`, validates each as HTTPS and only shows a download button for a platform whose URL was supplied. Until then, the site offers the source and build instructions.
- For a custom domain, set `OVP_SITE_URL` to its full base URL for social preview metadata.
- After changing any installer URL, run the website workflow on the default branch. Use `python3 scripts/release_docs.py --published` to compare the completed rollout with the release checkout.
- If the schema or spec changes, refresh the SDK ZIP using `python3 scripts/package_sdk.py` from the main workspace with Cargo’s dependency cache available. The website build checks the archive against the current spec and schemas.

## Artwork and examples

The SDK build indexes and validates the Afterglow project with the workspace’s offline `ovp-check`. After editing that sample, run `python3 scripts/package_sdk.py` before rebuilding the site. The site uses the same project and segment files as the SDK download.

The logo is derived from the supplied Studio app icon. OpenAI ImageGen made the reel, folder and two original North Atlantic stills. The sample is a 24 fps still-frame edit with a synthetic surf sound bed. Its ZIP contains the media, checked project and segment index. The browser demo previews the first two shots silently and downloads a ripple trim for the unmodified sample at revision 0. The exposure comparison uses Studio renders of frame 132 before and after a +0.8 EV edit.

The gallery shows the 0.9.0 Mac app’s SwiftUI workspace rendered offscreen at 1480 × 920 points at 2× scale. Open a temporary copy of North Atlantic and use frames 52 for Edit, 132 for Color and 94 for Agent Review. For bitmap capture the monitor uses the Studio CLI render at the same frame in place of its Metal surface. Agent Review shows a staged eight-frame dissolve between the first two shots. The online manual also shows the native Bézier, mask transition and dynamic loudness controls. The browser frame and social preview use site typography.

The Live view is a 2960 × 1832 capture from the scripted *One Timeline* session. It uses a motion-footage version of North Atlantic. The other three views use the downloadable still-image project. The demo uses real Studio edits driven through the MCP bridge. The prompt is an animated illustration of a typed request, and the voiceover is narration. When replacing the video, check that the poster, English WebVTT captions, transcript, Live screenshot, [credits](../THIRD_PARTY_NOTICES.md#website-demonstration) and sample instructions still agree. Only the finished film and web images belong here.

Manrope ships under its [SIL Open Font License](assets/fonts/Manrope-LICENSE.txt). The SVG sprite uses [Tabler Icons](assets/Tabler-LICENSE.txt) 3.53.0.

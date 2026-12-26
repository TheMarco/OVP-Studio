# VIEW-001: Native macOS `CAMetalLayer` Viewer Host & Audio Clock Report

**Status** — Historical component measurements. See [current release evidence](v0.1-acceptance.md) for open qualification work.  
**Date:** 2026-12-25  
**Target Hardware:** Apple M3 Max (macOS arm64)  
**Implementation:** `crates/ovp-viewer` (`native/ovp_viewer_bridge.m` + `src/lib.rs`), `crates/ovp-audio` (`AudioClockController`), `apps/desktop/src-tauri`  
**Raw Measurement Artifact:** `reports/view001-m3max.json`

---

## 1. Host Architecture & Popover Clipping Resolution

A well-known failure mode when embedding native video views inside desktop web shells (`WKWebView` / Electron / Tauri) is **z-order clipping**, where a native child `NSView` placed *above* the webview occludes HTML popovers, dropdown menus, and modal dialogs.

`crates/ovp-viewer` resolves this structurally by implementing **three explicit host modes** (plus an offscreen `CAMetalLayer` mode for headless GPU CI/benchmarks):

1. **Primary — Underlay (`HostMode::Underlay`):** Configures `tauri.conf.json` (`macOSPrivateApi: true`, `transparent: true`), sets `drawsBackground = NO` on the `WKWebView`, mounts `OvpMetalHostView` (`CAMetalLayer`, `pixelFormat = BGRA8Unorm`, `framebufferOnly = NO`) directly **below** the `WKWebView` (`NSWindowBelow`), and reveals the live Metal frame through a transparent monitor cutout (`.monitor-frame-wrap.underlay-cutout`). This arrangement is designed to keep WebView menus and dialogs above the video. The offscreen benchmark cannot verify window stacking or clipping.
2. **Fallback A — Front Child (`HostMode::FrontChild`):** Mounts `OvpMetalHostView` above `WKWebView` (`NSWindowAbove`) with explicit CSS-to-AppKit Y-flipped rect synchronization and Retina `contentsScale` / `drawableSize`.
3. **Fallback B — Detached Monitor (`HostMode::Detached`):** Spawns a separate resizable native `NSWindow` hosting `OvpMetalHostView` for dual-monitor or clean-feed review.

---

## 2. Measured M3 Max Viewer & Audio Clock Benchmarks (`./target/release/ovp bench view001`)

| Metric | Measured Result | V4 Requirement / Gate |
|---|---|---|
| **Live Zero-Copy Present to `CAMetalLayer` (60 frames)** | **p50 4.43 ms / p95 5.99 ms** (`60` zero-copy CV frames, `3` pooled textures) | Well inside 16.67 ms (60 Hz) & 33.3 ms (30 Hz) frame budgets |
| **Dynamic Resize (`1080p ↔ 4K`, 2× Retina `drawableSize`)** | **0.065 ms** (up), **0.053 ms** (down) | Three pooled textures observed at the end of this short run |
| **Rapid Scrub Generation Cancellation (100 rapid seeks)** | **99 / 99 stale tickets dropped cleanly**, `1` latest ticket presented | Zero stale-frame flash (`V4 §5.1 #7`) |
| **CoreAudio Lock-Free Master Clock (`cpal` + `ringbuf`)** | `48,000 Hz`, hardware stream active, **0 underruns**, **-4.02 ms** drift over 260 ms | Short hardware clock sample. Long playback and callback profiling remain open. |

---

## 3. Earlier UI integration notes
- Wired into `apps/desktop/src-tauri` via `preview_configure`, `preview_detach`, `preview_render_frame`, and `transport_set`.
- Live browser verification at `1440×900` confirmed `0` console/page errors, responsive `ResizeObserver` viewport layout, crisp native `[popover]` View Options menu anchored below its trigger without clipping, and working Before/After split-wipe comparison.

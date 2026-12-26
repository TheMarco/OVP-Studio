## 7. Runtime and build boundaries

```mermaid
flowchart TD
  UI[Timeline and inspector] --> Host[Project session]
  CLI[CLI] --> Host
  MCP[Agent bridge] --> Host
  Host --> Domain[Typed reducer and validation]
  Domain --> Store[Revision store and portable JSON]
  Domain --> Plan[Immutable render plan]
  Plan --> Video[Picture adapter]
  Plan --> Mix[One audio mixer]
  Video --> Viewer[Native viewer]
  Mix --> Device[Audio device clock]
  Video --> Export[Output muxer]
  Mix --> Export
  Host --> Jobs[Job supervisor]
  Jobs --> Candidate[Validated take]
  Candidate --> Host
```

| Workspace path | Implementation boundary |
|---|---|
| apps/desktop, apps/cli, apps/mcp | Thin shell, human/JSON CLI, stdio bridge. Each submits the same intents. |
| crates/ovp-format, ovp-time | Serde DTOs, checked fractions, sample/frame conversion, schema fixtures and migrations. |
| crates/ovp-domain | Pure validation, command reducer, changed paths, interval dependencies. Keep a native-library-free test target. |
| crates/ovp-session, ovp-store | Single writer, grants and authorization, journal, receipts, heads, events and recovery. |
| crates/ovp-media, ovp-plan | Probe, stream identities, proxy mapping, immutable picture/audio plans, content digests. |
| crates/ovp-metal, ovp-mlt, native/ | Primary native VideoToolbox/Metal/wgpu compositor adapter plus optional feature-gated MLT comparator behind versioned C shims. Build one production picture backend. |
| crates/ovp-audio, ovp-color, ovp-viewer | Mixer, source/display transforms, device callback and native surfaces. |
| crates/ovp-jobs, ovp-providers, ovp-plugin, ovp-interchange | Persistent work queues, external clients, restricted workers and adapters. |
| packages/contracts, packages/ui | Generated DTOs, tool schemas, inspector metadata, original editor UI. |
| schemas, fixture, tests, evidence, reviews | Preserve the pack's conformance cases, source trace and selected engine results. |

Use a Cargo workspace and a pinned frontend lockfile. Enable pure format and domain tests on all platforms without native libraries. Link native backends through isolated sys crates. Generate declarations from the pinned headers. A bridge owns one foreign session on one render thread until the upstream guarantees allow a wider lifetime. Use opaque tokens, one matching release function per allocation and status errors across C boundaries. Catch C++ exceptions inside the shim. Expose no raw handle to the agent or WebView. Compile a new immutable graph off the transport thread, then swap at a safe presentation boundary.

Proposed interfaces describe ownership. The method names belong to our adapter.

```rust
trait PictureSession {
    fn capabilities(&self) -> Capabilities;
    fn compile(&mut self, plan: &PicturePlan) -> Result<GraphId, MediaError>;
    fn request(&mut self, graph: GraphId, request: FrameRequest)
        -> Result<FrameTicket, MediaError>;
    fn discard_before(&mut self, generation: u64);
}
trait Session {
    fn validate(&self, actor: &Actor, request: &Transaction) -> Result<Diff, EditError>;
    fn commit(&mut self, actor: &Actor, request: Transaction) -> Result<Receipt, EditError>;
}
```

A frame ticket binds the sequence, revision, frame, generation, pixel format, plane layout, color state, residency and release fence. An export worker pins the entire media manifest and uses a separate graph. On scrub, supersede previous generation requests, keep a short neighborhood warm, cancel obsolete work and suppress late frames. During ordinary playback use the corrected device clock. Without audio use a monotonic clock. Drop late picture frames in preview only, count misses visibly and reduce quality when enabled. Export every required frame exactly once.

## 8. Rendering strategy and evidence

### 8.1 The decision to make first

The explicit FFmpeg float graph is the color reference oracle for the golden dissolve test (`golden/check_dissolve.py`), passing 0 / 18,432 failures on both Linux x86-64 and macOS arm64. MLT 7.30's default exposure + luma recipe failed all 18,432 interior samples (`evidence/linux-mlt-7.30-dissolve.json`), and `libopenshot` is **rejected** for ADR-002 because it requires Qt, converts frame rates to `double`, uses 1-based frame indexing, and risks `QImage` CPU materialization.

Make **FFmpeg (`libavformat`/`libavcodec` + VideoToolbox) decode → small native Metal linear RGBA16F compositor (+ `wgpu` portability check) → VideoToolbox/FFmpeg encode + single Rust audio mixer** the **primary P0 candidate** in `ENG-001`. Keep the initial compositor narrow: transfer decode (`srgb`, `bt1886`, `rec709`), `core.crop`, `core.transform`, `color.exposure`, `core.opacity`, premultiplied linear dissolve, fades, and explicit output transfer encoding. Pinned MLT 7.42 (`placebo`) remains an optional benchmark comparator only if warranted; do not block P0 on wrapping MLT or `libopenshot`. One renderer owns a given job. Mixing timeline engines frame by frame would impose multiple timing and color conventions.

On this Linux x86-64 host, melt 7.30.0 and FFmpeg 7.1.6 produced all required numbered frames for a 320 × 180 silent lossless PNG-in-MOV source. For this fixture only, the source index is floor(sourceIn × fps). MLT receives inclusive out = first + count − 1. The tool exercised both the isolated adapter and the transaction-driven path. All cuts passed exact RGB, count, timestamp, source ID and duration checks. A deliberately late first frame was detected. The local run used `mlt_image_format=rgb` and `pix_fmt=rgb24`. Setting both options to rgb24 preserved timing and frame IDs but changed the RGB bytes on this build. Retain both tests. An FFmpeg trial with passthrough cadence also produced an incorrect decoded count. Metadata alone cannot certify an export.

This does not establish equivalence for nonuniform PTS, differing source rates, compositing, long GOPs, audio, HDR or hardware decoding. Run those tests separately using the exact production build. For a mixed-rate clip the first integer source index is insufficient. Compile the whole source presentation map and compare expected source ID at each output timestamp. If an engine cannot reproduce it, preconform that stream with an explicit sample map and preserve the original reference.

### 8.2 Native display and Apple Silicon

1. Instrument first. Log decoder selection by codec/profile and dimensions, decoded pixel type, color attachments, every conversion and CPU/GPU transfer, command completion, presentation latency, resident memory and dropped frames. Test M3 Max on H.264, HEVC 10-bit and ProRes with hardware enabled and disabled. Report each fallback.
2. **Prototype and compare two Tauri 2 + `CAMetalLayer` hosting modes in `VIEW-001`:**
   - **Underlay mode (preferred if clean):** Place the native `CAMetalLayer` **behind** a transparent `WKWebView` with a transparent CSS cutout over the monitor rectangle. React dropdowns, context menus, popovers, and modals composite naturally over video with zero native z-order clipping while keeping zero-copy Metal presentation.
   - **Front child `NSView` + detached native monitor fallback:** Mount a child `NSView` updated on the main thread (routing overlays natively or avoiding the rect), falling back to a detached native monitor window if embedded synchronization or resize jank fails acceptance.
   Verify resize, scrolling, z-order, input routing, full screen, occlusion, and display changes on both paths.
3. When the chosen decoder exposes compatible CVPixelBuffers, retain the backing resources and CVMetalTexture views through command completion. Use CVMetalTextureCache to view the supported plane formats. Choose per-format range and matrix conversion for bi-planar YUV, keeping linear RGBA16F intermediates where supported. Tag the output surface and match the display transform exactly once. Hand off compatible buffers to VideoToolbox encoding only after synchronization. Where the backend returns CPU images, document the upload explicitly.
4. Start with three frames in flight. Pool surfaces, track GPU fences, limit cache by memory pressure and keep only necessary layers resident. One 3840 × 2160 RGBA16F surface costs about 63.3 MiB before overhead. Unified memory still requires correct lifetimes and bounded queues. Use Instruments and a GPU capture to verify reuse. A hardware decode checkbox cannot prove end-to-end residency.
5. Evaluate wgpu for portable effects on Metal, Vulkan or DX12. External texture import is a version-specific interoperability test. Direct native bridges may be needed. Test Windows D3D11/DXGI and Linux VAAPI/Vulkan sharing independently. Keep a CPU and proxy path for unsupported combinations. A stable render plan never assumes Metal, Vulkan or a specific pointer type.

### 8.3 Color, media and sound

Use one scene evaluation for viewer, review frame and export. Decode using explicit per-stream metadata (`duration`, `startOffset`, `color`) and verify shaders against `golden/check_dissolve.py --transfer-vectors` so `srgb/rgb/full` (`1-13-0`), `bt709/rgb/full` (`1-1-0`), and `bt709/yuv/limited` (`1-1-1`, BT.1886 display view) never silently substitute for one another on macOS QuickTime/ColorSync. Normalize orientation and aspect. Convert into linear-rec709 working space before grading and compositing. Separate color transforms from creative looks. Use a single view transform (`rec709-bt1886` or `srgb`) for the display, and a separate explicit encoding transform with matching NCLC container tags for output. Apply range conversion and dithering once. Gate effect availability by verified precision. A Rec.709 SDR profile can ship independently of wide-gamut grading. Qualify OCIO configs, high-bit-depth transforms and HDR metadata with test ramps before enabling delivery profiles. If libplacebo is used for resizing or tone mapping, explicitly disable any equivalent transform in other layers.

Keep cache identity separate from asset identity. A proxy manifest maps source presentation intervals to proxy presentation intervals, preserving stream, rotation, timing, audio alignment and interpretation. A seek can pick a nearby proxy frame while a verified final render must use the approved original. Indicate proxy-only preview and require a deliberate choice for a proxy export. Invalidate cached ranges by source digest, mapped time, effect implementation parameters, quality, color config, dependent children and engine version. A rename does not invalidate the pixel cache.

Route decoded audio into 48 kHz planar floating-point buffers. Evaluate clip automation, strip processing, gain and pan, then sum to one stereo bus. Define mono equal-power pan using angle (pan+1) × π/4. For the initial stereo balance leave the favored channel untouched and attenuate the opposite channel by cos(abs(pan) × π/2). Verify the Audacity adapter against that definition. Monitor peak and clipping. Apply limiting or loudness normalization only as explicit, visible processing. Use a producer queue for reads and state changes. The device callback cannot block, allocate or touch files. Keep latency and priming compensation in the source map. A resampler is not a pitch-preserving time stretcher. Gate retimed audio until a tested implementation exists.

### 8.4 Delivery

For the first deliverable profiles offer verified lossless test output, a widely playable SDR format where the encoder is available and cleared, a production mezzanine and PCM WAV. Validate profile, dimensions, fps, pixel format, stream layout, compression policy, target color and range. Never accept arbitrary command-line strings. Expand frame ranges to exact sample intervals. Stage temporary output beside the destination. Verify by decoding frame boundaries, counts, timestamps, sample counts after codec delay, color and channel metadata. Publish atomically after flush. A cancellation or failed verification leaves the previous destination intact. Keep a record of project, asset and dependency digests, encoder options and platform. Bit-for-bit identical container output across devices is outside the guarantee.

## 9. AI workflows and the plugin SDK

### 9.1 Script to a reviewable sequence

1. Assign stable scene and shot references. Link the original script and its content hash. Split source analysis by asset and stream. Run local speech recognition or an approved remote service. Preserve timing confidence and edits to text.
2. Build an index of shot intervals, transcript segments, embeddings and annotated frame samples. Search a specific character, object, dialogue line or composition. Each result must offer source frames and playable evidence. A semantic similarity score alone cannot identify an approved take.
3. Have the agent propose an assembly with exact clip references, time ranges, narrative purpose and any unresolved choices. Represent planned footage as a typed placeholder clip and keep true editorial gaps distinct. Ask for a new shot only as a distinct generation request. A request to close a gap never automatically authorizes spending.
4. Generate transactions against a review branch. Check duration, dialogue coverage, locked sections, title safe areas, source handles, peaks and offline media. Sample each cut on both sides. Render a review range when timing or movement matters. Highlight the uncertain scenes and timing choices.
5. The editor can replace one take, shorten another and approve the rest. Compare to main. If the branch head changed, account for those edits before applying. Retain all accepted source assets, captions, original takes and the revision that produced each export.

For a text cut, map word positions back to source time and then every occurrence on the timeline. Show the chosen occurrence. A dialogue-only trim uses exact sample positions. A linked picture trim quantizes to frames with a preview of affected sound. Re-run captions only for touched ranges. For vertical delivery, create a new sequence with the same asset IDs, update dimensions and local transform curves per shot, and reflow captions. Keep the horizontal master available.

### 9.2 Job lifecycle

`schemas/job-intent.schema.json` defines the data and budget boundary. The action-specific adapter additionally validates settings. An amount of zero permits no spend. A missing provider quote is unknown. Use integer millionths of the declared currency, with amount, currency, expiration and input digests bound to authorization. Never treat local transport alone as proof a service is free.

Persist queued → running → succeeded or failed. A cancellation goes through cancel_requested, then cancelled when confirmed. A lost connection or crashed worker can leave an interrupted job. Look up provider state by a durable request ID before retrying. Record external completion separately from local application. A successful job produces a staged artifact. Probe actual bytes, frame count, stream layout, PTS, crop, mask alignment and checksum before registration. Recheck destination revision and selected take. A stale result stays in the take tray. A reroll creates a new derivative, preserving its siblings. Remove temporary files under an explicit cache policy. Keep accepted and historically reachable takes.

Optional workers include whisper.cpp for transcript timing, a segmentation model such as SAM 2 for source-aligned masks, and approved ComfyUI workflows for generated plates. Verify each runtime, weight license, model revision and local device compatibility separately. Input prompts, nodes, model output and downloaded filenames cannot confer permissions. Mask generation stores points, source hash, time mapping, resolution, crop and confidence for later correction. A mask effect requires a corresponding installed package or an approved bake. Do not silently substitute an image filter. Audio cleanup and stems use the isolated workflow in §11.2. Imports of user-provided material retain provenance.

### 9.3 Plugin contract

The included `schemas/plugin.schema.json` is the installation manifest for a macro, effect or provider. Package identity, verified digest, platform, dependencies, declared license, API range and entry component are recorded by the installer. The checked example below declares a host-known preset that emits an ordinary exposure effect.put. No executable is embedded.

```json
{
  "apiVersion": "4.0.0-draft.1",
  "id": "org.ovp.exposure",
  "version": "1.0.0",
  "name": "Exposure preset",
  "license": "Apache-2.0",
  "kind": "macro",
  "permissions": [
    "proposal.write"
  ],
  "entry": {
    "runtime": "declarative",
    "component": "exposurePreset"
  },
  "controls": {
    "stops": {
      "label": "Exposure",
      "type": "slider",
      "unit": "EV",
      "min": -10,
      "max": 10,
      "step": 0.1
    }
  }
}
```

| Kind | Host calls | Output and limits |
|---|---|---|
| Macro | describe → validate settings → propose | A transaction. Host validates scope and head. It cannot write a project directly. |
| Provider | capabilities → quote → submit → poll → cancel or collect | A typed artifact or failure. Network, files and budget remain separate grants. |
| Effect | handshake → configure → process → drain → close | Versioned frame or sample buffers, latency and dependency ranges. Determinism declared and tested. |

For process mode resolve the verified component from the package manifest. Do not invoke a shell. Use a versioned control stream with bounded messages, deadlines, job IDs, cancellation and an explicit shutdown acknowledgment. A frame descriptor includes dimensions, format, plane offsets, strides, length, working space, alpha, frame number and a temporary shared-memory handle with read/write grants. Validate every extent before mapping. Keep raw pointers inside their originating process. Temporal effects declare lookbehind, lookahead, padding convention and seek reset. Recompute dependency ranges through nested sequences and transitions.

For unknown effect parameters require a separate signed or explicitly trusted implementation descriptor with typed value schema, bindings, package hash, supported bit depths, color handling, temporal dependencies, CPU fallback and resource limits. The manifest defines controls. A numerical range and a label alone cannot define the behavior of a visual effect. An unsupported version opens with its opaque data preserved. A crash leaves a diagnostic in preview and fails production preflight. Keep old versions or an explicit migration. Nondeterministic effects require an accepted derivative for reproducible export. OpenFX is a future host adapter with separate ABI, temporal access, vendor and license tests.

## 10. Licensing, release builds and safety

Proposed application license is **GPL-3.0-or-later** targeting **direct signed and notarized macOS distribution** (Mac App Store distribution is incompatible with GPLv3). Publish independently authored interchange specifications, wire contracts, client types and SDK examples under Apache-2.0 only when the project owner confirms the rights. This is a proposed distribution split, not a license grant. Keep extracted GPL application code in appropriately licensed components. Permissive clients should depend on the public protocol, without copying the GPL implementation. Check exact file headers, dependencies and build flags before binary redistribution.

| Dependency | Evidence and release requirement |
|---|---|
| NeuralChroma and Audacity Studio | Both inspected Rust manifests declare GPL-3.0-or-later. Audacity's top-level LICENSE.txt also identifies per-file exceptions. Preserve file provenance. Audit the imported sources and dependencies rather than relabeling entire directories. |
| MLT | Core is LGPL-family. Inspected 7.30 options include GPL modules. Start the minimal baseline with GPL options disabled, enumerate avformat and all dependencies, then add reviewed modules deliberately. Inspect actual loaded binaries. |
| libopenshot | v1.3.0 README declares LGPL-3.0-or-later. Check OpenShotAudio, Qt selection, OpenMP, Vulkan and other feature-specific libraries. |
| FFmpeg | Default LGPL-2.1-or-later with optional GPL or version-specific builds. Exclude nonfree configurations from redistribution, preserve configure output and review encoder dependencies separately. |
| OTIO and OpenColorIO | Apache-2.0 and BSD-3-Clause respectively. Retain notices and check adapter, LUT and config licenses. |
| libplacebo | Inspected Meson build declares LGPL 2.1 or later. Review the selected graphics and shader dependencies in the actual build. |
| Blender | Its COPYING file points to the GNU GPL. An external user installation is the first integration option. Review obligations before bundling binaries, scripts or templates. |
| Effect and model providers | Review plugin, SDK, runtime, node, weights and output terms individually. A plugin boundary alone does not decide license compatibility. |

Capture commit, archive digest, compiler, CMake/Meson flags, effective runtime module list and license for each architecture. Generate an SPDX or CycloneDX inventory. Reject unexpected nonfree flags or unreviewed binary dependencies. Provide required license text, notices, corresponding source and build or relinking materials. Codec patent questions and app store terms require distribution-specific review. Sign and notarize direct Mac builds, sign Windows installers and verify update packages. Maintain a clean-machine offline install and export smoke test. This is an engineering release checklist. Legal clearance remains open.

Untrusted media, plugin code and external processes get explicit resource bounds. Separate decoder and worker privileges where available. Verify package paths, archive bounds, destination identity and content after redirects. No automatic script execution in imported projects. Keep application permissions out of media and generated text. Use a credential store, scope tokens to the session and redact media paths, secrets and private prompts from diagnostics. Test crash paths, full disks and recovery before deleting cache entries. Pressure relief discards regenerable data first.

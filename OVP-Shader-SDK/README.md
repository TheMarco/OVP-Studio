# OVP Shader SDK

A shader is one small function that returns the color of a pixel. Studio turns the controls in its manifest into sliders, pickers and switches. Artists can change the look and animate it on the timeline. Authors can share a single `.ovpshader` file.

## License

The project-owned shader examples, package schema and this guide use the repository’s [GNU GPL version 3 or later](LICENSE). When sharing an example or an adaptation, keep the license and copyright notices with it, identify your changes and provide the corresponding source. The standalone Rust SDK has its own Apache-2.0 license. Check the author’s terms for any third-party shader or asset you import.

## Try it in Studio

1. Open a project, select a video clip and open **Motion → Shader Studio**.
2. Pick **Velvet Bloom** for a soft glow. Adjust the controls and Mix. Compare the preview with the original, then apply it to the clip.
3. Move the playhead, open the shader again and use the diamond beside a slider to set a keyframe. Update the effect to keep the change. Use Disable to bypass it or Remove to take it off the clip.
4. If the same shader appears more than once on a clip, choose **Effect copy**. The list follows the order on the clip. **Original** shows the input to that copy, including earlier enabled effects.
5. To make a variant, open the editor, change the name, version or source, then validate and preview. Install the version you want to keep. Export writes a new file. Import opens a package for review.

To place **Aurora** over a shot, keep **New layer** selected and set its start and length in frames. The overlay supplies just the artwork. Applying it directly to a clip replaces that clip’s image. For a music-driven layer, try **Beat Rings** with a song on an enabled audio track. Draft and library previews use a demo scene with synthetic audio levels unless the preview targets a clip. Check the actual cut before exporting.

## Your first package

Save this complete JSON object as `Swap.ovpshader`. Import it in Studio or pass it as the `package` argument of `shader_validate`. Moving Amount from 0 to 1 swaps the red and blue channels.

```json
{
  "manifest": {
    "name": "Channel Swap",
    "version": "1.0.0",
    "type": "effect",
    "language": "glsl",
    "controls": {
      "strength": {"type":"slider","label":"Amount","min":0,"max":1,"step":0.01,"default":0.5}
    },
    "presets": {"Subtle":{"strength":0.2},"Full":{"strength":1}}
  },
  "source": "vec4 effect(vec2 uv) { vec4 c = source(uv); return vec4(mix(c.rgb, c.bgr, strength), c.a); }"
}
```

The same package can be a directory with `manifest.json` containing the inner manifest and `shader.glsl` or `shader.wgsl` containing the raw function. The CLI works without a project. Use fresh paths for the scaffold and both outputs.

```sh
ovp shader new MyLook.ovpshader
ovp shader validate MyLook.ovpshader
ovp shader preview MyLook.ovpshader --out check.png --frame 24
ovp shader pack MyLook.ovpshader --out MyLook-v1.ovpshader
ovp shader list
```

Packing preserves the function text, including whitespace. The identity is the SHA-256 digest of the canonical JSON object containing `manifest` and `source`. Reordering JSON keys has no effect. Changing a preset, version or source creates a different identity. Send the original packed file with projects that use it. The receiving editor installs it locally. Project files reference an exact digest and carry no shader code.

## Choose a starting point

All ten examples live in [examples](examples). `shader_list` also returns the built-in sources, so an agent can start without a repository checkout.

| Example folder | Technique |
| --- | --- |
| NeonPulse | Audio-reactive tint and moving waves |
| BeatRings | Radial visualization driven by the mix |
| Aurora | Procedural background |
| SolarFlare | Light generated from coordinates and time |
| LiquidChrome | Distortion and metallic highlights |
| Halftone | Dot screen |
| PrismEcho | Offset color channels and bounded history |
| VelvetBloom | Separate sampling directions across passes |
| InkWipe | Two input images and a progress-driven mask |
| SplitTone | WGSL shadow and highlight treatment |

## Manifest and controls

[package.schema.json](package.schema.json) defines the full JSON contract. Unknown fields are errors. The packed object is limited to 64 KiB.

- Supply `name`, `version` and `type`. Name and optional `author` are 1–80 characters and must contain visible text. Each numeric component of `major.minor.patch` is 1–5 digits.
- Use `effect` for a clip filter and `transition` for a clip that blends to a second video clip. The transition spans the target clip's duration. Trim that clip to the desired interval. The second clip stays in place. Its source is sampled from local frame zero and held at its last frame if shorter. Its own effect stack and fades are excluded.
- Studio starts `generator`, `overlay` and `visualizer` shaders on a new layer by default. To filter a selected clip directly, include the input picture from `source(uv)` in your output. On an empty layer, return your own alpha. Returning only the incoming alpha can leave the result invisible.
- `language` defaults to `glsl` and also accepts `wgsl`. `passes` is 1–4, default 1. `history` is 0–2, default 0.
- Define up to eight `controls`. Each key starts with an ASCII letter and has up to 31 more ASCII letters, digits or underscores. Avoid language keywords, host names and any spelling of the prefix `ovp`. The key becomes a shader variable. Use `label` for its display name.
- Define up to 32 named `presets` as partial maps of control values. Supplied `params` override the selected preset. Unspecified controls retain their previous value on update.

| Control | Manifest example | Variable inside the shader |
| --- | --- | --- |
| Slider | `{"type":"slider","min":0,"max":2,"default":1}` | Float within declared bounds |
| Toggle | `{"type":"toggle","default":true}` | Float, 1 for on and 0 for off |
| Color | `{"type":"color","default":"#77FFEE"}` | Four floats, sRGB with straight alpha. Optional final hex byte sets alpha |
| Choice | `{"type":"choice","values":["Warm","Cool"],"default":"Cool"}` | Zero-based index as a float |

Slider limits lie within ±10000. Use increasing bounds, a default inside them and an optional positive `step`. A choice has 1–16 unique nonblank strings and a matching default. In a timeline edit, a slider accepts a scalar or a curve such as `{"keys":[{"at":0,"value":0,"toNext":"linear"},{"at":48,"value":1,"toNext":"linear"}]}`. Key positions are strictly increasing clip-local frames. The host's Mix control blends the original input and the final pass from 0 to 1.

## Function reference

Use the GLSL signature in Channel Swap above. The equivalent WGSL function is

```wgsl
fn effect(uv: vec2<f32>) -> vec4<f32> {
  let c = source(uv);
  return vec4<f32>(mix(c.rgb, c.bgr, strength), c.a);
}
```

| Host input | Meaning |
| --- | --- |
| `uv`, `resolution` | Pixel center in normalized top-left coordinates and output size in pixels |
| `source(uv)` | Current input, or preceding pass output |
| `original(uv)` | Input to the first pass, after preceding clip effects |
| `aux(uv)` | Second clip, or original input if absent. The demo supplies a second scene |
| `previous(uv)` | Prior output within the history window. Requires positive history. The window starts with the original input |
| `time`, `progress` | Clip-local seconds and fraction from the first to last frame |
| `passIndex` | Zero-based integer |
| `audio.bass`, `audio.mid`, `audio.high` | Low, middle and high energy from the timeline mix |
| `audio.beat`, `audio.rms` | Decaying beat response and mix level. No audio yields zero |

The runtime uses straight sRGB RGBA8 with bilinear sampling and clamped edges. Each pass clamps its output. For history, rendering a frame recomputes up to two earlier frames from the same stack prefix, clipped to the start of the clip. On an adjustment layer, each of those frames uses the picture on the tracks below the adjustment. This keeps seeks independent of playback order. Audio is analyzed in 20 ms hops with a fixed preroll. Preview images are 320 × 180. Clip previews preserve the sequence aspect ratio and use transparent padding around the picture. Resolution-dependent effects can differ at export size. Rendering requires an available wgpu adapter using Metal, Vulkan or Direct3D 12. This is an SDR effect stage.

Keep the source to one function and at most 8192 ASCII bytes. Studio owns all bindings and entry points. Use local variables, arithmetic, standard math functions and short conditionals. Omit includes, directives, external resources, helper functions, loops, recursion, arrays, derivatives and discard. Each pass permits up to 16 image sampling calls and 16 `if` statements. Keep parentheses within 24 levels, braces within 8 levels and expressions short. Validation runs the language parser and checks the generated shader. Preview also checks the device pipeline. A compiler diagnostic includes the generated line where your function begins.

## Agent workflow

Read `ovp://studio/shaders/schema` for the schema. Use the project and branch arguments advertised by the connected server.

1. Call `shader_list`. Choose an approved `hash` or adapt a built-in `manifest` and `source`. Custom packages expose their controls and hash to agents, while their source stays local.
2. For a draft, call `shader_validate` with `package`. Preview it with `shader_preview` using either `package` or an approved `hash`. Pass `frame`, `params`, `mix` and optionally `clipId`. With a clip, frame is a sequence frame. Without a clip, the demo runs at 24 fps with a 96-frame progress cycle.
3. Call `shader_submit` for a new package. Check `report.installed`. Trusted and Autonomous install validated packages automatically. If queued, ask the editor to review it in **Motion → Shader Studio**. Confirm the exact hash in `shader_list`. Respect rejection.
4. Call `shader_apply` with that hash and `clipId`, or use `start` and `length` for a new layer. Supply `auxClipId` for a transition. To update one instance, include its `effectId`. Set `enabled` to false to bypass it. `shader_remove` takes `clipId` and `effectId`.
5. Validate the returned transaction with `project_validate`. Use `project_commit` to deliver a playable edit on your own alternate cut or, with Autonomous access, the Original Cut. Use `proposal_stage` for requested review or a protected Original change. Installing a package alone leaves the timeline unchanged.

If a package goes missing, Studio preserves its reference, warns during preview and blocks export of the active effect. Reinstall the exact package, disable the effect or remove it. If the installed file is damaged, installing the original package locally restores it and preserves the damaged bytes in a separate `.backup` file. An agent submission alone cannot replace an installed package. A same-named shader with different contents is a different package.

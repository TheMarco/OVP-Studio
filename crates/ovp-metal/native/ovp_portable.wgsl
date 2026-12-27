// Portable linear-light compositor. Packed buffers preserve RGBA8 and RGBA64LE inputs.
const TRANSFER_SRGB: u32    = 0u;
const TRANSFER_REC709: u32  = 1u;
const TRANSFER_BT1886: u32  = 2u;
const TRANSFER_LINEAR: u32  = 3u;
const TRANSFER_PQ_2084: u32 = 4u;
const TRANSFER_HLG: u32     = 5u;

fn srgb_to_linear(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if (x <= 0.04045) { return x / 12.92; }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if (x <= 0.0031308) { return 12.92 * x; }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn rec709_to_linear(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if (x < 0.081) { return x / 4.5; }
    return pow((x + 0.099) / 1.099, 1.0 / 0.45);
}

fn linear_to_rec709(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if (x < 0.018) { return 4.5 * x; }
    return 1.099 * pow(x, 0.45) - 0.099;
}

fn bt1886_to_linear(x_in: f32) -> f32 {
    return pow(clamp(x_in, 0.0, 1.0), 2.4);
}

fn linear_to_bt1886(x_in: f32) -> f32 {
    return pow(clamp(x_in, 0.0, 1.0), 1.0 / 2.4);
}

fn pq_to_linear(e_in: f32) -> f32 {
    let e = clamp(e_in, 0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 32.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 128.0;
    let c3 = 2392.0 / 128.0;
    let p = pow(e, 1.0 / m2);
    let num = max(p - c1, 0.0);
    let den = max(c2 - c3 * p, 1e-6);
    return pow(num / den, 1.0 / m1) * 100.0;
}

fn linear_to_pq(y: f32) -> f32 {
    let l = clamp(y / 100.0, 0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 32.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 128.0;
    let c3 = 2392.0 / 128.0;
    let ym1 = pow(l, m1);
    return pow((c1 + c2 * ym1) / (1.0 + c3 * ym1), m2);
}

fn hlg_to_linear(e_in: f32) -> f32 {
    let e = clamp(e_in, 0.0, 1.0);
    if (e <= 0.5) { return (e * e) / 3.0; }
    return (exp((e - 0.55991073) / 0.17883277) + 0.28466892) / 12.0;
}

fn linear_to_hlg(y: f32) -> f32 {
    let l = clamp(y, 0.0, 1.0);
    if (l <= (1.0 / 12.0)) { return sqrt(3.0 * l); }
    return 0.17883277 * log(12.0 * l - 0.28466892) + 0.55991073;
}

    // Linear D65 primaries conversion between the working space and HDR masters.
fn to_bt2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(0.627404, 0.329283, 0.043313)),
        dot(c, vec3<f32>(0.069097, 0.919540, 0.011363)),
        dot(c, vec3<f32>(0.016391, 0.088013, 0.895596)));
}
fn to_bt709(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(1.660491, -0.587641, -0.072850)),
        dot(c, vec3<f32>(-0.124550, 1.132900, -0.008350)),
        dot(c, vec3<f32>(-0.018151, -0.100579, 1.118730)));
}
fn decode_transfer(c: vec3<f32>, mode: u32) -> vec3<f32> {
    if (mode == TRANSFER_SRGB) {
        return vec3<f32>(srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b));
    } else if (mode == TRANSFER_REC709) {
        return vec3<f32>(rec709_to_linear(c.r), rec709_to_linear(c.g), rec709_to_linear(c.b));
    } else if (mode == TRANSFER_BT1886) {
        return vec3<f32>(bt1886_to_linear(c.r), bt1886_to_linear(c.g), bt1886_to_linear(c.b));
    } else if (mode == TRANSFER_PQ_2084) {
        return to_bt709(vec3<f32>(pq_to_linear(c.r), pq_to_linear(c.g), pq_to_linear(c.b)));
    } else if (mode == TRANSFER_HLG) {
        return to_bt709(vec3<f32>(hlg_to_linear(c.r), hlg_to_linear(c.g), hlg_to_linear(c.b)));
    }
    return c;
}

fn encode_transfer(c: vec3<f32>, mode: u32) -> vec3<f32> {
    if (mode == TRANSFER_SRGB) {
        return vec3<f32>(linear_to_srgb(c.r), linear_to_srgb(c.g), linear_to_srgb(c.b));
    } else if (mode == TRANSFER_REC709) {
        return vec3<f32>(linear_to_rec709(c.r), linear_to_rec709(c.g), linear_to_rec709(c.b));
    } else if (mode == TRANSFER_BT1886) {
        return vec3<f32>(linear_to_bt1886(c.r), linear_to_bt1886(c.g), linear_to_bt1886(c.b));
    } else if (mode == TRANSFER_PQ_2084) {
        let hdr = to_bt2020(c);
        return vec3<f32>(linear_to_pq(hdr.r), linear_to_pq(hdr.g), linear_to_pq(hdr.b));
    } else if (mode == TRANSFER_HLG) {
        let hdr = to_bt2020(c);
        return vec3<f32>(linear_to_hlg(hdr.r), linear_to_hlg(hdr.g), linear_to_hlg(hdr.b));
    }
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}

struct LayerUniforms {
    dst_w: u32,
    dst_h: u32,
    src_w: u32,
    src_h: u32,
    transfer_in: u32,
    wide_input: u32,
    exposure_stops: f32,
    opacity: f32,
    fade_gain: f32,
    tx: f32,
    ty: f32,
    scale: f32,
    cos_rot: f32,
    sin_rot: f32,
    crop_left: f32,
    crop_right: f32,
    crop_top: f32,
    crop_bottom: f32,
    lift_r: f32,
    lift_g: f32,
    lift_b: f32,
    gamma_r: f32,
    gamma_g: f32,
    gamma_b: f32,
    gain_r: f32,
    gain_g: f32,
    gain_b: f32,
    temp: f32,
    tint: f32,
    saturation: f32,
    contrast: f32,
    lut_intensity: f32,
    lut_size: u32,
};

@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<storage, read> cube: array<vec4<f32>>;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> u: LayerUniforms;

fn sample_pixel(pos: vec2<f32>) -> vec4<f32> {
    let xy = vec2<u32>(clamp(pos, vec2<f32>(0.0), vec2<f32>(f32(u.src_w-1u), f32(u.src_h-1u))));
    let i = xy.y * u.src_w + xy.x;
    if (u.wide_input == 0u) { return unpack4x8unorm(pixels[i]); }
    return vec4<f32>(unpack2x16unorm(pixels[2u*i]), unpack2x16unorm(pixels[2u*i+1u]));
}

fn lookup(rgb: vec3<f32>) -> vec3<f32> {
    let n = u.lut_size;
    let coords = clamp(encode_transfer(rgb, TRANSFER_REC709) * f32(n-1u),
                       vec3<f32>(0.0), vec3<f32>(f32(n-1u)));
    let t = fract(coords);
    var value = vec3<f32>(0.0);
    for (var k = 0u; k < 8u; k++) {
        let offset = vec3<u32>(k, k>>1u, k>>2u) & vec3<u32>(1u);
        let weight = select(vec3<f32>(1.0)-t, t, offset == vec3<u32>(1u));
        let p = min(vec3<u32>(coords) + offset, vec3<u32>(n-1u));
        value += cube[p.x + n*(p.y + n*p.z)].rgb * (weight.x * weight.y * weight.z);
    }
    return mix(rgb, decode_transfer(value, TRANSFER_REC709), clamp(u.lut_intensity, 0.0, 1.0));
}

@compute @workgroup_size(16, 16, 1)
fn ovp_eval_layer_wgsl(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.dst_w || gid.y >= u.dst_h) { return; }
    let cw = f32(u.dst_w);
    let ch = f32(u.dst_h);
    let sw = f32(u.src_w);
    let sh = f32(u.src_h);
    let px = (f32(gid.x) + 0.5) - (0.5 + u.tx) * cw;
    let py = (f32(gid.y) + 0.5) - (0.5 + u.ty) * ch;
    let footprint = 1.0 / (min(cw / sw, ch / sh) * max(u.scale, 0.0001));
    let rot = mat2x2<f32>(u.cos_rot, -u.sin_rot, u.sin_rot, u.cos_rot);
    let center = (rot * vec2<f32>(px, py)) * footprint + vec2<f32>(sw, sh) * 0.5;
    if (center.x < sw*u.crop_left || center.x >= sw*(1.0-u.crop_right) ||
        center.y < sh*u.crop_top || center.y >= sh*(1.0-u.crop_bottom)) {
        textureStore(dst_tex, vec2<i32>(gid.xy), vec4<f32>(0.0));
        return;
    }
    // Downsample in premultiplied linear light. Match the CPU footprint and crop.
    let taps = select(clamp(u32(ceil(footprint)), 2u, 12u), 1u, footprint <= 1.01);
    var sum = vec4<f32>(0.0);
    for (var j = 0u; j < taps; j++) {
        for (var k = 0u; k < taps; k++) {
            let delta = ((vec2<f32>(f32(k),f32(j)) + 0.5) / f32(taps) - 0.5) * footprint;
            let position = center + rot * delta;
            let p = select(floor(position), position - vec2<f32>(0.5), taps == 1u);
            let f = fract(p);
            for (var tap = 0u; tap < 4u; tap++) {
                let corner = vec2<u32>(tap & 1u, tap >> 1u);
                let weights = select(vec2<f32>(1.0) - f, f, corner == vec2<u32>(1u));
                let weight = weights.x * weights.y;
                if (weight > 0.0) {
                    let s = sample_pixel(floor(p) + vec2<f32>(corner));
                    sum += vec4<f32>(decode_transfer(s.rgb, u.transfer_in) * s.a, s.a) * weight;
                }
            }
        }
    }
    var lin = sum.rgb * exp2(u.exposure_stops) / max(sum.a, 1e-10);

    let is_id =
        abs(u.lift_r) < 1e-6 && abs(u.lift_g) < 1e-6 && abs(u.lift_b) < 1e-6 &&
        abs(u.gamma_r - 1.0) < 1e-6 && abs(u.gamma_g - 1.0) < 1e-6 && abs(u.gamma_b - 1.0) < 1e-6 &&
        abs(u.gain_r - 1.0) < 1e-6 && abs(u.gain_g - 1.0) < 1e-6 && abs(u.gain_b - 1.0) < 1e-6 &&
        abs(u.temp) < 1e-6 && abs(u.tint) < 1e-6 &&
        abs(u.saturation - 1.0) < 1e-6 && abs(u.contrast - 1.0) < 1e-6;
    if (!is_id) {
        let wb = vec3<f32>(
            max(0.1, 1.0 + 0.28 * u.temp + 0.12 * u.tint),
            max(0.1, 1.0 - 0.16 * u.tint),
            max(0.1, 1.0 - 0.28 * u.temp + 0.12 * u.tint)
        );
        var c = lin * wb;
        c = max(c * vec3<f32>(u.gain_r, u.gain_g, u.gain_b) + vec3<f32>(u.lift_r, u.lift_g, u.lift_b) * 0.22, vec3<f32>(0.0));
        c = pow(c, 1.0 / clamp(vec3<f32>(u.gamma_r, u.gamma_g, u.gamma_b), vec3<f32>(0.1), vec3<f32>(4.0)));
        if (abs(u.contrast - 1.0) > 1e-5) {
            c = max(0.18 * pow(max(c, vec3<f32>(1e-5)) / 0.18, vec3<f32>(u.contrast)), vec3<f32>(0.0));
        }
        if (abs(u.saturation - 1.0) > 1e-5) {
            let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
            c = max(mix(vec3<f32>(luma), c, u.saturation), vec3<f32>(0.0));
        }
        lin = c;
    }

    if (u.lut_size > 1u) { lin = lookup(lin); }
    let mul = clamp(u.opacity, 0.0, 1.0) * clamp(u.fade_gain, 0.0, 1.0);
    let a = sum.a / f32(taps*taps);
    textureStore(dst_tex, vec2<i32>(gid.xy), vec4<f32>(lin * a * mul, a * mul));
}

struct BlendUniforms {
    width: u32,
    height: u32,
    weight: f32,
    mode: u32, // 0 = source-over, 1 = dissolve
};

@group(0) @binding(0) var blend_a: texture_2d<f32>;
@group(0) @binding(1) var blend_b: texture_2d<f32>;
@group(0) @binding(2) var blend_dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> bu: BlendUniforms;

@compute @workgroup_size(16, 16, 1)
fn ovp_blend_wgsl(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= bu.width || gid.y >= bu.height) { return; }
    let coord = vec2<i32>(gid.xy);
    let a = textureLoad(blend_a, coord, 0);
    let b = textureLoad(blend_b, coord, 0);
    var out_px: vec4<f32>;
    if (bu.mode == 1u) {
        out_px = mix(a, b, bu.weight);
    } else {
        out_px = b + a * (1.0 - clamp(b.a, 0.0, 1.0));
    }
    textureStore(blend_dst, coord, out_px);
}

struct EncodeUniforms {
    width: u32,
    height: u32,
    transfer_out: u32,
    opaque_black_bg: u32,
    wide: u32,
};

@group(0) @binding(0) var enc_src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> enc_out: array<u32>;
@group(0) @binding(2) var<uniform> eu: EncodeUniforms;

@compute @workgroup_size(16, 16, 1)
fn ovp_encode_wgsl(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= eu.width || gid.y >= eu.height) { return; }
    let pm = textureLoad(enc_src, vec2<i32>(gid.xy), 0);
    var a = clamp(pm.a, 0.0, 1.0);
    var straight = vec3<f32>(0.0);
    if (eu.opaque_black_bg != 0u) {
        straight = pm.rgb;
        a = 1.0;
    } else if (a > 1e-6) {
        straight = pm.rgb / a;
    }
    let enc = encode_transfer(straight, eu.transfer_out);
    let idx = gid.y * eu.width + gid.x;
    if (eu.wide != 0u) {
        let words = vec4<u32>(floor(clamp(vec4<f32>(enc, a), vec4<f32>(0.0), vec4<f32>(1.0)) * 65535.0 + 0.5));
        enc_out[idx*2u] = words.r | (words.g << 16u);
        enc_out[idx*2u+1u] = words.b | (words.a << 16u);
        return;
    }
    var code = 255.0 * enc;
    if (eu.transfer_out != TRANSFER_LINEAR) {
        var bayer = array<u32,16>(0u,8u,2u,10u,12u,4u,14u,6u,3u,11u,1u,9u,15u,7u,13u,5u);
        let d = (f32(bayer[(gid.y & 3u) * 4u + (gid.x & 3u)]) - 7.5) / 16.0;
        code += select(vec3<f32>(0.0), vec3<f32>(d), abs(code - round(code)) > vec3<f32>(0.07));
    }
    let bytes = vec4<u32>(clamp(floor(vec4<f32>(code, 255.0*a) + 0.5), vec4<f32>(0.0), vec4<f32>(255.0)));
    enc_out[idx] = bytes.r | (bytes.g << 8u) | (bytes.b << 16u) | (bytes.a << 24u);
}

struct ProbeUniforms {
    count: u32,
    _p0: u32,
    _p1: u32,
    _p2: u32,
};

@group(0) @binding(0) var<storage, read> probe_in: array<f32>;
@group(0) @binding(1) var<storage, read_write> probe_out: array<u32>;
@group(0) @binding(2) var<uniform> pu: ProbeUniforms;

@compute @workgroup_size(64, 1, 1)
fn ovp_transfer_probe_wgsl(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= pu.count) { return; }
    let x = probe_in[i];
    probe_out[i * 3u + 0u] = u32(clamp(floor(255.0 * linear_to_srgb(x) + 0.5), 0.0, 255.0));
    probe_out[i * 3u + 1u] = u32(clamp(floor(255.0 * linear_to_rec709(x) + 0.5), 0.0, 255.0));
    probe_out[i * 3u + 2u] = u32(clamp(floor(255.0 * linear_to_bt1886(x) + 0.5), 0.0, 255.0));
}

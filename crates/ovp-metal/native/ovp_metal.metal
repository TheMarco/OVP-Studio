#include <metal_stdlib>
using namespace metal;

// Exact OVP v4 SDR + P5 HDR (ITU-R BT.2100 PQ ST 2084 & HLG) transfer IDs
constant uint TRANSFER_SRGB    = 0;
constant uint TRANSFER_REC709  = 1;
constant uint TRANSFER_BT1886  = 2;
constant uint TRANSFER_LINEAR  = 3;
constant uint TRANSFER_PQ_2084 = 4;
constant uint TRANSFER_HLG     = 5;

// ITU-R BT.2100 SMPTE ST 2084 PQ (linear 1.0 = 100 nits reference white; peak = 10,000 nits)
inline float pq_to_linear(float e) {
    e = clamp(e, 0.0f, 1.0f);
    constexpr float m1 = 2610.0f / 16384.0f;
    constexpr float m2 = 2523.0f / 32.0f;
    constexpr float c1 = 3424.0f / 4096.0f;
    constexpr float c2 = 2413.0f / 128.0f;
    constexpr float c3 = 2392.0f / 128.0f;
    float p = pow(e, 1.0f / m2);
    float num = max(p - c1, 0.0f);
    float den = max(c2 - c3 * p, 1e-6f);
    return pow(num / den, 1.0f / m1) * 100.0f; // normalized to 100 nits = 1.0
}

inline float linear_to_pq(float y) {
    float l = clamp(y / 100.0f, 0.0f, 1.0f); // 1.0 -> 100 nits (0.01 of 10,000 nits)
    constexpr float m1 = 2610.0f / 16384.0f;
    constexpr float m2 = 2523.0f / 32.0f;
    constexpr float c1 = 3424.0f / 4096.0f;
    constexpr float c2 = 2413.0f / 128.0f;
    constexpr float c3 = 2392.0f / 128.0f;
    float ym1 = pow(l, m1);
    return pow((c1 + c2 * ym1) / (1.0f + c3 * ym1), m2);
}

// ITU-R BT.2100 ARIB STD-B67 HLG
inline float hlg_to_linear(float e) {
    e = clamp(e, 0.0f, 1.0f);
    constexpr float a = 0.17883277f;
    constexpr float b = 0.28466892f;
    constexpr float c = 0.55991073f;
    return (e <= 0.5f) ? ((e * e) / 3.0f) : ((exp((e - c) / a) + b) / 12.0f);
}

inline float linear_to_hlg(float y) {
    float l = clamp(y, 0.0f, 1.0f);
    constexpr float a = 0.17883277f;
    constexpr float b = 0.28466892f;
    constexpr float c = 0.55991073f;
    return (l <= (1.0f / 12.0f)) ? sqrt(3.0f * l) : (a * log(12.0f * l - b) + c);
}

inline float srgb_to_linear(float x) {
    x = clamp(x, 0.0f, 1.0f);
    return (x <= 0.04045f) ? (x / 12.92f) : pow((x + 0.055f) / 1.055f, 2.4f);
}

inline float linear_to_srgb(float x) {
    x = clamp(x, 0.0f, 1.0f);
    return (x <= 0.0031308f) ? (12.92f * x) : (1.055f * pow(x, 1.0f / 2.4f) - 0.055f);
}

inline float rec709_to_linear(float x) {
    x = clamp(x, 0.0f, 1.0f);
    return (x < 0.081f) ? (x / 4.5f) : pow((x + 0.099f) / 1.099f, 1.0f / 0.45f);
}

inline float linear_to_rec709(float x) {
    x = clamp(x, 0.0f, 1.0f);
    return (x < 0.018f) ? (4.5f * x) : (1.099f * pow(x, 0.45f) - 0.099f);
}

inline float bt1886_to_linear(float x) {
    return pow(clamp(x, 0.0f, 1.0f), 2.4f);
}

inline float linear_to_bt1886(float x) {
    return pow(clamp(x, 0.0f, 1.0f), 1.0f / 2.4f);
}

    // Linear D65 primaries conversion between the working space and HDR masters.
inline float3 to_bt2020(float3 c) {
    return float3(
        dot(c, float3(0.627404, 0.329283, 0.043313)),
        dot(c, float3(0.069097, 0.919540, 0.011363)),
        dot(c, float3(0.016391, 0.088013, 0.895596)));
}
inline float3 to_bt709(float3 c) {
    return float3(
        dot(c, float3(1.660491, -0.587641, -0.072850)),
        dot(c, float3(-0.124550, 1.132900, -0.008350)),
        dot(c, float3(-0.018151, -0.100579, 1.118730)));
}
inline float3 decode_transfer(float3 c, uint mode) {
    if (mode == TRANSFER_SRGB) {
        return float3(srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b));
    } else if (mode == TRANSFER_REC709) {
        return float3(rec709_to_linear(c.r), rec709_to_linear(c.g), rec709_to_linear(c.b));
    } else if (mode == TRANSFER_BT1886) {
        return float3(bt1886_to_linear(c.r), bt1886_to_linear(c.g), bt1886_to_linear(c.b));
    } else if (mode == TRANSFER_PQ_2084) {
        return to_bt709(float3(pq_to_linear(c.r), pq_to_linear(c.g), pq_to_linear(c.b)));
    } else if (mode == TRANSFER_HLG) {
        return to_bt709(float3(hlg_to_linear(c.r), hlg_to_linear(c.g), hlg_to_linear(c.b)));
    }
    return c;
}

inline float3 encode_transfer(float3 c, uint mode) {
    if (mode == TRANSFER_SRGB) {
        return float3(linear_to_srgb(c.r), linear_to_srgb(c.g), linear_to_srgb(c.b));
    } else if (mode == TRANSFER_REC709) {
        return float3(linear_to_rec709(c.r), linear_to_rec709(c.g), linear_to_rec709(c.b));
    } else if (mode == TRANSFER_BT1886) {
        return float3(linear_to_bt1886(c.r), linear_to_bt1886(c.g), linear_to_bt1886(c.b));
    } else if (mode == TRANSFER_PQ_2084) {
        float3 hdr = to_bt2020(c);
        return float3(linear_to_pq(hdr.r), linear_to_pq(hdr.g), linear_to_pq(hdr.b));
    } else if (mode == TRANSFER_HLG) {
        float3 hdr = to_bt2020(c);
        return float3(linear_to_hlg(hdr.r), linear_to_hlg(hdr.g), linear_to_hlg(hdr.b));
    }
    return clamp(c, 0.0f, 1.0f);
}

struct LayerUniforms {
    uint dst_w;
    uint dst_h;
    uint src_w;
    uint src_h;
    uint transfer_in;
    uint yuv_full_range;
    float exposure_stops;
    float opacity;
    float fade_gain;
    float tx;          // canvas width fraction
    float ty;          // canvas height fraction
    float scale;       // >= 0.001
    float cos_rot;
    float sin_rot;
    float crop_left;
    float crop_right;
    float crop_top;
    float crop_bottom;
    // Linear 3-way color grading & 3D LUT (scalar fields for exact C ABI layout)
    float lift_r;
    float lift_g;
    float lift_b;
    float gamma_r;
    float gamma_g;
    float gamma_b;
    float gain_r;
    float gain_g;
    float gain_b;
    float temp;
    float tint;
    float saturation;
    float contrast;
    float lut_intensity;
    uint  has_lut;
};

inline float3 apply_color_grade(
    float3 lin,
    constant LayerUniforms &u,
    texture3d<float, access::sample> lut_tex
) {
    bool is_identity =
        fabs(u.lift_r) < 1e-6f && fabs(u.lift_g) < 1e-6f && fabs(u.lift_b) < 1e-6f &&
        fabs(u.gamma_r - 1.0f) < 1e-6f && fabs(u.gamma_g - 1.0f) < 1e-6f && fabs(u.gamma_b - 1.0f) < 1e-6f &&
        fabs(u.gain_r - 1.0f) < 1e-6f && fabs(u.gain_g - 1.0f) < 1e-6f && fabs(u.gain_b - 1.0f) < 1e-6f &&
        fabs(u.temp) < 1e-6f && fabs(u.tint) < 1e-6f &&
        fabs(u.saturation - 1.0f) < 1e-6f && fabs(u.contrast - 1.0f) < 1e-6f &&
        (u.has_lut == 0 || u.lut_intensity <= 1e-6f);
    if (is_identity) {
        return lin;
    }

    // 1. White balance temperature & tint in linear light
    float3 wb = float3(
        max(0.1f, 1.0f + 0.28f * u.temp + 0.12f * u.tint),
        max(0.1f, 1.0f - 0.16f * u.tint),
        max(0.1f, 1.0f - 0.28f * u.temp + 0.12f * u.tint)
    );
    float3 c = max(lin * wb, float3(0.0f));

    // 2. 3-way Gain (highlights), Lift (shadows offset), Gamma (midtone power)
    float3 gain = float3(u.gain_r, u.gain_g, u.gain_b);
    float3 lift = float3(u.lift_r, u.lift_g, u.lift_b);
    float3 gamma = clamp(float3(u.gamma_r, u.gamma_g, u.gamma_b), float3(0.1f), float3(4.0f));
    c = max(c * gain + lift * 0.22f, float3(0.0f));
    c = pow(c, 1.0f / gamma);

    // 3. Linear contrast pivot around 18% middle gray
    if (fabs(u.contrast - 1.0f) > 1e-5f) {
        c = max(0.18f * pow(max(c, float3(1e-5f)) / 0.18f, float3(u.contrast)), float3(0.0f));
    }

    // 4. Rec.709 linear luminance-preserving saturation
    if (fabs(u.saturation - 1.0f) > 1e-5f) {
        float luma = dot(c, float3(0.2126f, 0.7152f, 0.0722f));
        c = max(mix(float3(luma), c, u.saturation), float3(0.0f));
    }

    // 5. Trilinear .cube 3D LUT in Rec.709 display space, blended back in linear light
    if (u.has_lut != 0 && u.lut_intensity > 1e-6f) {
        constexpr sampler s_lut(coord::normalized, filter::linear, address::clamp_to_edge);
        float3 enc = encode_transfer(c, TRANSFER_REC709);
        // .cube endpoints occupy the centers of the first and last texels.
        float n = float(lut_tex.get_width());
        float3 uvw = (clamp(enc, float3(0.0f), float3(1.0f)) * (n - 1.0f) + 0.5f) / n;
        float3 lut_enc = lut_tex.sample(s_lut, uvw).rgb;
        float3 lut_lin = decode_transfer(lut_enc, TRANSFER_REC709);
        c = mix(c, lut_lin, clamp(u.lut_intensity, 0.0f, 1.0f));
    }
    return c;
}

// Inverse-map pixel center (x+0.5, y+0.5) through OVP core.transform + aspect-fit + core.crop.
inline bool map_to_source(uint2 gid, constant LayerUniforms &u, thread float2 &uv_out) {
    float cw = float(u.dst_w);
    float ch = float(u.dst_h);
    float sw = float(u.src_w);
    float sh = float(u.src_h);

    // Pixel center relative to canvas center
    float px = (float(gid.x) + 0.5f) - (0.5f + u.tx) * cw;
    float py = (float(gid.y) + 0.5f) - (0.5f + u.ty) * ch;

    // Inverse clockwise rotation & scale
    float inv_s = 1.0f / max(u.scale, 0.0001f);
    float rx = ( px * u.cos_rot + py * u.sin_rot) * inv_s;
    float ry = (-px * u.sin_rot + py * u.cos_rot) * inv_s;

    // Fit oriented source preserving aspect inside canvas
    float fit = min(cw / sw, ch / sh);
    float sx = rx / fit + 0.5f * sw;
    float sy = ry / fit + 0.5f * sh;

    float u_coord = sx / sw;
    float v_coord = sy / sh;
    if (u_coord < u.crop_left || u_coord > (1.0f - u.crop_right) ||
        v_coord < u.crop_top  || v_coord > (1.0f - u.crop_bottom) ||
        u_coord < 0.0f || u_coord > 1.0f || v_coord < 0.0f || v_coord > 1.0f) {
        return false;
    }
    uv_out = float2(u_coord, v_coord);
    return true;
}

// Integrate a destination pixel over a stratified grid in source space.
// Hardware bilinear taps cover pairs of texels, including both NV12 planes.
inline float4 sample_area(texture2d<float, access::sample> src, float2 uv,
                          constant LayerUniforms &u) {
    constexpr sampler linear(coord::normalized, filter::linear, address::clamp_to_edge);
    float2 size(float(u.src_w), float(u.src_h));
    float footprint = max(size.x / u.dst_w, size.y / u.dst_h) / max(u.scale, 0.0001f);
    if (footprint <= 1.01f) return src.sample(linear, uv);
    uint n = uint(clamp(ceil(footprint * 0.5f), 2.0f, 8.0f));
    float4 sum(0.0f);
    for (uint y = 0; y < n; ++y) for (uint x = 0; x < n; ++x) {
        float2 o = ((float2(x,y) + 0.5f) / float(n) - 0.5f) * footprint;
        float2 off = float2(o.x*u.cos_rot + o.y*u.sin_rot, o.y*u.cos_rot - o.x*u.sin_rot);
        sum += src.sample(linear, uv + off / size);
    }
    return sum / float(n*n);
}

// Filter associated linear color. Hidden RGB under transparent texels must
// never tint adjacent opaque pixels. Keep raw YUV plane sampling separate.
inline float4 rgba_area(texture2d<float, access::sample> src, float2 uv,
                        constant LayerUniforms &u) {
    constexpr sampler point(coord::pixel, filter::nearest, address::clamp_to_edge);
    float2 size(float(u.src_w), float(u.src_h));
    float footprint = max(size.x/u.dst_w, size.y/u.dst_h) / max(u.scale, 0.0001f);
    uint n = footprint <= 1.01f ? 1u : uint(clamp(ceil(footprint), 2.0f, 12.0f));
    float4 sum(0.0f);
    for (uint y=0; y<n; ++y) for (uint x=0; x<n; ++x) {
        float2 o = ((float2(x,y)+0.5f)/float(n)-0.5f)*footprint;
        float2 p = uv*size - 0.5f + float2(o.x*u.cos_rot + o.y*u.sin_rot, o.y*u.cos_rot - o.x*u.sin_rot);
        if (n > 1u) p = floor(p + 0.5f);
        float2 f = fract(p);
        for (uint k=0; k<4; ++k) {
            float2 d = float2(k&1u, k>>1u);
            float2 w = mix(1.0f-f, f, d);
            if (w.x*w.y <= 0.0f) continue;
            float4 s = src.sample(point, floor(p)+d+0.5f);
            if (u.transfer_in != 6u) s.rgb = decode_transfer(s.rgb,u.transfer_in)*s.a;
            sum += s*(w.x*w.y);
        }
    }
    return sum/float(n*n);
}

// Kernel 1a: Evaluate straight RGBA8/RGBA16F source into premultiplied linear-Rec709 RGBA16F.
kernel void ovp_eval_layer(
    texture2d<float, access::sample> src     [[texture(0)]],
    texture2d<half, access::write>   dst     [[texture(1)]],
    texture3d<float, access::sample> lut_tex [[texture(2)]],
    constant LayerUniforms &u                [[buffer(0)]],
    uint2 gid                                [[thread_position_in_grid]]
) {
    if (gid.x >= u.dst_w || gid.y >= u.dst_h) return;
    float2 uv;
    if (!map_to_source(gid, u, uv)) {
        dst.write(half4(0.0h), gid);
        return;
    }
    // Exact nearest-neighbor when 1:1 unrotated/unscaled, bilinear otherwise.
    bool identity = (u.dst_w == u.src_w && u.dst_h == u.src_h &&
                     fabs(u.scale - 1.0f) < 1e-6f && fabs(u.sin_rot) < 1e-6f &&
                     fabs(u.tx) < 1e-6f && fabs(u.ty) < 1e-6f);
    constexpr sampler s_nearest(coord::normalized, filter::nearest, address::clamp_to_edge);
    float4 px = identity ? src.sample(s_nearest, uv) : rgba_area(src, uv, u);

    float3 lin = (!identity || u.transfer_in == 6u)
        ? (px.a > 0.0f ? px.rgb / px.a : float3(0.0f))
        : decode_transfer(px.rgb, u.transfer_in);
    lin *= exp2(u.exposure_stops);
    lin = apply_color_grade(lin, u, lut_tex);
    float a = clamp(px.a, 0.0f, 1.0f);
    // Associate alpha in linear light, then apply premultiplied opacity and linear fade.
    float mul = clamp(u.opacity, 0.0f, 1.0f) * clamp(u.fade_gain, 0.0f, 1.0f);
    float4 premul = float4(lin * a * mul, a * mul);
    dst.write(half4(premul), gid);
}

// Kernel 1b: Zero-copy VideoToolbox bi-planar NV12/P010 Y + CbCr -> premultiplied linear RGBA16F.
kernel void ovp_eval_nv12_layer(
    texture2d<float, access::sample> tex_y    [[texture(0)]],
    texture2d<float, access::sample> tex_cbcr [[texture(1)]],
    texture2d<half, access::write>   dst      [[texture(2)]],
    texture3d<float, access::sample> lut_tex  [[texture(3)]],
    constant LayerUniforms &u                 [[buffer(0)]],
    uint2 gid                                 [[thread_position_in_grid]]
) {
    if (gid.x >= u.dst_w || gid.y >= u.dst_h) return;
    float2 uv;
    if (!map_to_source(gid, u, uv)) {
        dst.write(half4(0.0h), gid);
        return;
    }
    float y_val = sample_area(tex_y, uv, u).r;
    float2 cbcr = sample_area(tex_cbcr, uv, u).rg;

    float y, cb, cr;
    bool p010 = (u.yuv_full_range & 2u) != 0u;
    bool full = (u.yuv_full_range & 1u) != 0u;
    // P010 uses the upper ten bits of a 16-bit UNORM texture.
    float codes = p010 ? 65535.0f / 64.0f : 255.0f;
    float scale = p010 ? 4.0f : 1.0f;
    float maxCode = p010 ? 1023.0f : 255.0f;
    y = (y_val * codes - (full ? 0.0f : 16.0f * scale)) / (full ? maxCode : 219.0f * scale);
    float2 chroma = (cbcr * codes - 128.0f * scale) / (full ? maxCode : 224.0f * scale);
    cb = chroma.x;
    cr = chroma.y;
    // BT.709 matrix
    float3 rgb = float3(
        y + 1.5748f * cr,
        y - 0.187324f * cb - 0.468124f * cr,
        y + 1.8556f * cb
    );
    float3 lin = decode_transfer(rgb, u.transfer_in) * exp2(u.exposure_stops);
    lin = apply_color_grade(lin, u, lut_tex);
    float mul = clamp(u.opacity, 0.0f, 1.0f) * clamp(u.fade_gain, 0.0f, 1.0f);
    dst.write(half4(float4(lin * mul, mul)), gid);
}

// Kernel 2: Premultiplied linear RGBA16F source-over compositing.
kernel void ovp_blend_over(
    texture2d<half, access::read>  bg  [[texture(0)]],
    texture2d<half, access::read>  fg  [[texture(1)]],
    texture2d<half, access::write> dst [[texture(2)]],
    uint2 gid                          [[thread_position_in_grid]]
) {
    if (gid.x >= dst.get_width() || gid.y >= dst.get_height()) return;
    float4 b = float4(bg.read(gid));
    float4 f = float4(fg.read(gid));
    float4 out = f + b * (1.0f - clamp(f.a, 0.0f, 1.0f));
    dst.write(half4(out), gid);
}

// Kernel 3: Premultiplied linear RGBA16F center-sampled dissolve.
kernel void ovp_blend_dissolve(
    texture2d<half, access::read>  tex_a [[texture(0)]],
    texture2d<half, access::read>  tex_b [[texture(1)]],
    texture2d<half, access::write> dst   [[texture(2)]],
    constant float &weight               [[buffer(0)]],
    uint2 gid                            [[thread_position_in_grid]]
) {
    if (gid.x >= dst.get_width() || gid.y >= dst.get_height()) return;
    float4 a = float4(tex_a.read(gid));
    float4 b = float4(tex_b.read(gid));
    float4 out = mix(a, b, weight);
    dst.write(half4(out), gid);
}

struct EncodeUniforms {
    uint width;
    uint height;
    uint transfer_out;
    uint bgra_order;
    uint opaque_black_bg;
    uint wide;
};

// Kernel 4: Unpremultiply safely, encode output transfer, quantize round-half-up to 8-bit RGBA/BGRA.
kernel void ovp_encode_8bit(
    texture2d<half, access::read>  src [[texture(0)]],
    device uchar4                 *out [[buffer(0)]],
    constant EncodeUniforms       &u   [[buffer(1)]],
    uint2 gid                          [[thread_position_in_grid]]
) {
    if (gid.x >= u.width || gid.y >= u.height) return;
    float4 pm = float4(src.read(gid));
    float a = clamp(pm.a, 0.0f, 1.0f);
    float3 straight;
    if (u.opaque_black_bg != 0) {
        // Composite over opaque black canvas for final SDR video delivery
        straight = pm.rgb;
        a = 1.0f;
    } else {
        straight = (a > 1e-6f) ? (pm.rgb / a) : float3(0.0f);
    }
    float3 enc = encode_transfer(straight, u.transfer_out);
    if (u.wide != 0) {
        device ushort4 *words = reinterpret_cast<device ushort4 *>(out);
        words[gid.y * u.width + gid.x] = ushort4(floor(clamp(float4(enc, a), 0.0f, 1.0f) * 65535.0f + 0.5f));
        return;
    }
    // One deterministic, zero-mean ordered dither at delivery quantization.
    // Keep raw linear copies and exact code values (including half rounding) intact.
    if (u.transfer_out != 3u) {
        constexpr uint bayer[16] = {0,8,2,10,12,4,14,6,3,11,1,9,15,7,13,5};
        float offset = (float(bayer[(gid.y & 3u)*4u + (gid.x & 3u)]) - 7.5f) / 16.0f;
        float3 codes = enc * 255.0f;
        enc += select(float3(0.0f), float3(offset / 255.0f), abs(codes-round(codes)) > 0.07f);
    }
    uint r = uint(clamp(floor(255.0f * enc.r + 0.5f), 0.0f, 255.0f));
    uint g = uint(clamp(floor(255.0f * enc.g + 0.5f), 0.0f, 255.0f));
    uint b = uint(clamp(floor(255.0f * enc.b + 0.5f), 0.0f, 255.0f));
    uint al = uint(clamp(floor(255.0f * a + 0.5f), 0.0f, 255.0f));
    uint idx = gid.y * u.width + gid.x;
    out[idx] = (u.bgra_order != 0) ? uchar4(b, g, r, al) : uchar4(r, g, b, al);
}

// Kernel 5: Write straight to a CAMetalLayer BGRA8Unorm drawable texture.
kernel void ovp_present_drawable(
    texture2d<half, access::read>   src      [[texture(0)]],
    texture2d<float, access::write> drawable [[texture(1)]],
    constant EncodeUniforms         &u       [[buffer(0)]],
    uint2 gid                                [[thread_position_in_grid]]
) {
    uint dw = drawable.get_width();
    uint dh = drawable.get_height();
    if (gid.x >= dw || gid.y >= dh) return;
    // Aspect-fit letterbox/pillarbox inside drawable
    float sx_f = float(u.width);
    float sy_f = float(u.height);
    float scale = min(float(dw) / sx_f, float(dh) / sy_f);
    float disp_w = sx_f * scale;
    float disp_h = sy_f * scale;
    float ox = 0.5f * (float(dw) - disp_w);
    float oy = 0.5f * (float(dh) - disp_h);
    float fx = (float(gid.x) + 0.5f - ox) / scale;
    float fy = (float(gid.y) + 0.5f - oy) / scale;
    if (fx < 0.0f || fx >= sx_f || fy < 0.0f || fy >= sy_f) {
        drawable.write(float4(0.035f, 0.043f, 0.055f, 1.0f), gid);
        return;
    }
    uint2 sp = uint2(min(uint(fx), u.width - 1), min(uint(fy), u.height - 1));
    float4 pm = float4(src.read(sp));
    float3 enc = encode_transfer(pm.rgb, u.transfer_out);
    drawable.write(float4(enc, 1.0f), gid);
}

// Kernel 6: GPU transfer oracle probe for ENG-001 certification.
kernel void ovp_transfer_probe(
    device const float *linear_in [[buffer(0)]],
    device uint        *out_codes [[buffer(1)]],
    constant uint      &count     [[buffer(2)]],
    uint gid                      [[thread_position_in_grid]]
) {
    if (gid >= count) return;
    float x = linear_in[gid];
    out_codes[gid * 3 + 0] = uint(clamp(floor(255.0f * linear_to_srgb(x) + 0.5f), 0.0f, 255.0f));
    out_codes[gid * 3 + 1] = uint(clamp(floor(255.0f * linear_to_rec709(x) + 0.5f), 0.0f, 255.0f));
    out_codes[gid * 3 + 2] = uint(clamp(floor(255.0f * linear_to_bt1886(x) + 0.5f), 0.0f, 255.0f));
}

struct ScopeUniforms {
    uint width;
    uint height;
    uint transfer_out;
};

// Kernel 7: Real-time Metal GPU Video Scopes (Luma Waveform 128x64, RGB Parade 3x64x64, Vectorscope 64x64).
kernel void ovp_compute_scopes(
    texture2d<half, access::read> src           [[texture(0)]],
    device atomic_uint           *luma_wave     [[buffer(0)]],
    device atomic_uint           *rgb_parade    [[buffer(1)]],
    device atomic_uint           *vectorscope   [[buffer(2)]],
    constant ScopeUniforms       &su            [[buffer(3)]],
    uint2 gid                                   [[thread_position_in_grid]]
) {
    if (gid.x >= su.width || gid.y >= su.height) return;
    float4 pm = float4(src.read(gid));
    float3 enc = encode_transfer(pm.rgb, su.transfer_out);

    // Rec.709 Y'CbCr for broadcast waveform & vectorscope graticule
    float y  = clamp(dot(enc, float3(0.2126f, 0.7152f, 0.0722f)), 0.0f, 1.0f);
    float cb = clamp((enc.b - y) / 1.8556f, -0.5f, 0.5f);
    float cr = clamp((enc.r - y) / 1.5748f, -0.5f, 0.5f);

    // 1. Luma Waveform: 128 cols x 64 rows (row 0 = 0 IRE bottom, row 63 = 100 IRE top)
    uint wx = min(127u, (gid.x * 128u) / max(1u, su.width));
    uint wy = min(63u, uint(floor(y * 63.0f + 0.5f)));
    atomic_fetch_add_explicit(&luma_wave[wy * 128u + wx], 1u, memory_order_relaxed);

    // 2. RGB Parade: 3 channels x 64 cols x 64 rows
    uint px = min(63u, (gid.x * 64u) / max(1u, su.width));
    uint ry = min(63u, uint(floor(clamp(enc.r, 0.0f, 1.0f) * 63.0f + 0.5f)));
    uint gy = min(63u, uint(floor(clamp(enc.g, 0.0f, 1.0f) * 63.0f + 0.5f)));
    uint by = min(63u, uint(floor(clamp(enc.b, 0.0f, 1.0f) * 63.0f + 0.5f)));
    atomic_fetch_add_explicit(&rgb_parade[0u * 4096u + ry * 64u + px], 1u, memory_order_relaxed);
    atomic_fetch_add_explicit(&rgb_parade[1u * 4096u + gy * 64u + px], 1u, memory_order_relaxed);
    atomic_fetch_add_explicit(&rgb_parade[2u * 4096u + by * 64u + px], 1u, memory_order_relaxed);

    // 3. Vectorscope: 64 x 64 (Cb horizontal, Cr vertical)
    uint vx = min(63u, uint(floor((cb + 0.5f) * 63.0f + 0.5f)));
    uint vy = min(63u, uint(floor((cr + 0.5f) * 63.0f + 0.5f)));
    atomic_fetch_add_explicit(&vectorscope[vy * 64u + vx], 1u, memory_order_relaxed);
}

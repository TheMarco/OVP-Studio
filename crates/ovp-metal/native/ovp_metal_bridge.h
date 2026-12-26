#ifndef OVP_METAL_BRIDGE_H
#define OVP_METAL_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

typedef struct OvpMetalContext OvpMetalContext;

typedef struct {
    uint32_t src_w;
    uint32_t src_h;
    uint32_t transfer_in;    // 0=srgb, 1=rec709, 2=bt1886, 3=linear
    uint32_t yuv_full_range; // 0=limited, 1=full
    float exposure_stops;
    float opacity;
    float fade_gain;
    float tx;
    float ty;
    float scale;
    float rotation_deg;
    float crop_left;
    float crop_right;
    float crop_top;
    float crop_bottom;
    // Linear 3-way color grade + .cube 3D LUT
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
    uint32_t lut_size;          // 0 when no LUT; otherwise N for N^3 RGBA32F table
    const float *lut_rgba32f;   // non-null when lut_size > 0
    uint32_t rgba16;
    const uint8_t *rgba_pixels; // non-null for CPU straight RGBA8 input
    void *cv_pixel_buffer;      // non-null for zero-copy CVPixelBufferRef input
    const void *passes;
    uint32_t pass_count;
} OvpMetalLayerInput;

typedef struct {
    uint8_t luma_wave[128 * 64];     // 128 cols x 64 IRE rows, 0..255 log density
    uint8_t rgb_parade[3 * 64 * 64]; // R, G, B each 64 cols x 64 IRE rows
    uint8_t vectorscope[64 * 64];    // 64 Cb x 64 Cr
} OvpMetalScopes;

typedef struct {
    char device_name[128];
    uint64_t frames_rendered;
    uint64_t zero_copy_cv_frames;
    uint64_t cpu_upload_frames;
    uint32_t pooled_textures;
    double last_gpu_ms;
} OvpMetalStats;

OvpMetalContext *ovp_metal_create(const uint8_t *metallib_bytes, size_t metallib_len);
void ovp_metal_destroy(OvpMetalContext *ctx);
void ovp_metal_get_stats(OvpMetalContext *ctx, OvpMetalStats *out_stats);

// Run GPU transfer probe: for each float in linear_in[0..count], writes 3 uint32 codes (srgb, rec709, bt1886).
int ovp_metal_transfer_probe(OvpMetalContext *ctx, const float *linear_in, uint32_t *out_codes, uint32_t count);

// Evaluate 1 layer, or 2-layer dissolve (dissolve_weight >= 0), or stack of N layers with source-over.
// Writes encoded RGBA8 or wide RGBA16LE (width * height * 4 or 8 bytes) when out_rgba != NULL,
// and/or presents directly to ca_metal_layer (CAMetalLayer*) when ca_metal_layer != NULL.
int ovp_metal_composite(
    OvpMetalContext *ctx,
    uint32_t width,
    uint32_t height,
    const OvpMetalLayerInput *layers,
    uint32_t layer_count,
    float dissolve_weight,   // < 0 means source-over stack; [0..1] means dissolve layer[0] -> layer[1]
    uint32_t transfer_out,   // 0=srgb, 1=rec709, 2=bt1886, 3=linear
    uint32_t opaque_black_bg,
    uint32_t wide,
    uint8_t *out_rgba,
    void *ca_metal_layer
);

// Composite frame on Metal GPU and compute real-time Luma Waveform, RGB Parade, and Vectorscope!
int ovp_metal_compute_scopes(
    OvpMetalContext *ctx,
    uint32_t width,
    uint32_t height,
    const OvpMetalLayerInput *layers,
    uint32_t layer_count,
    float dissolve_weight,
    uint32_t transfer_out,
    OvpMetalScopes *out_scopes
);

#endif

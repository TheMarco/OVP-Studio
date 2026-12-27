#import "ovp_metal_bridge.h"
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#include <math.h>
#include <string.h>

typedef struct {
    uint32_t dst_w;
    uint32_t dst_h;
    uint32_t src_w;
    uint32_t src_h;
    uint32_t transfer_in;
    uint32_t yuv_full_range;
    float exposure_stops;
    float opacity;
    float fade_gain;
    float tx;
    float ty;
    float scale;
    float cos_rot;
    float sin_rot;
    float crop_left;
    float crop_right;
    float crop_top;
    float crop_bottom;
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
    uint32_t has_lut;
} LayerUniforms;

typedef struct {
    uint32_t width;
    uint32_t height;
    uint32_t transfer_out;
    uint32_t bgra_order;
    uint32_t opaque_black_bg;
    uint32_t wide;
} EncodeUniforms;

typedef struct {
    uint32_t width;
    uint32_t height;
    uint32_t transfer_out;
} ScopeUniforms;

struct OvpMetalContext {
    id<MTLDevice> device;
    id<MTLCommandQueue> queue;
    id<MTLLibrary> library;
    id<MTLComputePipelineState> pso_eval_rgba;
    id<MTLComputePipelineState> pso_eval_nv12;
    id<MTLComputePipelineState> pso_over;
    id<MTLComputePipelineState> pso_dissolve;
    id<MTLComputePipelineState> pso_encode_8bit;
    id<MTLComputePipelineState> pso_present;
    id<MTLComputePipelineState> pso_transfer_probe;
    id<MTLComputePipelineState> pso_scopes;
    CVMetalTextureCacheRef texture_cache;

    // Pooled RGBA16F working targets + dummy 1x1x1 3D LUT + scope atomic buffers
    uint32_t pool_w;
    uint32_t pool_h;
    id<MTLTexture> tex_accum_a;
    id<MTLTexture> tex_accum_b;
    id<MTLTexture> tex_layer;
    id<MTLTexture> scratch;
    id<MTLTexture> dummy_lut_3d;
    id<MTLBuffer> readback_buf;
    size_t readback_cap;
    id<MTLBuffer> scope_luma_buf;
    id<MTLBuffer> scope_parade_buf;
    id<MTLBuffer> scope_vec_buf;

    uint64_t frames_rendered;
    uint64_t zero_copy_cv_frames;
    uint64_t cpu_upload_frames;
    double last_gpu_ms;
};

static id<MTLComputePipelineState> make_pso(id<MTLDevice> dev, id<MTLLibrary> lib, NSString *name) {
    id<MTLFunction> fn = [lib newFunctionWithName:name];
    if (!fn) return nil;
    NSError *err = nil;
    id<MTLComputePipelineState> pso = [dev newComputePipelineStateWithFunction:fn error:&err];
    return pso;
}

static id<MTLTexture> make_rgba16f(id<MTLDevice> dev, uint32_t w, uint32_t h) {
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA16Float
                                                                                    width:w
                                                                                   height:h
                                                                                mipmapped:NO];
    desc.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite;
    desc.storageMode = MTLStorageModePrivate;
    return [dev newTextureWithDescriptor:desc];
}

static void ensure_pool(OvpMetalContext *ctx, uint32_t w, uint32_t h) {
    if (ctx->pool_w == w && ctx->pool_h == h && ctx->tex_accum_a && ctx->tex_accum_b && ctx->tex_layer) {
        return;
    }
    ctx->tex_accum_a = make_rgba16f(ctx->device, w, h);
    ctx->tex_accum_b = make_rgba16f(ctx->device, w, h);
    ctx->scratch = nil;
    ctx->tex_layer   = make_rgba16f(ctx->device, w, h);
    ctx->pool_w = w;
    ctx->pool_h = h;
}

static void ensure_readback(OvpMetalContext *ctx, size_t bytes) {
    if (ctx->readback_buf && ctx->readback_cap >= bytes) return;
    ctx->readback_buf = [ctx->device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    ctx->readback_cap = bytes;
}

static void dispatch_2d(id<MTLComputeCommandEncoder> enc, id<MTLComputePipelineState> pso, uint32_t w, uint32_t h) {
    NSUInteger tw = pso.threadExecutionWidth;
    NSUInteger th = pso.maxTotalThreadsPerThreadgroup / tw;
    if (th > 16) th = 16;
    if (th < 1) th = 1;
    MTLSize tg = MTLSizeMake(tw, th, 1);
    MTLSize grid = MTLSizeMake(w, h, 1);
    [enc setComputePipelineState:pso];
    [enc dispatchThreads:grid threadsPerThreadgroup:tg];
}

OvpMetalContext *ovp_metal_create(const uint8_t *metallib_bytes, size_t metallib_len) {
    @autoreleasepool {
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        if (!dev) return NULL;
        id<MTLCommandQueue> queue = [dev newCommandQueue];
        if (!queue) return NULL;

        dispatch_data_t data = dispatch_data_create(metallib_bytes, metallib_len, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        NSError *err = nil;
        id<MTLLibrary> lib = [dev newLibraryWithData:data error:&err];
        if (!lib) return NULL;

        OvpMetalContext *ctx = (OvpMetalContext *)calloc(1, sizeof(OvpMetalContext));
        ctx->device = dev;
        ctx->queue = queue;
        ctx->library = lib;
        ctx->pso_eval_rgba = make_pso(dev, lib, @"ovp_eval_layer");
        ctx->pso_eval_nv12 = make_pso(dev, lib, @"ovp_eval_nv12_layer");
        ctx->pso_over = make_pso(dev, lib, @"ovp_blend_over");
        ctx->pso_dissolve = make_pso(dev, lib, @"ovp_blend_dissolve");
        ctx->pso_encode_8bit = make_pso(dev, lib, @"ovp_encode_8bit");
        ctx->pso_present = make_pso(dev, lib, @"ovp_present_drawable");
        ctx->pso_transfer_probe = make_pso(dev, lib, @"ovp_transfer_probe");
        ctx->pso_scopes = make_pso(dev, lib, @"ovp_compute_scopes");

        if (!ctx->pso_eval_rgba || !ctx->pso_eval_nv12 || !ctx->pso_over ||
            !ctx->pso_dissolve || !ctx->pso_encode_8bit || !ctx->pso_present ||
            !ctx->pso_transfer_probe || !ctx->pso_scopes) {
            ovp_metal_destroy(ctx);
            return NULL;
        }

        // Create 1x1x1 dummy 3D LUT texture for layers without a .cube LUT attached
        MTLTextureDescriptor *ld = [[MTLTextureDescriptor alloc] init];
        ld.textureType = MTLTextureType3D;
        ld.pixelFormat = MTLPixelFormatRGBA32Float;
        ld.width = 1;
        ld.height = 1;
        ld.depth = 1;
        ld.usage = MTLTextureUsageShaderRead;
        ld.storageMode = MTLStorageModeShared;
        ctx->dummy_lut_3d = [dev newTextureWithDescriptor:ld];
        float one_px[4] = {0.0f, 0.0f, 0.0f, 1.0f};
        [ctx->dummy_lut_3d replaceRegion:MTLRegionMake3D(0, 0, 0, 1, 1, 1)
                             mipmapLevel:0
                                   slice:0
                               withBytes:one_px
                             bytesPerRow:16
                           bytesPerImage:16];

        ctx->scope_luma_buf   = [dev newBufferWithLength:sizeof(uint32_t) * 128 * 64     options:MTLResourceStorageModeShared];
        ctx->scope_parade_buf = [dev newBufferWithLength:sizeof(uint32_t) * 3 * 64 * 64  options:MTLResourceStorageModeShared];
        ctx->scope_vec_buf    = [dev newBufferWithLength:sizeof(uint32_t) * 64 * 64      options:MTLResourceStorageModeShared];

        CVMetalTextureCacheCreate(kCFAllocatorDefault, NULL, dev, NULL, &ctx->texture_cache);
        return ctx;
    }
}

void ovp_metal_destroy(OvpMetalContext *ctx) {
    if (!ctx) return;
    @autoreleasepool {
        if (ctx->texture_cache) {
            CFRelease(ctx->texture_cache);
            ctx->texture_cache = NULL;
        }
        ctx->tex_accum_a = nil;
        ctx->tex_accum_b = nil;
        ctx->scratch = nil;
        ctx->tex_layer = nil;
        ctx->dummy_lut_3d = nil;
        ctx->readback_buf = nil;
        ctx->scope_luma_buf = nil;
        ctx->scope_parade_buf = nil;
        ctx->scope_vec_buf = nil;
        ctx->pso_eval_rgba = nil;
        ctx->pso_eval_nv12 = nil;
        ctx->pso_over = nil;
        ctx->pso_dissolve = nil;
        ctx->pso_encode_8bit = nil;
        ctx->pso_present = nil;
        ctx->pso_transfer_probe = nil;
        ctx->pso_scopes = nil;
        ctx->library = nil;
        ctx->queue = nil;
        ctx->device = nil;
        free(ctx);
    }
}

void ovp_metal_get_stats(OvpMetalContext *ctx, OvpMetalStats *out_stats) {
    if (!ctx || !out_stats) return;
    memset(out_stats, 0, sizeof(*out_stats));
    const char *name = ctx->device.name.UTF8String;
    if (name) {
        strncpy(out_stats->device_name, name, sizeof(out_stats->device_name) - 1);
    }
    out_stats->frames_rendered = ctx->frames_rendered;
    out_stats->zero_copy_cv_frames = ctx->zero_copy_cv_frames;
    out_stats->cpu_upload_frames = ctx->cpu_upload_frames;
    out_stats->pooled_textures = (ctx->tex_accum_a ? (ctx->scratch ? 4 : 3) : 0);
    out_stats->last_gpu_ms = ctx->last_gpu_ms;
}

int ovp_metal_transfer_probe(OvpMetalContext *ctx, const float *linear_in, uint32_t *out_codes, uint32_t count) {
    if (!ctx || !linear_in || !out_codes || count == 0) return -1;
    @autoreleasepool {
        id<MTLBuffer> in_buf = [ctx->device newBufferWithBytes:linear_in
                                                        length:sizeof(float) * count
                                                       options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf = [ctx->device newBufferWithLength:sizeof(uint32_t) * count * 3
                                                         options:MTLResourceStorageModeShared];
        id<MTLCommandBuffer> cmd = [ctx->queue commandBuffer];
        id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
        [enc setComputePipelineState:ctx->pso_transfer_probe];
        [enc setBuffer:in_buf offset:0 atIndex:0];
        [enc setBuffer:out_buf offset:0 atIndex:1];
        [enc setBytes:&count length:sizeof(count) atIndex:2];
        [enc dispatchThreads:MTLSizeMake(count, 1, 1) threadsPerThreadgroup:MTLSizeMake(MIN(count, 64u), 1, 1)];
        [enc endEncoding];
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) return -2;
        memcpy(out_codes, out_buf.contents, sizeof(uint32_t) * count * 3);
        return 0;
    }
}

static int encode_layer_pass(
    id<MTLTexture> previous,
    OvpMetalContext *ctx,
    id<MTLCommandBuffer> cmd,
    const OvpMetalLayerInput *layer,
    uint32_t dst_w,
    uint32_t dst_h,
    id<MTLTexture> target,
    NSMutableArray *retained_cv_textures
) {
    if (!layer || !target) return -3;
    if (!previous && (!layer->src_w || !layer->src_h ||
        layer->src_w > 16384 || layer->src_h > 16384)) return -3;
    float rad = layer->rotation_deg * (float)(M_PI / 180.0);
    LayerUniforms u;
    u.dst_w = dst_w;
    u.dst_h = dst_h;
    u.src_w = layer->src_w;
    u.src_h = layer->src_h;
    u.transfer_in = previous ? 6u : layer->transfer_in; // premultiplied linear input
    if (previous) {
        u.src_w = dst_w;
        u.src_h = dst_h;
    }
    u.yuv_full_range = layer->yuv_full_range;
    u.exposure_stops = layer->exposure_stops;
    u.opacity = layer->opacity;
    u.fade_gain = layer->fade_gain;
    u.tx = layer->tx;
    u.ty = layer->ty;
    u.scale = layer->scale;
    u.cos_rot = cosf(rad);
    u.sin_rot = sinf(rad);
    u.crop_left = layer->crop_left;
    u.crop_right = layer->crop_right;
    u.crop_top = layer->crop_top;
    u.crop_bottom = layer->crop_bottom;
    u.lift_r = layer->lift_r;
    u.lift_g = layer->lift_g;
    u.lift_b = layer->lift_b;
    u.gamma_r = layer->gamma_r > 0.0f ? layer->gamma_r : 1.0f;
    u.gamma_g = layer->gamma_g > 0.0f ? layer->gamma_g : 1.0f;
    u.gamma_b = layer->gamma_b > 0.0f ? layer->gamma_b : 1.0f;
    u.gain_r = layer->gain_r;
    u.gain_g = layer->gain_g;
    u.gain_b = layer->gain_b;
    u.temp = layer->temp;
    u.tint = layer->tint;
    u.saturation = layer->saturation;
    u.contrast = layer->contrast > 0.0f ? layer->contrast : 1.0f;
    u.lut_intensity = layer->lut_intensity;
    u.has_lut = (layer->lut_size > 1 && layer->lut_rgba32f != NULL) ? 1u : 0u;

    id<MTLTexture> lut_tex = ctx->dummy_lut_3d;
    if (u.has_lut != 0) {
        uint32_t sz = layer->lut_size;
        MTLTextureDescriptor *ld = [[MTLTextureDescriptor alloc] init];
        ld.textureType = MTLTextureType3D;
        ld.pixelFormat = MTLPixelFormatRGBA32Float;
        ld.width = sz;
        ld.height = sz;
        ld.depth = sz;
        ld.usage = MTLTextureUsageShaderRead;
        ld.storageMode = MTLStorageModeShared;
        id<MTLTexture> t3d = [ctx->device newTextureWithDescriptor:ld];
        if (!t3d) return -3;
        {
            [t3d replaceRegion:MTLRegionMake3D(0, 0, 0, sz, sz, sz)
                   mipmapLevel:0
                         slice:0
                     withBytes:layer->lut_rgba32f
                   bytesPerRow:(NSUInteger)sz * 16
                 bytesPerImage:(NSUInteger)sz * (NSUInteger)sz * 16];
            lut_tex = t3d;
            [retained_cv_textures addObject:t3d];
        }
    }

    if (previous) {
        id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
        [enc setTexture:previous atIndex:0];
        [enc setTexture:target atIndex:1];
        [enc setTexture:lut_tex atIndex:2];
        [enc setBytes:&u length:sizeof(u) atIndex:0];
        dispatch_2d(enc, ctx->pso_eval_rgba, dst_w, dst_h);
        [enc endEncoding];
        return 0;
    }
    if (layer->cv_pixel_buffer != NULL && ctx->texture_cache != NULL) {
        CVPixelBufferRef pb = (CVPixelBufferRef)layer->cv_pixel_buffer;
        OSType fmt = CVPixelBufferGetPixelFormatType(pb);
        size_t planes = CVPixelBufferGetPlaneCount(pb);
        if (planes == 2 && (fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ||
                            fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
                            fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange ||
                            fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange)) {
            BOOL is10 = (fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange ||
                         fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange);
            // Bit 1 denotes P010 (ten significant bits, left aligned).
            u.yuv_full_range = (is10 ? 2u : 0u) |
                ((fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
                  fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange) ? 1u : 0u);
            MTLPixelFormat y_fmt = is10 ? MTLPixelFormatR16Unorm : MTLPixelFormatR8Unorm;
            MTLPixelFormat uv_fmt = is10 ? MTLPixelFormatRG16Unorm : MTLPixelFormatRG8Unorm;
            CVMetalTextureRef cv_y = NULL, cv_uv = NULL;
            size_t yw = CVPixelBufferGetWidthOfPlane(pb, 0);
            size_t yh = CVPixelBufferGetHeightOfPlane(pb, 0);
            size_t uvw = CVPixelBufferGetWidthOfPlane(pb, 1);
            size_t uvh = CVPixelBufferGetHeightOfPlane(pb, 1);
            if (CVMetalTextureCacheCreateTextureFromImage(kCFAllocatorDefault, ctx->texture_cache, pb, NULL, y_fmt, yw, yh, 0, &cv_y) == kCVReturnSuccess &&
                CVMetalTextureCacheCreateTextureFromImage(kCFAllocatorDefault, ctx->texture_cache, pb, NULL, uv_fmt, uvw, uvh, 1, &cv_uv) == kCVReturnSuccess) {
                id<MTLTexture> tex_y = CVMetalTextureGetTexture(cv_y);
                id<MTLTexture> tex_uv = CVMetalTextureGetTexture(cv_uv);
                id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                [enc setTexture:tex_y atIndex:0];
                [enc setTexture:tex_uv atIndex:1];
                [enc setTexture:target atIndex:2];
                [enc setTexture:lut_tex atIndex:3];
                [enc setBytes:&u length:sizeof(u) atIndex:0];
                dispatch_2d(enc, ctx->pso_eval_nv12, dst_w, dst_h);
                [enc endEncoding];
                [retained_cv_textures addObject:(__bridge_transfer id)cv_y];
                [retained_cv_textures addObject:(__bridge_transfer id)cv_uv];
                ctx->zero_copy_cv_frames++;
                return 0;
            }
            if (cv_y) CFRelease(cv_y);
            if (cv_uv) CFRelease(cv_uv);
        } else if (fmt == kCVPixelFormatType_32BGRA) {
            CVMetalTextureRef cv_bgra = NULL;
            size_t w = CVPixelBufferGetWidth(pb);
            size_t h = CVPixelBufferGetHeight(pb);
            if (CVMetalTextureCacheCreateTextureFromImage(kCFAllocatorDefault, ctx->texture_cache, pb, NULL, MTLPixelFormatBGRA8Unorm, w, h, 0, &cv_bgra) == kCVReturnSuccess) {
                id<MTLTexture> tex = CVMetalTextureGetTexture(cv_bgra);
                id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                [enc setTexture:tex atIndex:0];
                [enc setTexture:target atIndex:1];
                [enc setTexture:lut_tex atIndex:2];
                [enc setBytes:&u length:sizeof(u) atIndex:0];
                dispatch_2d(enc, ctx->pso_eval_rgba, dst_w, dst_h);
                [enc endEncoding];
                [retained_cv_textures addObject:(__bridge_transfer id)cv_bgra];
                ctx->zero_copy_cv_frames++;
                return 0;
            }
        }
    }

    if (!layer->rgba_pixels) return -3;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:(layer->rgba16 ? MTLPixelFormatRGBA16Unorm : MTLPixelFormatRGBA8Unorm)
                                                                                    width:layer->src_w
                                                                                   height:layer->src_h
                                                                                mipmapped:NO];
    desc.usage = MTLTextureUsageShaderRead;
    desc.storageMode = MTLStorageModeShared;
    id<MTLTexture> src_tex = [ctx->device newTextureWithDescriptor:desc];
    if (!src_tex) return -3;
    [src_tex replaceRegion:MTLRegionMake2D(0, 0, layer->src_w, layer->src_h)
               mipmapLevel:0
                 withBytes:layer->rgba_pixels
               bytesPerRow:(NSUInteger)layer->src_w * (layer->rgba16 ? 8 : 4)];
    id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
    [enc setTexture:src_tex atIndex:0];
    [enc setTexture:target atIndex:1];
    [enc setTexture:lut_tex atIndex:2];
    [enc setBytes:&u length:sizeof(u) atIndex:0];
    dispatch_2d(enc, ctx->pso_eval_rgba, dst_w, dst_h);
    [enc endEncoding];
    ctx->cpu_upload_frames++;
    return 0;
}

// Alternate the destination with one private scratch texture. Tracked
// resources and ordered encoders keep every pass in the same command buffer.
static int encode_layer_eval(OvpMetalContext *ctx, id<MTLCommandBuffer> cmd,
    const OvpMetalLayerInput *layer, uint32_t w, uint32_t h,
    id<MTLTexture> target, NSMutableArray *retained) {
    if (layer->pass_count && !ctx->scratch) {
        ctx->scratch = make_rgba16f(ctx->device, w, h);
        if (!ctx->scratch) return -3;
    }
    const OvpMetalLayerInput *passes = layer->passes;
    id<MTLTexture> previous = nil;
    for (uint32_t i = 0; i <= layer->pass_count; i++) {
        id<MTLTexture> dst = (layer->pass_count - i) % 2 ? ctx->scratch : target;
        int rc = encode_layer_pass(previous, ctx, cmd, i ? &passes[i-1] : layer,
                                   w, h, dst, retained);
        if (rc) return rc;
        previous = dst;
    }
    return 0;
}

int ovp_metal_composite(
    OvpMetalContext *ctx,
    uint32_t width,
    uint32_t height,
    const OvpMetalLayerInput *layers,
    uint32_t layer_count,
    float dissolve_weight,
    uint32_t transfer_out,
    uint32_t opaque_black_bg,
    uint32_t wide,
    uint8_t *out_rgba,
    void *ca_metal_layer
) {
    if (!ctx || width == 0 || height == 0) return -1;
    @autoreleasepool {
        ensure_pool(ctx, width, height);
        NSMutableArray *retained = [NSMutableArray array];
        id<MTLCommandBuffer> cmd = [ctx->queue commandBuffer];
        CFAbsoluteTime t0 = CFAbsoluteTimeGetCurrent();

        id<MTLTexture> final_tex = ctx->tex_accum_a;

        if (layer_count == 0) {
            // Clear transparent black canvas
            MTLRenderPassDescriptor *rp = [MTLRenderPassDescriptor renderPassDescriptor];
            rp.colorAttachments[0].texture = ctx->tex_accum_a;
            rp.colorAttachments[0].loadAction = MTLLoadActionClear;
            rp.colorAttachments[0].storeAction = MTLStoreActionStore;
            rp.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 0);
            id<MTLRenderCommandEncoder> renc = [cmd renderCommandEncoderWithDescriptor:rp];
            [renc endEncoding];
        } else if (dissolve_weight >= 0.0f && layer_count == 2) {
            if (encode_layer_eval(ctx, cmd, &layers[0], width, height, ctx->tex_accum_a, retained) != 0) return -4;
            if (encode_layer_eval(ctx, cmd, &layers[1], width, height, ctx->tex_layer, retained) != 0) return -5;
            id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
            [enc setTexture:ctx->tex_accum_a atIndex:0];
            [enc setTexture:ctx->tex_layer atIndex:1];
            [enc setTexture:ctx->tex_accum_b atIndex:2];
            [enc setBytes:&dissolve_weight length:sizeof(dissolve_weight) atIndex:0];
            dispatch_2d(enc, ctx->pso_dissolve, width, height);
            [enc endEncoding];
            final_tex = ctx->tex_accum_b;
        } else {
            if (encode_layer_eval(ctx, cmd, &layers[0], width, height, ctx->tex_accum_a, retained) != 0) return -4;
            id<MTLTexture> cur = ctx->tex_accum_a;
            id<MTLTexture> alt = ctx->tex_accum_b;
            for (uint32_t i = 1; i < layer_count; i++) {
                if (encode_layer_eval(ctx, cmd, &layers[i], width, height, ctx->tex_layer, retained) != 0) return -6;
                id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                [enc setTexture:cur atIndex:0];
                [enc setTexture:ctx->tex_layer atIndex:1];
                [enc setTexture:alt atIndex:2];
                dispatch_2d(enc, ctx->pso_over, width, height);
                [enc endEncoding];
                id<MTLTexture> tmp = cur;
                cur = alt;
                alt = tmp;
            }
            final_tex = cur;
        }

        EncodeUniforms eu;
        eu.width = width;
        eu.height = height;
        eu.transfer_out = transfer_out;
        eu.bgra_order = 0;
        eu.opaque_black_bg = opaque_black_bg;
        eu.wide = wide;

        size_t bytes = (size_t)width * (size_t)height * (wide ? 8 : 4);
        if (out_rgba != NULL) {
            ensure_readback(ctx, bytes);
            id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
            [enc setTexture:final_tex atIndex:0];
            [enc setBuffer:ctx->readback_buf offset:0 atIndex:0];
            [enc setBytes:&eu length:sizeof(eu) atIndex:1];
            dispatch_2d(enc, ctx->pso_encode_8bit, width, height);
            [enc endEncoding];
        }

        id<CAMetalDrawable> drawable = nil;
        if (ca_metal_layer != NULL) {
            CAMetalLayer *ml = (__bridge CAMetalLayer *)ca_metal_layer;
            drawable = [ml nextDrawable];
            if (drawable != nil) {
                id<MTLTexture> dtex = drawable.texture;
                id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                [enc setTexture:final_tex atIndex:0];
                [enc setTexture:dtex atIndex:1];
                [enc setBytes:&eu length:sizeof(eu) atIndex:0];
                dispatch_2d(enc, ctx->pso_present, (uint32_t)dtex.width, (uint32_t)dtex.height);
                [enc endEncoding];
                [cmd presentDrawable:drawable];
            }
        }

        [cmd commit];
        [cmd waitUntilCompleted];
        CFAbsoluteTime t1 = CFAbsoluteTimeGetCurrent();
        if (cmd.status != MTLCommandBufferStatusCompleted) return -7;
        ctx->last_gpu_ms = (t1 - t0) * 1000.0;
        ctx->frames_rendered++;

        if (out_rgba != NULL) {
            memcpy(out_rgba, ctx->readback_buf.contents, bytes);
        }
        if (ctx->texture_cache) {
            CVMetalTextureCacheFlush(ctx->texture_cache, 0);
        }
        return 0;
    }
}

static void normalize_scope_bins(const uint32_t *src, uint8_t *dst, size_t count) {
    uint32_t peak = 1;
    for (size_t i = 0; i < count; i++) {
        if (src[i] > peak) peak = src[i];
    }
    float denom = log1pf((float)peak);
    if (denom < 1e-5f) denom = 1.0f;
    for (size_t i = 0; i < count; i++) {
        if (src[i] == 0) {
            dst[i] = 0;
        } else {
            float v = log1pf((float)src[i]) / denom;
            float scaled = fminf(255.0f, fmaxf(18.0f, v * 255.0f));
            dst[i] = (uint8_t)scaled;
        }
    }
}

int ovp_metal_compute_scopes(
    OvpMetalContext *ctx,
    uint32_t width,
    uint32_t height,
    const OvpMetalLayerInput *layers,
    uint32_t layer_count,
    float dissolve_weight,
    uint32_t transfer_out,
    OvpMetalScopes *out_scopes
) {
    if (!ctx || !out_scopes || width == 0 || height == 0) return -1;
    @autoreleasepool {
        ensure_pool(ctx, width, height);
        NSMutableArray *retained = [NSMutableArray array];
        id<MTLCommandBuffer> cmd = [ctx->queue commandBuffer];

        id<MTLTexture> final_tex = ctx->tex_accum_a;
        if (layer_count == 0) {
            MTLRenderPassDescriptor *rp = [MTLRenderPassDescriptor renderPassDescriptor];
            rp.colorAttachments[0].texture = ctx->tex_accum_a;
            rp.colorAttachments[0].loadAction = MTLLoadActionClear;
            rp.colorAttachments[0].storeAction = MTLStoreActionStore;
            rp.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 0);
            id<MTLRenderCommandEncoder> renc = [cmd renderCommandEncoderWithDescriptor:rp];
            [renc endEncoding];
        } else if (dissolve_weight >= 0.0f && layer_count == 2) {
            if (encode_layer_eval(ctx, cmd, &layers[0], width, height, ctx->tex_accum_a, retained) != 0) return -4;
            if (encode_layer_eval(ctx, cmd, &layers[1], width, height, ctx->tex_layer, retained) != 0) return -5;
            id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
            [enc setTexture:ctx->tex_accum_a atIndex:0];
            [enc setTexture:ctx->tex_layer atIndex:1];
            [enc setTexture:ctx->tex_accum_b atIndex:2];
            [enc setBytes:&dissolve_weight length:sizeof(dissolve_weight) atIndex:0];
            dispatch_2d(enc, ctx->pso_dissolve, width, height);
            [enc endEncoding];
            final_tex = ctx->tex_accum_b;
        } else {
            if (encode_layer_eval(ctx, cmd, &layers[0], width, height, ctx->tex_accum_a, retained) != 0) return -4;
            id<MTLTexture> cur = ctx->tex_accum_a;
            id<MTLTexture> alt = ctx->tex_accum_b;
            for (uint32_t i = 1; i < layer_count; i++) {
                if (encode_layer_eval(ctx, cmd, &layers[i], width, height, ctx->tex_layer, retained) != 0) return -6;
                id<MTLComputeCommandEncoder> enc = [cmd computeCommandEncoder];
                [enc setTexture:cur atIndex:0];
                [enc setTexture:ctx->tex_layer atIndex:1];
                [enc setTexture:alt atIndex:2];
                dispatch_2d(enc, ctx->pso_over, width, height);
                [enc endEncoding];
                id<MTLTexture> tmp = cur;
                cur = alt;
                alt = tmp;
            }
            final_tex = cur;
        }

        // Zero scope histogram buffers before atomic accumulation
        memset(ctx->scope_luma_buf.contents,   0, sizeof(uint32_t) * 128 * 64);
        memset(ctx->scope_parade_buf.contents, 0, sizeof(uint32_t) * 3 * 64 * 64);
        memset(ctx->scope_vec_buf.contents,    0, sizeof(uint32_t) * 64 * 64);

        ScopeUniforms su = { width, height, transfer_out };
        id<MTLComputeCommandEncoder> senc = [cmd computeCommandEncoder];
        [senc setTexture:final_tex atIndex:0];
        [senc setBuffer:ctx->scope_luma_buf offset:0 atIndex:0];
        [senc setBuffer:ctx->scope_parade_buf offset:0 atIndex:1];
        [senc setBuffer:ctx->scope_vec_buf offset:0 atIndex:2];
        [senc setBytes:&su length:sizeof(su) atIndex:3];
        dispatch_2d(senc, ctx->pso_scopes, width, height);
        [senc endEncoding];

        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) return -7;

        normalize_scope_bins((const uint32_t *)ctx->scope_luma_buf.contents, out_scopes->luma_wave, 128 * 64);
        normalize_scope_bins((const uint32_t *)ctx->scope_parade_buf.contents, out_scopes->rgb_parade, 3 * 64 * 64);
        normalize_scope_bins((const uint32_t *)ctx->scope_vec_buf.contents, out_scopes->vectorscope, 64 * 64);

        if (ctx->texture_cache) {
            CVMetalTextureCacheFlush(ctx->texture_cache, 0);
        }
        return 0;
    }
}

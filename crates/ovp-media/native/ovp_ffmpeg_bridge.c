#include "ovp_ffmpeg_bridge.h"

#ifdef __APPLE__
#include <CoreVideo/CoreVideo.h>
#endif
#include <libavcodec/avcodec.h>
#include <libavcodec/packet.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/avstring.h>
#include <libavutil/dict.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/pixdesc.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <libavutil/time.h>

static double monotonic_ms(void) {
    return (double)av_gettime_relative() / 1000.0;
}

struct OvpVideoDecoder {
    AVFormatContext *fmt;
    AVCodecContext *dec;
    AVBufferRef *hw_device;
    enum AVPixelFormat hw_format;
    enum AVHWDeviceType hw_type;
    int64_t last_target;
    struct SwsContext *sws;
    enum AVPixelFormat sws_src_fmt, sws_dst_fmt;
    int sws_src_w;
    int sws_src_h;
    int sws_dst_w;
    int sws_dst_h;
    // Square-pixel display raster: stored coded dims, SAR-resampled dims
    // before rotation, and final output dims (= info.width/height).
    int coded_w, coded_h;
    int pre_w, pre_h;
    int rotation_deg;   // counter-clockwise 0/90/180/270
    int needs_resample; // rotation or non-square pixels: CPU convert, no zero-copy
    uint8_t *conv_buf;  // SAR-sized scratch before rotation
    size_t conv_cap;
    int stream_idx;

    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw_frame;
    AVFrame *cached;     // most recently returned frame (pts <= last target)
    AVFrame *lookahead;  // next frame already read from decoder (pts > last target)
    int has_cached;
    int has_lookahead;
    int64_t cached_pts;

    OvpDecoderInfo info;
};

// Only negotiate the format advertised by the codec for this exact device.
// FFmpeg calls get_format again without the rejected format on setup failure.
static enum AVPixelFormat select_format(AVCodecContext *ctx, const enum AVPixelFormat *formats) {
    const OvpVideoDecoder *v = ctx->opaque;
    enum AVPixelFormat software = AV_PIX_FMT_NONE;
    for (const enum AVPixelFormat *p = formats; *p != AV_PIX_FMT_NONE; ++p) {
        if (*p == v->hw_format) return *p;
        const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(*p);
        if (software == AV_PIX_FMT_NONE && desc && !(desc->flags & AV_PIX_FMT_FLAG_HWACCEL))
            software = *p;
    }
    return software;
}

static AVCodecContext *make_decoder(OvpVideoDecoder *v, const AVCodec *codec, int hardware) {
    AVCodecContext *ctx = avcodec_alloc_context3(codec);
    if (!ctx) return NULL;
    if (avcodec_parameters_to_context(ctx, v->fmt->streams[v->stream_idx]->codecpar) < 0)
        goto fail;
    if (hardware) {
        ctx->hw_device_ctx = av_buffer_ref(v->hw_device);
        if (!ctx->hw_device_ctx) goto fail;
        ctx->opaque = v;
        ctx->get_format = select_format;
        // The presentation lookup can keep two decoded surfaces referenced.
        ctx->extra_hw_frames = 2;
    }
    if (avcodec_open2(ctx, codec, NULL) < 0) goto fail;
    return ctx;
fail:
    avcodec_free_context(&ctx);
    return NULL;
}

static AVCodecContext *try_accelerated_decoder(OvpVideoDecoder *v, const AVCodec *codec) {
    static const enum AVHWDeviceType order[] = {
#ifdef __APPLE__
        AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
#elif defined(_WIN32)
        AV_HWDEVICE_TYPE_D3D11VA, AV_HWDEVICE_TYPE_DXVA2,
#elif defined(__linux__)
        AV_HWDEVICE_TYPE_VAAPI, AV_HWDEVICE_TYPE_CUDA,
#endif
        AV_HWDEVICE_TYPE_NONE
    };
    for (int d = 0; order[d] != AV_HWDEVICE_TYPE_NONE; ++d) {
        for (int i = 0;; ++i) {
            const AVCodecHWConfig *cfg = avcodec_get_hw_config(codec, i);
            if (!cfg) break;
            if (cfg->device_type != order[d] || cfg->pix_fmt == AV_PIX_FMT_NONE ||
                !(cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX)) continue;
            if (av_hwdevice_ctx_create(&v->hw_device, order[d], NULL, NULL, 0) < 0) break;
            v->hw_format = cfg->pix_fmt;
            v->hw_type = cfg->device_type;
            AVCodecContext *ctx = make_decoder(v, codec, 1);
            if (ctx) {
                v->info.hw_videotoolbox_enabled = v->hw_type == AV_HWDEVICE_TYPE_VIDEOTOOLBOX;
                return ctx;
            }
            av_buffer_unref(&v->hw_device);
        }
    }
    return NULL;
}

static int64_t frame_pts(const AVFrame *f) {
    if (f->pts != AV_NOPTS_VALUE) return f->pts;
    if (f->best_effort_timestamp != AV_NOPTS_VALUE) return f->best_effort_timestamp;
    return 0;
}

// Snap a counter-clockwise display rotation to a supported bucket.
static int normalize_ccw_rotation(double rot) {
    if (!isfinite(rot)) return -1;
    rot = fmod(rot, 360.0);
    if (rot < 0) rot += 360.0;
    const int opts[4] = {0, 90, 180, 270};
    for (int i = 0; i < 4; i++) {
        double d = rot - opts[i];
        if (d < 0) d = -d;
        if (d < 0.01) return opts[i];
    }
    return -1;
}

// Conversion matrix into the working raster. Common SDR BT.601 and
// BT.2020 (non-constant-luminance) sources convert exactly; anything
// else keeps the previous default behavior.
static int sws_matrix_for(int colorspace) {
    switch (colorspace) {
        case AVCOL_SPC_BT709: return SWS_CS_ITU709;
        case AVCOL_SPC_BT2020_NCL:
        case AVCOL_SPC_BT2020_CL: return SWS_CS_BT2020;
        case AVCOL_SPC_SMPTE170M:
        case AVCOL_SPC_BT470BG:
        case AVCOL_SPC_SMPTE240M: return SWS_CS_ITU601;
        case AVCOL_SPC_UNSPECIFIED: return SWS_CS_ITU709; // match the native NV12 compositor
        default: return SWS_CS_DEFAULT;
    }
}

// Copy a square-pixel raster into out_rgba, rotating counter-clockwise.
// src is pre_w x pre_h; dst is info.width x info.height (swapped for 90/270).
static void rotate_rgba_into(const uint8_t *src, int src_w, int src_h, int bpp, int deg_ccw, uint8_t *dst) {
    int dst_w = (deg_ccw == 90 || deg_ccw == 270) ? src_h : src_w;
    for (int y = 0; y < (deg_ccw == 90 || deg_ccw == 270 ? src_w : src_h); y++) {
        for (int x = 0; x < dst_w; x++) {
            size_t si;
            if (deg_ccw == 90) si = (size_t)x * src_w + (src_w - 1 - y);
            else if (deg_ccw == 270) si = (size_t)(src_h - 1 - x) * src_w + y;
            else if (deg_ccw == 180) si = (size_t)(src_h - 1 - y) * src_w + (src_w - 1 - x);
            else si = (size_t)y * src_w + x;
            memcpy(dst + ((size_t)y * dst_w + x) * (size_t)bpp, src + si * (size_t)bpp, (size_t)bpp);
        }
    }
}

static int scale_cpu_to(OvpVideoDecoder *v, AVFrame *cpu, AVFrame *src, enum AVPixelFormat dst_fmt,
                        uint8_t *dst, int dst_w, int dst_h) {
    if (!v->sws || v->sws_dst_fmt != dst_fmt || v->sws_src_fmt != (enum AVPixelFormat)cpu->format ||
        v->sws_src_w != cpu->width || v->sws_src_h != cpu->height ||
        v->sws_dst_w != dst_w || v->sws_dst_h != dst_h) {
        if (v->sws) sws_freeContext(v->sws);
        v->sws = sws_getContext(
            cpu->width, cpu->height, (enum AVPixelFormat)cpu->format,
            dst_w, dst_h, dst_fmt,
            SWS_BILINEAR | SWS_ACCURATE_RND | SWS_FULL_CHR_H_INT, NULL, NULL, NULL
        );
        v->sws_dst_fmt = dst_fmt;
        v->sws_src_fmt = (enum AVPixelFormat)cpu->format;
        v->sws_src_w = cpu->width;
        v->sws_src_h = cpu->height;
        v->sws_dst_w = dst_w;
        v->sws_dst_h = dst_h;
    }
    if (!v->sws) return -4;
    const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(cpu->format);
    if (desc && !(desc->flags & AV_PIX_FMT_FLAG_RGB)) {
        int matrix = sws_matrix_for(src->colorspace == AVCOL_SPC_UNSPECIFIED ? v->dec->colorspace : src->colorspace);
        const int *coeffs = sws_getCoefficients(matrix);
        int full = src->color_range == AVCOL_RANGE_JPEG ||
                   (src->color_range == AVCOL_RANGE_UNSPECIFIED && v->info.yuv_full_range);
        if (sws_setColorspaceDetails(v->sws, coeffs, full, coeffs, 1, 0, 1<<16, 1<<16) < 0) return -4;
    }
    uint8_t *dst_data[4] = { dst, NULL, NULL, NULL };
    int dst_linesize[4] = { dst_w * (dst_fmt == AV_PIX_FMT_RGBA64LE ? 8 : 4), 0, 0, 0 };
    int lines = sws_scale(v->sws, (const uint8_t *const *)cpu->data, cpu->linesize, 0, cpu->height, dst_data, dst_linesize);
    return lines == dst_h ? 0 : -4;
}

OvpVideoDecoder *ovp_vdec_open(const char *path, int stream_index, int try_hardware, OvpDecoderInfo *info) {
    if (!path) return NULL;
    av_log_set_level(AV_LOG_ERROR);

    OvpVideoDecoder *v = (OvpVideoDecoder *)calloc(1, sizeof(OvpVideoDecoder));
    if (!v) return NULL;

    if (avformat_open_input(&v->fmt, path, NULL, NULL) < 0) {
        free(v);
        return NULL;
    }
    if (avformat_find_stream_info(v->fmt, NULL) < 0) {
        ovp_vdec_close(v);
        return NULL;
    }

    int idx = stream_index;
    if (idx < 0 || idx >= (int)v->fmt->nb_streams ||
        v->fmt->streams[idx]->codecpar->codec_type != AVMEDIA_TYPE_VIDEO) {
        idx = av_find_best_stream(v->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    }
    if (idx < 0) {
        ovp_vdec_close(v);
        return NULL;
    }
    v->stream_idx = idx;
    AVStream *st = v->fmt->streams[idx];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        ovp_vdec_close(v);
        return NULL;
    }

    if (try_hardware) v->dec = try_accelerated_decoder(v, codec);
    if (!v->dec) v->dec = make_decoder(v, codec, 0);
    if (!v->dec) {
        ovp_vdec_close(v);
        return NULL;
    }

    v->pkt = av_packet_alloc();
    v->frame = av_frame_alloc();
    v->sw_frame = av_frame_alloc();
    v->cached = av_frame_alloc();
    v->lookahead = av_frame_alloc();
    if (!v->pkt || !v->frame || !v->sw_frame || !v->cached || !v->lookahead) {
        ovp_vdec_close(v);
        return NULL;
    }

    // Square-pixel display raster: SAR resampling first, then rotation.
    // Angle is counter-clockwise from the display matrix, or the legacy
    // clockwise `rotate` tag. Only multiples of 90 degrees are supported.
    double ccw = 0.0;
    int have_rot = 0;
#if LIBAVCODEC_VERSION_MAJOR >= 61
    if (st->codecpar->coded_side_data) {
        for (int i = 0; i < st->codecpar->nb_coded_side_data; i++) {
            AVPacketSideData *sd = &st->codecpar->coded_side_data[i];
            if (sd->type == AV_PKT_DATA_DISPLAYMATRIX && sd->size >= 9 * (int)sizeof(int32_t)) {
                ccw = av_display_rotation_get((const int32_t *)sd->data);
                have_rot = 1;
                break;
            }
        }
    }
#else
    size_t matrix_size = 0;
    const uint8_t *matrix = av_stream_get_side_data(st, AV_PKT_DATA_DISPLAYMATRIX, &matrix_size);
    if (matrix && matrix_size >= 9*sizeof(int32_t)) {
        ccw = av_display_rotation_get((const int32_t *)matrix);
        have_rot = 1;
    }
#endif
    if (!have_rot) {
        AVDictionaryEntry *e = av_dict_get(st->metadata, "rotate", NULL, 0);
        if (!e) e = av_dict_get(st->metadata, "rotation", NULL, 0);
        if (e && e->value) { ccw = -strtod(e->value, NULL); have_rot = 1; }
    }
    int rotation = have_rot ? normalize_ccw_rotation(ccw) : 0;
    if (rotation < 0) {
        ovp_vdec_close(v);
        return NULL;
    }
    v->coded_w = v->dec->width;
    v->coded_h = v->dec->height;
    AVRational sar = av_guess_sample_aspect_ratio(v->fmt, st, NULL);
    int64_t dw = v->coded_w;
    if (sar.num > 0 && sar.den > 0 && sar.num != sar.den) {
        dw = (v->coded_w * (int64_t)sar.num + sar.den / 2) / sar.den;
        if (dw <= 0 || dw > 32768) {
            ovp_vdec_close(v);
            return NULL;
        }
    }
    v->pre_w = (int)dw;
    v->pre_h = v->coded_h;
    v->rotation_deg = rotation;
    if (rotation == 90 || rotation == 270) {
        v->info.width = v->pre_h;
        v->info.height = v->pre_w;
    } else {
        v->info.width = v->pre_w;
        v->info.height = v->pre_h;
    }
    if (v->info.width <= 0 || v->info.height <= 0 || v->info.width > 32768 || v->info.height > 32768) {
        ovp_vdec_close(v);
        return NULL;
    }
    v->needs_resample = (rotation != 0 || v->pre_w != v->coded_w);
    v->info.time_base_num = st->time_base.num;
    v->info.time_base_den = st->time_base.den;
    AVRational fr = st->avg_frame_rate.num > 0 ? st->avg_frame_rate : st->r_frame_rate;
    v->info.fps_num = fr.num > 0 ? fr.num : 24;
    v->info.fps_den = fr.den > 0 ? fr.den : 1;
    v->info.yuv_full_range = (v->dec->color_range == AVCOL_RANGE_JPEG) ? 1 : 0;
    v->info.color_trc = (int)v->dec->color_trc;
    if (codec->name) {
        strncpy(v->info.codec_name, codec->name, sizeof(v->info.codec_name) - 1);
    }

    if (info) *info = v->info;
    return v;
}

void ovp_vdec_close(OvpVideoDecoder *v) {
    if (!v) return;
    if (v->sws) sws_freeContext(v->sws);
    if (v->conv_buf) free(v->conv_buf);
    if (v->lookahead) av_frame_free(&v->lookahead);
    if (v->cached) av_frame_free(&v->cached);
    if (v->sw_frame) av_frame_free(&v->sw_frame);
    if (v->frame) av_frame_free(&v->frame);
    if (v->pkt) av_packet_free(&v->pkt);
    if (v->dec) avcodec_free_context(&v->dec);
    if (v->hw_device) av_buffer_unref(&v->hw_device);
    if (v->fmt) avformat_close_input(&v->fmt);
    free(v);
}

void ovp_vdec_get_info(OvpVideoDecoder *v, OvpDecoderInfo *info) {
    if (!v || !info) return;
    *info = v->info;
}

static int receive_next_frame(OvpVideoDecoder *v, AVFrame *dst) {
    while (1) {
        int r = avcodec_receive_frame(v->dec, dst);
        if (r == 0) {
            v->info.frames_decoded++;
            if (v->hw_device && dst->format == v->hw_format) {
                const char *name = av_hwdevice_get_type_name(v->hw_type);
                if (name) av_strlcpy(v->info.hardware_backend, name, sizeof(v->info.hardware_backend));
                v->info.hw_frames++;
                if (dst->flags & AV_FRAME_FLAG_CORRUPT) return AVERROR_INVALIDDATA;
            } else {
                v->info.hardware_backend[0] = 0;
                v->info.sw_frames++;
            }
            return 0;
        }
        if (r == AVERROR_EOF) return AVERROR_EOF;
        if (r != AVERROR(EAGAIN)) return r;

        while (1) {
            int pr = av_read_frame(v->fmt, v->pkt);
            if (pr < 0) {
                if (pr != AVERROR_EOF) return pr;
                int flush = avcodec_send_packet(v->dec, NULL);
                if (flush < 0) return flush;
                break;
            }
            if (v->pkt->stream_index == v->stream_idx) {
                int sent = avcodec_send_packet(v->dec, v->pkt);
                av_packet_unref(v->pkt);
                if (sent < 0) return sent;
                break;
            }
            av_packet_unref(v->pkt);
        }
    }
}

// Position v->cached to the last frame with pts <= target_pts (exact presentation lookup),
// preserving any lookahead frame whose pts > target_pts so sequential playback never skips a frame.
static int seek_and_decode_to(OvpVideoDecoder *v, int64_t target_pts) {
    int64_t max_linear_ticks = (v->info.time_base_num > 0)
        ? (int64_t)(2.0 * (double)v->info.time_base_den / (double)v->info.time_base_num)
        : 48000;

    if (!v->has_cached || target_pts < v->cached_pts || (target_pts - v->cached_pts) > max_linear_ticks) {
        if (av_seek_frame(v->fmt, v->stream_idx, target_pts, AVSEEK_FLAG_BACKWARD) < 0) {
            av_seek_frame(v->fmt, v->stream_idx, 0, AVSEEK_FLAG_BACKWARD);
        }
        avcodec_flush_buffers(v->dec);
        av_frame_unref(v->cached);
        av_frame_unref(v->lookahead);
        v->has_cached = 0;
        v->has_lookahead = 0;
    }

    // Fast path: cached frame already covers [cached_pts, lookahead_pts)
    if (v->has_cached && v->cached_pts <= target_pts &&
        v->has_lookahead && frame_pts(v->lookahead) > target_pts) {
        return 0;
    }
    if (v->has_cached && v->cached_pts == target_pts) {
        return 0;
    }

    AVFrame *best = av_frame_alloc();
    if (!best) return AVERROR(ENOMEM);
    int have_best = 0;
    if (v->has_cached && v->cached_pts <= target_pts) {
        av_frame_ref(best, v->cached);
        have_best = 1;
    }

    while (1) {
        av_frame_unref(v->frame);
        int r;
        if (v->has_lookahead) {
            av_frame_move_ref(v->frame, v->lookahead);
            v->has_lookahead = 0;
            r = 0;
        } else {
            r = receive_next_frame(v, v->frame);
        }
        if (r == AVERROR_EOF) {
            break;
        }
        if (r < 0) {
            av_frame_free(&best);
            return r;
        }
        int64_t pts = frame_pts(v->frame);
        if (pts <= target_pts) {
            av_frame_unref(best);
            av_frame_ref(best, v->frame);
            have_best = 1;
            if (pts == target_pts) {
                break;
            }
        } else {
            if (!have_best) {
                av_frame_ref(best, v->frame);
                have_best = 1;
            } else {
                // Keep this frame for the next sequential request!
                av_frame_unref(v->lookahead);
                av_frame_move_ref(v->lookahead, v->frame);
                v->has_lookahead = 1;
            }
            break;
        }
    }

    if (!have_best) {
        av_frame_free(&best);
        return -2;
    }
    av_frame_unref(v->cached);
    av_frame_move_ref(v->cached, best);
    av_frame_free(&best);
    v->has_cached = 1;
    v->cached_pts = frame_pts(v->cached);
    return 0;
}

// Keep the open demuxer and the original time base. A failed GPU must not
// advance the timeline or make later requests repeat a failing device setup.
static int retry_in_software(OvpVideoDecoder *v, int64_t target_pts) {
    const AVCodec *codec = v->dec->codec;
    AVCodecContext *sw = make_decoder(v, codec, 0);
    if (!sw) return AVERROR_EXTERNAL;
    av_frame_unref(v->frame);
    av_frame_unref(v->sw_frame);
    av_frame_unref(v->cached);
    av_frame_unref(v->lookahead);
    v->has_cached = v->has_lookahead = 0;
    avcodec_free_context(&v->dec);
    av_buffer_unref(&v->hw_device);
    v->dec = sw;
    v->info.hw_videotoolbox_enabled = 0;
    v->info.hardware_backend[0] = 0;
    v->info.software_retries++;
    return seek_and_decode_to(v, target_pts);
}

static int decode_at(OvpVideoDecoder *v, int64_t target_pts) {
    v->last_target = target_pts;
    int r = seek_and_decode_to(v, target_pts);
    return r < 0 && v->hw_device ? retry_in_software(v, target_pts) : r;
}

static int source_primaries(OvpVideoDecoder *v, const AVFrame *src) {
    return src->color_primaries == AVCOL_PRI_UNSPECIFIED ? v->dec->color_primaries : src->color_primaries;
}

#ifdef __APPLE__
static int requires_conversion(OvpVideoDecoder *v, const AVFrame *src) {
    int space = src->colorspace == AVCOL_SPC_UNSPECIFIED ? v->dec->colorspace : src->colorspace;
    int prim = source_primaries(v,src);
    return (space != AVCOL_SPC_BT709 && space != AVCOL_SPC_UNSPECIFIED) ||
           (prim != AVCOL_PRI_BT709 && prim != AVCOL_PRI_UNSPECIFIED) ||
           src->color_trc == AVCOL_TRC_LINEAR || src->color_trc == AVCOL_TRC_GAMMA22;
}
#endif

static int decode_raster(OvpVideoDecoder *v, AVFrame *src, uint8_t *out_rgba, int bpp) {
    enum AVPixelFormat dst_fmt = bpp == 8 ? AV_PIX_FMT_RGBA64LE : AV_PIX_FMT_RGBA;
    AVFrame *cpu = src;
    if (src->hw_frames_ctx) {
        av_frame_unref(v->sw_frame);
        if (av_hwframe_transfer_data(v->sw_frame, src, 0) < 0) return -3;
        v->info.hw_to_cpu_transfers++;
        cpu = v->sw_frame;
    }
    if (cpu->width != v->coded_w || cpu->height != v->coded_h) return -4;
    if (!v->needs_resample) {
        if (bpp == 4 && cpu->format == AV_PIX_FMT_RGBA) {
            for (int y = 0; y < cpu->height; y++) {
                memcpy(out_rgba + (size_t)y * (size_t)cpu->width * 4,
                       cpu->data[0] + (size_t)y * (size_t)cpu->linesize[0],
                       (size_t)cpu->width * 4);
            }
            return 0;
        }
        if (bpp == 4 && cpu->format == AV_PIX_FMT_RGB24) {
            for (int y = 0; y < cpu->height; y++) {
                const uint8_t *srow = cpu->data[0] + (size_t)y * (size_t)cpu->linesize[0];
                uint8_t *drow = out_rgba + (size_t)y * (size_t)cpu->width * 4;
                for (int x = 0; x < cpu->width; x++) {
                    drow[x * 4 + 0] = srow[x * 3 + 0];
                    drow[x * 4 + 1] = srow[x * 3 + 1];
                    drow[x * 4 + 2] = srow[x * 3 + 2];
                    drow[x * 4 + 3] = 255;
                }
            }
            return 0;
        }
        return scale_cpu_to(v, cpu, src, dst_fmt, out_rgba, v->info.width, v->info.height);
    }
    // Oriented / SAR-resampled raster: scale to the SAR size, then rotate.
    size_t need = (size_t)v->pre_w * (size_t)v->pre_h * (size_t)bpp;
    if (need > v->conv_cap) {
        uint8_t *nb = (uint8_t *)realloc(v->conv_buf, need);
        if (!nb) return -4;
        v->conv_buf = nb;
        v->conv_cap = need;
    }
    int r = scale_cpu_to(v, cpu, src, dst_fmt, v->conv_buf, v->pre_w, v->pre_h);
    if (r < 0) return r;
    rotate_rgba_into(v->conv_buf, v->pre_w, v->pre_h, bpp, v->rotation_deg, out_rgba);
    return 0;
}

// Convert RGB primaries in linear light after the range and YCbCr matrix.
// D65 RGB -> XYZ -> linear Rec.709, preserving unassociated alpha.
static int convert_frame_to_rgba(OvpVideoDecoder *v, AVFrame *src, uint8_t *out, int bpp) {
    int rc = decode_raster(v,src,out,bpp);
    if (rc < 0) return rc;
    const float identity[] = {1,0,0, 0,1,0, 0,0,1};
    const float smpte_c[] = {.939542f,.050181f,.010277f, .017772f,.965793f,.016435f, -.001622f,-.004371f,1.005993f};
    const float pal[] = {1.044043f,-.044043f,0, 0,1,0, 0,.011793f,.988207f};
    const float bt2020[] = {1.660491f,-.587641f,-.072850f, -.124550f,1.132900f,-.008350f, -.018151f,-.100579f,1.118730f};
    int prim=source_primaries(v,src);
    int trc=src->color_trc == AVCOL_TRC_UNSPECIFIED ? v->dec->color_trc : src->color_trc;
    const float *m=prim==AVCOL_PRI_BT2020 ? bt2020 : prim==AVCOL_PRI_BT470BG ? pal :
                  (prim==AVCOL_PRI_SMPTE170M || prim==AVCOL_PRI_SMPTE240M) ? smpte_c : identity;
    if (m==identity && trc!=AVCOL_TRC_LINEAR && trc!=AVCOL_TRC_GAMMA22) return 0;
    int srgb=trc==AVCOL_TRC_IEC61966_2_1;
    for (size_t i=0; i<(size_t)v->info.width*v->info.height; i++,out+=bpp) {
        uint16_t *words=(uint16_t *)out;
        float l[3];
        for (int c=0;c<3;c++) {
            float x=bpp==8 ? words[c]/65535.0f : out[c]/255.0f;
            l[c]=trc==AVCOL_TRC_LINEAR ? x : trc==AVCOL_TRC_GAMMA22 ? powf(x,2.2f) :
                srgb ? (x<=.04045f ? x/12.92f : powf((x+.055f)/1.055f,2.4f)) :
                (x<.081f ? x/4.5f : powf((x+.099f)/1.099f,1/.45f));
        }
        for (int c=0;c<3;c++) {
            float x=fminf(1,fmaxf(0,m[3*c]*l[0]+m[3*c+1]*l[1]+m[3*c+2]*l[2]));
            float e=srgb ? (x<=.0031308f ? 12.92f*x : 1.055f*powf(x,1/2.4f)-.055f) :
                           (x<.018f ? 4.5f*x : 1.099f*powf(x,.45f)-.099f);
            if (bpp==8) words[c]=(uint16_t)lrintf(65535*e);
            else out[c]=(uint8_t)lrintf(255*e);
        }
    }
    return 0;
}

static int copy_or_retry(OvpVideoDecoder *v, uint8_t *out, int bpp) {
    int r = convert_frame_to_rgba(v, v->cached, out, bpp);
    if (r >= 0 || !v->hw_device) return r;
    int64_t expected = v->cached_pts;
    r = retry_in_software(v, v->last_target);
    if (r < 0 || v->cached_pts != expected) return AVERROR_INVALIDDATA;
    return convert_frame_to_rgba(v, v->cached, out, bpp);
}

int ovp_vdec_decode_rgba_at_pts(OvpVideoDecoder *v, int64_t target_pts, uint8_t *out_rgba, int64_t *actual_pts_out) {
    if (!v || !out_rgba) return -1;
    double t0 = monotonic_ms();
    int r = decode_at(v, target_pts);
    if (r < 0) return r;
    r = copy_or_retry(v, out_rgba, 4);
    v->info.last_decode_ms = monotonic_ms() - t0;
    if (actual_pts_out) *actual_pts_out = v->cached_pts;
    return r;
}

int ovp_vdec_decode_hw_or_rgba_at_pts(
    OvpVideoDecoder *v,
    int64_t target_pts,
    void **out_cv_buf,
    int64_t *actual_pts_out
) {
    if (!v || !out_cv_buf) return -1;
    *out_cv_buf = NULL;
    double t0 = monotonic_ms();
    int r = decode_at(v, target_pts);
    if (r < 0) return r;
    if (actual_pts_out) *actual_pts_out = v->cached_pts;

#ifdef __APPLE__
    // Zero-copy only for the unmodified raster: rotated or SAR-resampled
    // frames fall through to the CPU convert path so the returned pixels
    // always match the reported display dimensions.
    if (!v->needs_resample && !requires_conversion(v, v->cached) && v->cached->format == AV_PIX_FMT_VIDEOTOOLBOX && v->cached->data[3] != NULL) {
        CVPixelBufferRef pb = (CVPixelBufferRef)v->cached->data[3];
        OSType fmt = CVPixelBufferGetPixelFormatType(pb);
        size_t planes = CVPixelBufferGetPlaneCount(pb);
        int metal_zero_copy_supported =
            (planes == 2 && (fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ||
                             fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
                             fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange ||
                             fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange)) ||
            (fmt == kCVPixelFormatType_32BGRA);
        if (metal_zero_copy_supported) {
            CVPixelBufferRetain(pb);
            *out_cv_buf = (void *)pb;
            v->info.last_decode_ms = monotonic_ms() - t0;
            return 0;
        }
    }
#endif
    v->info.last_decode_ms = monotonic_ms() - t0;
    // Surface descriptors themselves do not describe component precision.
    enum AVPixelFormat raster = v->cached->format;
    if (v->cached->hw_frames_ctx) {
        const AVHWFramesContext *frames = (const AVHWFramesContext *)v->cached->hw_frames_ctx->data;
        raster = frames->sw_format;
    }
    const AVPixFmtDescriptor *fmt_desc = av_pix_fmt_desc_get(raster);
    return !fmt_desc || fmt_desc->comp[0].depth > 8 || (fmt_desc->flags & AV_PIX_FMT_FLAG_HWACCEL) ? 8 : 4;
}

int ovp_vdec_copy_cached_rgba(OvpVideoDecoder *v, uint8_t *data, int bpp) {
    if (!v || !v->has_cached || !data || (bpp != 4 && bpp != 8)) return -1;
    return copy_or_retry(v, data, bpp);
}

void ovp_cv_release(void *cv_pixel_buffer) {
#ifdef __APPLE__
    if (cv_pixel_buffer) {
        CVPixelBufferRelease((CVPixelBufferRef)cv_pixel_buffer);
    }
#else
    (void)cv_pixel_buffer;
#endif
}

// Decoder fields may change while reading. Compare every frame with the
// immutable input configuration captured when the resampler was initialized.
typedef struct {
    AVChannelLayout layout;
    int format;
    int rate;
} AudioInput;

static int compatible_audio_frame(const AudioInput *input, const AVFrame *frame) {
    return frame->format == input->format && frame->sample_rate == input->rate &&
           av_channel_layout_compare(&frame->ch_layout, &input->layout) == 0;
}

int ovp_decode_audio_48k_planar(
    const char *path,
    int stream_index,
    float **out_left,
    float **out_right,
    int64_t *out_samples,
    int *out_was_mono
) {
    if (!path || !out_left || !out_right || !out_samples) return -1;
    *out_left = NULL;
    *out_right = NULL;
    *out_samples = 0;
    if (out_was_mono) *out_was_mono = 0;
    av_log_set_level(AV_LOG_ERROR);

    AVFormatContext *fmt = NULL;
    if (avformat_open_input(&fmt, path, NULL, NULL) < 0) return -2;
    if (avformat_find_stream_info(fmt, NULL) < 0) {
        avformat_close_input(&fmt);
        return -3;
    }
    int idx = stream_index;
    if (idx < 0 || idx >= (int)fmt->nb_streams ||
        fmt->streams[idx]->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) {
        idx = av_find_best_stream(fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    }
    if (idx < 0) {
        avformat_close_input(&fmt);
        return -4;
    }
    AVStream *st = fmt->streams[idx];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        avformat_close_input(&fmt);
        return -5;
    }
    AVCodecContext *dec = avcodec_alloc_context3(codec);
    avcodec_parameters_to_context(dec, st->codecpar);
    if (avcodec_open2(dec, codec, NULL) < 0) {
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -6;
    }
    if (out_was_mono) *out_was_mono = (dec->ch_layout.nb_channels == 1) ? 1 : 0;

    AVChannelLayout out_layout = AV_CHANNEL_LAYOUT_STEREO;
    AudioInput input = { .format = dec->sample_fmt, .rate = dec->sample_rate };
    SwrContext *swr = NULL;
    if (av_channel_layout_copy(&input.layout, &dec->ch_layout) < 0 ||
        swr_alloc_set_opts2(&swr, &out_layout, AV_SAMPLE_FMT_FLTP, 48000,
                            &dec->ch_layout, dec->sample_fmt, dec->sample_rate, 0, NULL) < 0 ||
        swr_init(swr) < 0) {
        if (swr) swr_free(&swr);
        av_channel_layout_uninit(&input.layout);
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -7;
    }

    size_t cap = 48000 * 4;
    size_t len = 0;
    float *buf_l = (float *)malloc(cap * sizeof(float));
    float *buf_r = (float *)malloc(cap * sizeof(float));
    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();

    int eof = 0;
    while (!eof) {
        int pr = av_read_frame(fmt, pkt);
        if (pr < 0) {
            avcodec_send_packet(dec, NULL);
            eof = 1;
        } else if (pkt->stream_index == idx) {
            avcodec_send_packet(dec, pkt);
            av_packet_unref(pkt);
        } else {
            av_packet_unref(pkt);
            continue;
        }
        while (avcodec_receive_frame(dec, frame) == 0) {
            if (!compatible_audio_frame(&input, frame)) {
                av_frame_free(&frame);
                av_packet_free(&pkt);
                swr_free(&swr);
                av_channel_layout_uninit(&input.layout);
                avcodec_free_context(&dec);
                avformat_close_input(&fmt);
                free(buf_l);
                free(buf_r);
                return -9;
            }
            int max_out = swr_get_out_samples(swr, frame->nb_samples) + 64;
            if (len + (size_t)max_out > cap) {
                while (len + (size_t)max_out > cap) cap *= 2;
                buf_l = (float *)realloc(buf_l, cap * sizeof(float));
                buf_r = (float *)realloc(buf_r, cap * sizeof(float));
            }
            uint8_t *dst[2] = { (uint8_t *)(buf_l + len), (uint8_t *)(buf_r + len) };
            int got = swr_convert(swr, dst, max_out, (const uint8_t **)frame->extended_data, frame->nb_samples);
            if (got > 0) len += (size_t)got;
            av_frame_unref(frame);
        }
    }
    // Drain resampler delay
    int rem = swr_get_out_samples(swr, 0) + 64;
    if (rem > 0) {
        if (len + (size_t)rem > cap) {
            cap = len + (size_t)rem;
            buf_l = (float *)realloc(buf_l, cap * sizeof(float));
            buf_r = (float *)realloc(buf_r, cap * sizeof(float));
        }
        uint8_t *dst[2] = { (uint8_t *)(buf_l + len), (uint8_t *)(buf_r + len) };
        int got = swr_convert(swr, dst, rem, NULL, 0);
        if (got > 0) len += (size_t)got;
    }

    av_frame_free(&frame);
    av_packet_free(&pkt);
    swr_free(&swr);
    av_channel_layout_uninit(&input.layout);
    avcodec_free_context(&dec);
    avformat_close_input(&fmt);

    *out_left = buf_l;
    *out_right = buf_r;
    *out_samples = (int64_t)len;
    return 0;
}

// A cursor belongs to one playback or export job. Preserve the decoder,
// fractional resampler phase and unconsumed packet tail across adjacent reads.
typedef struct {
    AVFormatContext *fmt;
    AVCodecContext *dec;
    AVPacket *packet;
    AVFrame *frame;
    SwrContext *swr;
    AudioInput input;
    int stream, need_anchor, eof;
    int64_t skip, origin;
    float *left, *right;
    int capacity, offset, count;
} AudioCursor;

void ovp_audio_cursor_close(AudioCursor *c) {
    if (!c) return;
    av_frame_free(&c->frame);
    av_packet_free(&c->packet);
    swr_free(&c->swr);
    av_channel_layout_uninit(&c->input.layout);
    avcodec_free_context(&c->dec);
    avformat_close_input(&c->fmt);
    free(c->left);
    free(c->right);
    free(c);
}

int ovp_audio_cursor_open(const char *path, int stream_index, int64_t start_sample,
                          AudioCursor **out, int *out_was_mono) {
    if (!path || !out || start_sample < 0) return -1;
    *out = NULL;
    av_log_set_level(AV_LOG_ERROR);

    AVFormatContext *fmt = NULL;
    if (avformat_open_input(&fmt, path, NULL, NULL) < 0) return -2;
    if (avformat_find_stream_info(fmt, NULL) < 0) {
        avformat_close_input(&fmt);
        return -3;
    }
    int idx = stream_index;
    if (idx < 0 || idx >= (int)fmt->nb_streams ||
        fmt->streams[idx]->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) {
        idx = av_find_best_stream(fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    }
    if (idx < 0) {
        avformat_close_input(&fmt);
        return -4;
    }
    const AVCodec *codec = avcodec_find_decoder(fmt->streams[idx]->codecpar->codec_id);
    if (!codec) {
        avformat_close_input(&fmt);
        return -5;
    }
    AVCodecContext *dec = avcodec_alloc_context3(codec);
    if (!dec || avcodec_parameters_to_context(dec, fmt->streams[idx]->codecpar) < 0) {
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -6;
    }
    if (avcodec_open2(dec, codec, NULL) < 0) {
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -6;
    }
    if (out_was_mono) *out_was_mono = (dec->ch_layout.nb_channels == 1) ? 1 : 0;

    AVChannelLayout out_layout = AV_CHANNEL_LAYOUT_STEREO;
    AudioInput input = { .format = dec->sample_fmt, .rate = dec->sample_rate };
    SwrContext *swr = NULL;
    if (av_channel_layout_copy(&input.layout, &dec->ch_layout) < 0 ||
        swr_alloc_set_opts2(&swr, &out_layout, AV_SAMPLE_FMT_FLTP, 48000,
                            &dec->ch_layout, dec->sample_fmt, dec->sample_rate, 0, NULL) < 0 ||
        swr_init(swr) < 0) {
        if (swr) swr_free(&swr);
        av_channel_layout_uninit(&input.layout);
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -7;
    }

    int64_t skip = start_sample;
    // Seek only when the stream has an exact sample clock. Keep decoder
    // preroll for interdependent frames and anchor on actual decoded PTS.
    AVStream *audio = fmt->streams[idx];
    const char *codec_name = avcodec_get_name(dec->codec_id);
    int need_anchor = 0;
    const int64_t origin = audio->start_time == AV_NOPTS_VALUE ? 0 : audio->start_time;
    if (start_sample > 0 && dec->sample_rate == 48000 &&
        audio->time_base.num == 1 && audio->time_base.den == 48000 &&
        strcmp(fmt->iformat->name, "wav") == 0 && strncmp(codec_name, "pcm_", 4) == 0 &&
        audio->duration > start_sample && av_seek_frame(fmt, idx, start_sample, AVSEEK_FLAG_BACKWARD) >= 0) {
        avcodec_flush_buffers(dec);
        skip = 0;
    } else if (start_sample > 96000 && audio->duration > start_sample &&
        dec->sample_rate == 48000 && audio->time_base.num == 1 && audio->time_base.den == 48000 &&
        // AAC perceptual noise substitution carries decoder state across frames.
        // Randomly landing inside it can have correct PTS but different samples.
        (dec->codec_id == AV_CODEC_ID_FLAC || dec->codec_id == AV_CODEC_ID_ALAC) &&
        origin >= 0 && origin <= INT64_MAX - start_sample &&
        av_seek_frame(fmt, idx, origin + start_sample - 96000, AVSEEK_FLAG_BACKWARD) >= 0) {
        avcodec_flush_buffers(dec);
        need_anchor = 1;
    }
    AudioCursor *cursor = calloc(1, sizeof(*cursor));
    if (!cursor) {
        swr_free(&swr);
        av_channel_layout_uninit(&input.layout);
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
        return -8;
    }
    *cursor = (AudioCursor){
        .fmt=fmt, .dec=dec, .swr=swr, .input=input, .stream=idx,
        .skip=skip, .need_anchor=need_anchor, .origin=origin,
        .packet=av_packet_alloc(), .frame=av_frame_alloc()
    };
    if (!cursor->packet || !cursor->frame) {
        ovp_audio_cursor_close(cursor);
        return -8;
    }
    *out = cursor;
    return 0;
}

// Receive before requesting another packet. An input packet can produce
// several decoded frames, even across a window boundary.
static int audio_cursor_fill(AudioCursor *c) {
    for (;;) {
        int rc = avcodec_receive_frame(c->dec, c->frame);
        if (rc == AVERROR(EAGAIN)) {
            if (c->eof) return -9;
            do {
                av_packet_unref(c->packet);
                rc = av_read_frame(c->fmt, c->packet);
            } while (rc >= 0 && c->packet->stream_index != c->stream);
            if (rc < 0 && rc != AVERROR_EOF) return -9;
            c->eof = rc < 0;
            rc = avcodec_send_packet(c->dec, c->eof ? NULL : c->packet);
            av_packet_unref(c->packet);
            if (rc < 0) return -9;
            continue;
        }
        int draining = rc == AVERROR_EOF;
        if (!draining && (rc < 0 || !compatible_audio_frame(&c->input, c->frame))) return -9;
        if (c->need_anchor) {
            int64_t first = c->frame->best_effort_timestamp;
            c->need_anchor = 0;
            if (draining || first == AV_NOPTS_VALUE || first < c->origin || first > c->origin + c->skip) {
                if (av_seek_frame(c->fmt, c->stream, c->origin, AVSEEK_FLAG_BACKWARD) < 0) return -9;
                avcodec_flush_buffers(c->dec);
                c->eof = 0;
                av_frame_unref(c->frame);
                continue;
            }
            c->skip -= first - c->origin;
        }
        int samples = draining ? 0 : c->frame->nb_samples;
        int cap = swr_get_out_samples(c->swr, samples);
        if (cap < 0 || cap > INT_MAX - 64) return -9;
        cap += 64;
        if (cap > c->capacity) {
            free(c->left);
            free(c->right);
            c->left = calloc((size_t)cap, sizeof(float));
            c->right = calloc((size_t)cap, sizeof(float));
            if (!c->left || !c->right) return -8;
            c->capacity = cap;
        }
        uint8_t *dst[2] = { (uint8_t *)c->left, (uint8_t *)c->right };
        int got = swr_convert(c->swr, dst, cap, draining ? NULL : (const uint8_t **)c->frame->extended_data, samples);
        av_frame_unref(c->frame);
        if (got < 0) return -9;
        if (!got && draining) return 0;
        c->offset = c->skip < got ? (int)c->skip : got;
        c->skip -= c->offset;
        c->count = got;
        if (c->offset < got) return 1;
    }
}

int64_t ovp_audio_cursor_read(AudioCursor *c, float *left, float *right, int64_t count) {
    if (!c || !left || !right || count < 0) return -1;
    int64_t written = 0;
    while (written < count) {
        if (c->offset == c->count) {
            int rc = audio_cursor_fill(c);
            if (rc < 0) return rc;
            if (rc == 0) break;
        }
        int take = c->count - c->offset;
        if (take > count - written) take = (int)(count - written);
        memcpy(left + written, c->left + c->offset, (size_t)take * sizeof(float));
        memcpy(right + written, c->right + c->offset, (size_t)take * sizeof(float));
        written += take;
        c->offset += take;
    }
    return written;
}

void ovp_free_audio_buf(float *buf) {
    free(buf);
}

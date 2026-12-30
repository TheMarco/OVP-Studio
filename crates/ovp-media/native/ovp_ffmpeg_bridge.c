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
#include <libavutil/mem.h>
#include <errno.h>
#include <stdio.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <sys/types.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

static double monotonic_ms(void) {
    return (double)av_gettime_relative() / 1000.0;
}

struct OvpVideoDecoder {
    AVFormatContext *fmt;
    AVIOContext *proxy_io;
    intptr_t proxy_handle;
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
    int flip_y;         // reflected source axis, before rotation
    int needs_resample; // orientation or non-square pixels: CPU convert, no zero-copy
    uint8_t *conv_buf;  // SAR-sized scratch before rotation
    size_t conv_cap;
    int stream_idx;

    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw_frame;
    AVFrame *cached;     // most recently returned frame (pts <= last target)
    AVFrame *lookahead;  // next frame already read from decoder (pts > last target)
    int started;
    int draining;
    int has_cached;
    int has_lookahead;
    int64_t origin_pts;
    int64_t cached_pts;
    int lut_trc, lut_ready;
    float to_linear[4097], from_linear[4097];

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
    } else {
        // Single-slice AVC/HEVC needs frame parallelism. Keep the pool
        // bounded even with many software decoders on a layered timeline.
        ctx->thread_count = FFMAX(ctx->width, ctx->height) >= 1280 ? 2 : 1;
        ctx->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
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
static void rotate_rgba_into(const uint8_t *src, int src_w, int src_h, int bpp, int deg_ccw, int flip_y, uint8_t *dst) {
    int dst_w = (deg_ccw == 90 || deg_ccw == 270) ? src_h : src_w;
    for (int y = 0; y < (deg_ccw == 90 || deg_ccw == 270 ? src_w : src_h); y++) {
        for (int x = 0; x < dst_w; x++) {
            int sx = x, sy = y;
            if (deg_ccw == 90) { sx = src_w - 1 - y; sy = x; }
            else if (deg_ccw == 270) { sx = y; sy = src_h - 1 - x; }
            else if (deg_ccw == 180) { sx = src_w - 1 - x; sy = src_h - 1 - y; }
            if (flip_y) sy = src_h - 1 - sy;
            size_t si = (size_t)sy * src_w + sx;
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

static int decode_at(OvpVideoDecoder *v, int64_t target_pts);
int64_t ovp_vdec_start_pts(const OvpVideoDecoder *v);

OvpVideoDecoder *ovp_vdec_open(const char *path, int stream_index, int try_hardware, OvpDecoderInfo *info) {
    return ovp_vdec_open_track(path, stream_index, NULL, -1, try_hardware, info);
}

// Use a seekable handle owned by VideoDecoder for the life of the proxy.
// A replacement can publish under the same name while readers finish safely.
static int proxy_read(void *opaque, uint8_t *dst, int size) {
    OvpVideoDecoder *v = opaque;
#ifdef _WIN32
    DWORD n = 0;
    if (!ReadFile((HANDLE)v->proxy_handle, dst, (DWORD)size, &n, NULL))
        return AVERROR(EIO);
#else
    ssize_t n;
    do { n = read((int)v->proxy_handle, dst, (size_t)size); } while (n < 0 && errno == EINTR);
    if (n < 0) return AVERROR(errno);
#endif
    return n == 0 ? AVERROR_EOF : (int)n;
}

static int64_t proxy_seek(void *opaque, int64_t offset, int whence) {
    OvpVideoDecoder *v = opaque;
    whence &= ~AVSEEK_FORCE;
#ifdef _WIN32
    HANDLE file = (HANDLE)v->proxy_handle;
    LARGE_INTEGER pos, delta;
    if (whence == AVSEEK_SIZE)
        return GetFileSizeEx(file, &pos) ? pos.QuadPart : AVERROR(EIO);
    DWORD method;
    switch (whence) {
        case SEEK_SET: method = FILE_BEGIN; break;
        case SEEK_CUR: method = FILE_CURRENT; break;
        case SEEK_END: method = FILE_END; break;
        default: return AVERROR(EINVAL);
    }
    delta.QuadPart = offset;
    return SetFilePointerEx(file, delta, &pos, method) ? pos.QuadPart : AVERROR(EIO);
#else
    int fd = (int)v->proxy_handle;
    if (whence == AVSEEK_SIZE) {
        struct stat st;
        return fstat(fd, &st) == 0 ? st.st_size : AVERROR(errno);
    }
    off_t pos = lseek(fd, offset, whence);
    return pos < 0 ? AVERROR(errno) : pos;
#endif
}

static int attach_proxy_io(OvpVideoDecoder *v, intptr_t handle) {
    if (handle == -1) return -1;
    v->proxy_handle = handle;
    const int buffer_size = 64 * 1024;
    uint8_t *buffer = av_malloc(buffer_size);
    if (!buffer) return -1;
    v->proxy_io = avio_alloc_context(buffer, buffer_size, 0, v, proxy_read, NULL, proxy_seek);
    if (!v->proxy_io) {
        av_free(buffer);
        return -1;
    }
    v->fmt = avformat_alloc_context();
    if (!v->fmt) return -1;
    v->fmt->pb = v->proxy_io;
    v->fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
    return 0;
}

OvpVideoDecoder *ovp_vdec_open_track(const char *path, int stream_index, const char *proxy_track, intptr_t proxy_handle, int try_hardware, OvpDecoderInfo *info) {
    if (!path) return NULL;
    av_log_set_level(AV_LOG_ERROR);

    OvpVideoDecoder *v = (OvpVideoDecoder *)calloc(1, sizeof(OvpVideoDecoder));
    if (!v) return NULL;

    if ((proxy_track && attach_proxy_io(v, proxy_handle) < 0) ||
        avformat_open_input(&v->fmt, path, NULL, NULL) < 0) {
        ovp_vdec_close(v);
        return NULL;
    }
    if (avformat_find_stream_info(v->fmt, NULL) < 0) {
        ovp_vdec_close(v);
        return NULL;
    }

    int idx = stream_index;
    if (proxy_track) {
        // A proxy may omit audio, cover art or other streams. Never pick a
        // different camera just because it is the default video track.
        idx = -1;
        for (unsigned i = 0; i < v->fmt->nb_streams; i++) {
            AVStream *track = v->fmt->streams[i];
            AVDictionaryEntry *tag = av_dict_get(track->metadata, "handler_name", NULL, 0);
            if (track->codecpar->codec_id == AV_CODEC_ID_PRORES && tag && !strcmp(tag->value, proxy_track)) {
                idx = (int)i;
                break;
            }
        }
    } else if (idx < 0 || idx >= (int)v->fmt->nb_streams ||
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
    const int32_t *display = NULL;
#if LIBAVCODEC_VERSION_MAJOR >= 61
    if (st->codecpar->coded_side_data) {
        for (int i = 0; i < st->codecpar->nb_coded_side_data; i++) {
            AVPacketSideData *sd = &st->codecpar->coded_side_data[i];
            if (sd->type == AV_PKT_DATA_DISPLAYMATRIX && sd->size >= 9 * (int)sizeof(int32_t)) {
                display = (const int32_t *)sd->data;
                break;
            }
        }
    }
#else
    size_t matrix_size = 0;
    const uint8_t *matrix = av_stream_get_side_data(st, AV_PKT_DATA_DISPLAYMATRIX, &matrix_size);
    if (matrix && matrix_size >= 9*sizeof(int32_t)) {
        display = (const int32_t *)matrix;
    }
#endif
    v->info.time_base_num = st->time_base.num;
    v->info.time_base_den = st->time_base.den;
    v->origin_pts = st->start_time == AV_NOPTS_VALUE ? 0 : st->start_time;
    // For short reordered Matroska video, stream discovery can substitute
    // the audio start and container duration. Cache the first actual picture
    // in that case, so relative seeks agree with the importer's packet walk.
    const int probe_origin = st->duration != AV_NOPTS_VALUE &&
                             av_match_name("matroska", v->fmt->iformat->name);
    // JPEG EXIF and some other still formats deliver orientation on the
    // decoded image, not the stream. Cache that first image before publishing
    // dimensions to the caller. Do not pre-decode ordinary video or apply
    // both a container and a frame transform.
    const int probe_orientation = !display && av_match_name(v->fmt->iformat->name,
                    "image2,image2pipe,jpeg_pipe,tiff_pipe,png_pipe,webp_pipe,mjpeg");
    if (probe_origin || probe_orientation) {
        if (v->dec->width <= 0 || v->dec->height <= 0 ||
            v->dec->width > 32768 || v->dec->height > 32768 ||
            decode_at(v, probe_origin ? INT64_MIN : v->origin_pts) < 0) {
            ovp_vdec_close(v);
            return NULL;
        }
        if (probe_origin) v->origin_pts = v->cached_pts;
    }
    if (probe_orientation) {
        const AVFrameSideData *side = av_frame_get_side_data(v->cached, AV_FRAME_DATA_DISPLAYMATRIX);
        if (side && side->size >= 9 * sizeof(int32_t))
            display = (const int32_t *)side->data;
    }
    if (display) {
        // The angle describes the display direction of the source X axis.
        // For a negative determinant its Y axis points the opposite way
        // from a pure rotation. Mirror that axis before turning the frame.
        ccw = av_display_rotation_get(display);
        v->flip_y = (int64_t)display[0] * display[4] < (int64_t)display[1] * display[3];
    } else {
        AVDictionaryEntry *e = av_dict_get(st->metadata, "rotate", NULL, 0);
        if (!e) e = av_dict_get(st->metadata, "rotation", NULL, 0);
        if (e && e->value) ccw = -strtod(e->value, NULL);
    }
    int rotation = normalize_ccw_rotation(ccw);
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
    v->needs_resample = (rotation != 0 || v->flip_y || v->pre_w != v->coded_w);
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
    if (v->proxy_io) {
        // The demuxer can replace the buffer initially passed to avio_alloc_context.
        av_freep(&v->proxy_io->buffer);
        avio_context_free(&v->proxy_io);
    }
    free(v);
}

void ovp_vdec_orientation(const OvpVideoDecoder *v, int *rotation, int *flip_y) {
    *rotation = v->rotation_deg;
    *flip_y = v->flip_y;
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
                v->draining = 1;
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
int64_t ovp_vdec_start_pts(const OvpVideoDecoder *v) {
    return v->origin_pts;
}

static int seek_and_decode_to(OvpVideoDecoder *v, int64_t target_pts) {
    int64_t max_linear_ticks = (v->info.time_base_num > 0)
        ? (int64_t)(2.0 * (double)v->info.time_base_den / (double)v->info.time_base_num)
        : 48000;

    const int64_t origin = ovp_vdec_start_pts(v);
    const int transport = !strcmp(v->fmt->iformat->name, "mpegts");
    const int64_t distance = av_sat_sub64(target_pts, origin);
    int from_start = distance <= max_linear_ticks;
    int64_t preroll = transport ? max_linear_ticks : 0;
    int retries = 0;
    int reposition = !v->has_cached || target_pts < v->cached_pts ||
                     av_sat_sub64(target_pts, v->cached_pts) > max_linear_ticks;
restart:
    if (reposition) {
        if (v->started || !from_start) {
            int64_t at = av_sat_sub64(target_pts, preroll);
            if (!from_start && av_seek_frame(v->fmt, v->stream_idx, at, AVSEEK_FLAG_BACKWARD) < 0)
                from_start = 1;
            if (from_start) {
                int rc = transport ? av_seek_frame(v->fmt, -1, 0, AVSEEK_FLAG_BYTE)
                                   : av_seek_frame(v->fmt, v->stream_idx, origin, AVSEEK_FLAG_BACKWARD);
                if (rc < 0) return rc;
            }
        }
        v->started = 1;
        if (v->draining) {
            // HEVC can still have delayed pictures queued after the null
            // packet. Finish that drain before a rewind so the old last
            // frame cannot become the first picture at the new position.
            while (avcodec_receive_frame(v->dec, v->frame) == 0) {
                av_frame_unref(v->frame);
            }
            v->draining = 0;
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
            if (!have_best && from_start) {
                // Only a proven first picture may cover a pre-roll request.
                av_frame_move_ref(best, v->frame);
                have_best = 1;
            } else if (have_best) {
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
        if (!from_start) {
            // TS seeks can land past the preceding keyframe. Try 4, 8,
            // 16 and 32 seconds of preroll before a last-resort rewind.
            // Each retry has to find a frame at or before the target.
            reposition = 1;
            preroll = av_sat_add64(preroll, preroll);
            from_start = !transport || preroll >= distance || ++retries > 4;
            goto restart;
        }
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
    v->draining = 0;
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
    rotate_rgba_into(v->conv_buf, v->pre_w, v->pre_h, bpp, v->rotation_deg, v->flip_y, out_rgba);
    return 0;
}

static inline float lookup_transfer(const float *table, float x) {
    float t = x * 4096.0f;
    int lo = (int)t;
    if (lo >= 4096) return table[4096];
    return table[lo] + (t-lo) * (table[lo+1]-table[lo]);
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
    if (!v->lut_ready || v->lut_trc != trc) {
        for (int i=0; i<=4096; ++i) {
            float x=(float)i/4096;
            v->to_linear[i]=trc==AVCOL_TRC_LINEAR ? x : trc==AVCOL_TRC_GAMMA22 ? powf(x,2.2f) :
                srgb ? (x<=.04045f ? x/12.92f : powf((x+.055f)/1.055f,2.4f)) :
                (x<.081f ? x/4.5f : powf((x+.099f)/1.099f,1/.45f));
            v->from_linear[i]=srgb ? (x<=.0031308f ? 12.92f*x : 1.055f*powf(x,1/2.4f)-.055f) :
                           (x<.018f ? 4.5f*x : 1.099f*powf(x,.45f)-.099f);
        }
        v->lut_ready = 1;
        v->lut_trc = trc;
    }
    for (size_t i=0; i<(size_t)v->info.width*v->info.height; i++,out+=bpp) {
        uint16_t *words=(uint16_t *)out;
        float l[3];
        for (int c=0;c<3;c++) {
            float x=bpp==8 ? words[c]/65535.0f : out[c]/255.0f;
            l[c] = lookup_transfer(v->to_linear, x);
        }
        for (int c=0;c<3;c++) {
            float x=fminf(1,fmaxf(0,m[3*c]*l[0]+m[3*c+1]*l[1]+m[3*c+2]*l[2]));
            float e=lookup_transfer(v->from_linear, x);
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

// A cursor belongs to one playback or export job. Preserve the decoder,
// fractional resampler phase and unconsumed packet tail across adjacent reads.
typedef struct {
    AVFormatContext *fmt;
    AVCodecContext *dec;
    AVPacket *packet;
    AVFrame *frame;
    SwrContext *swr;
    AudioInput input;
    int stream, need_anchor, eof, bad_packets;
    int64_t skip, origin, segment_end, position;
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
                          int realtime, AudioCursor **out, int *out_was_mono) {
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
    // AAC perceptual noise substitution has decoder-local state. Use
    // identical seek anchors for full decodes and arbitrary offline windows.
    // Only indexed MOV/MP4 streams with an exact sample clock qualify.
    const int64_t segment = 30 * 48000;
    int indexed_aac = dec->codec_id == AV_CODEC_ID_AAC &&
        !strncmp(fmt->iformat->name, "mov,", 4) && audio->time_base.num == 1 &&
        audio->time_base.den == dec->sample_rate && fmt->pb && (fmt->pb->seekable & AVIO_SEEKABLE_NORMAL);
    int64_t anchor = indexed_aac && !realtime ? start_sample - start_sample % segment : start_sample;
    if (start_sample > 0 && dec->sample_rate == 48000 &&
        audio->time_base.num == 1 && audio->time_base.den == 48000 &&
        strcmp(fmt->iformat->name, "wav") == 0 && strncmp(codec_name, "pcm_", 4) == 0 &&
        audio->duration > start_sample && av_seek_frame(fmt, idx, start_sample, AVSEEK_FLAG_BACKWARD) >= 0) {
        avcodec_flush_buffers(dec);
        skip = 0;
    } else if (anchor > 96000 && audio->time_base.num > 0 && audio->time_base.den > 0 &&
               (int64_t)audio->time_base.num * dec->sample_rate <= audio->time_base.den &&
               (dec->codec_id == AV_CODEC_ID_FLAC || dec->codec_id == AV_CODEC_ID_ALAC ||
                dec->codec_id == AV_CODEC_ID_MP3 || dec->codec_id == AV_CODEC_ID_OPUS ||
                indexed_aac || (realtime && dec->codec_id == AV_CODEC_ID_AAC))) {
        int64_t target = av_rescale_q(anchor - 96000, (AVRational){1,48000}, audio->time_base);
        if (target > 0 && origin <= INT64_MAX - target &&
            av_seek_frame(fmt, idx, origin + target, AVSEEK_FLAG_BACKWARD) >= 0) {
            avcodec_flush_buffers(dec);
            need_anchor = 1;
        }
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
        .skip=skip, .need_anchor=need_anchor, .origin=origin, .position=start_sample,
        .segment_end=indexed_aac && !realtime && anchor < INT64_MAX - segment ? anchor + segment : 0,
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
            if (rc == AVERROR_INVALIDDATA && ++c->bad_packets <= 8) continue;
            if (rc < 0 && rc != AVERROR_EOF) return -9;
            c->eof = rc < 0;
            rc = avcodec_send_packet(c->dec, c->eof ? NULL : c->packet);
            av_packet_unref(c->packet);
            if (rc == AVERROR_INVALIDDATA && ++c->bad_packets <= 8) continue;
            if (rc < 0) return -9;
            continue;
        }
        int draining = rc == AVERROR_EOF;
        if (rc == AVERROR_INVALIDDATA && ++c->bad_packets <= 8) continue;
        if (!draining && rc < 0) return -9;
        if (!draining) c->bad_packets = 0;
        if (c->need_anchor) {
            int64_t first = c->frame->best_effort_timestamp;
            c->need_anchor = 0;
            int64_t delta = av_sat_sub64(first, c->origin);
            int64_t position = av_rescale_q(delta, c->fmt->streams[c->stream]->time_base, (AVRational){1,48000});
            // An Ogg Opus seek can land on the first packet at -pre_skip.
            // The decoder already trimmed its padding, so normalize the
            // timestamp before deciding whether this anchor is usable.
            if (c->dec->codec_id == AV_CODEC_ID_OPUS && c->dec->initial_padding > 0 &&
                !strcmp(c->fmt->iformat->name, "ogg")) {
                position = av_sat_add64(position, c->dec->initial_padding);
            }
            if (draining || first == AV_NOPTS_VALUE || position < 0 || position > c->skip) {
                if (av_seek_frame(c->fmt, c->stream, c->origin, AVSEEK_FLAG_BACKWARD) < 0) return -9;
                avcodec_flush_buffers(c->dec);
                c->eof = 0;
                av_frame_unref(c->frame);
                continue;
            }
            // Preserve the full-decode resampler phase. Start on an
            // integral output sample and prime the missing fraction of an
            // input cycle with silence. The preroll discards filter startup.
            int rate = c->frame->sample_rate;
            if (rate > 0 && rate != 48000) {
                int64_t input = av_rescale_q(delta, c->fmt->streams[c->stream]->time_base,
                                             (AVRational){1, rate});
                if (input < 0) return -9;
                int prefix = (int)(input % (rate / av_gcd(rate, 48000)));
                if (prefix && swr_inject_silence(c->swr, prefix) < 0) return -9;
                position = av_rescale(input - prefix, 48000, rate);
            }
            c->skip -= position;
        }
        int pending = 0;
        if (!draining && !compatible_audio_frame(&c->input, c->frame)) {
            // Drain with the previous input layout before touching new planes.
            AVFrame *f = c->frame;
            if (f->sample_rate <= 0 || !av_channel_layout_check(&f->ch_layout) ||
                !av_get_bytes_per_sample(f->format)) return -9;
            int room = swr_get_out_samples(c->swr, 0);
            if (room < 0 || room > c->capacity) {
                if (c->capacity || swr_get_delay(c->swr, 48000)) return -9;
                room = 0;
            }
            if (room) {
                uint8_t *tail[2] = {(uint8_t *)c->left, (uint8_t *)c->right};
                pending = swr_convert(c->swr, tail, room, NULL, 0);
                if (pending < 0) return -9;
            }
            swr_free(&c->swr);
            av_channel_layout_uninit(&c->input.layout);
            c->input.rate = f->sample_rate;
            c->input.format = f->format;
            AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
            if (av_channel_layout_copy(&c->input.layout, &f->ch_layout) < 0 ||
                swr_alloc_set_opts2(&c->swr, &stereo, AV_SAMPLE_FMT_FLTP, 48000,
                                    &f->ch_layout, f->format, f->sample_rate, 0, NULL) < 0 ||
                swr_init(c->swr) < 0) return -9;
        }
        int samples = draining ? 0 : c->frame->nb_samples;
        int cap = swr_get_out_samples(c->swr, samples);
        if (cap < 0 || cap > INT_MAX - 64 - pending) return -9;
        cap += 64 + pending;
        if (cap > c->capacity) {
            if ((size_t)cap > SIZE_MAX / sizeof(float)) return -8;
            float *left = realloc(c->left, (size_t)cap * sizeof(float));
            if (!left) return -8;
            c->left = left;
            float *right = realloc(c->right, (size_t)cap * sizeof(float));
            if (!right) return -8;
            c->right = right;
            c->capacity = cap;
        }
        uint8_t *dst[2] = { (uint8_t *)(c->left + pending), (uint8_t *)(c->right + pending) };
        int got = swr_convert(c->swr, dst, cap - pending, draining ? NULL : (const uint8_t **)c->frame->extended_data, samples);
        if (got >= 0) got += pending;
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
        if (c->segment_end && c->position == c->segment_end) {
            AudioCursor *next = NULL;
            int rc = ovp_audio_cursor_open(c->fmt->url, c->stream, c->position, 0, &next, NULL);
            if (rc < 0) return rc;
            AudioCursor old = *c;
            *c = *next;
            *next = old;
            ovp_audio_cursor_close(next);
        }
        if (c->offset == c->count) {
            int rc = audio_cursor_fill(c);
            if (rc < 0) return rc;
            if (rc == 0) break;
        }
        int take = c->count - c->offset;
        if (take > count - written) take = (int)(count - written);
        if (c->segment_end) {
            if (take > c->segment_end - c->position) take = (int)(c->segment_end - c->position);
            c->position += take;
        }
        memcpy(left + written, c->left + c->offset, (size_t)take * sizeof(float));
        memcpy(right + written, c->right + c->offset, (size_t)take * sizeof(float));
        written += take;
        c->offset += take;
    }
    return written;
}

// Full decode and streaming share the same packet, format and tail handling.
int ovp_decode_audio_48k_planar(const char *path, int stream, float **left,
                               float **right, int64_t *length, int *mono) {
    if (!left || !right || !length) return -1;
    *left = *right = NULL;
    *length = 0;
    AudioCursor *c = NULL;
    int rc = ovp_audio_cursor_open(path, stream, 0, 0, &c, mono);
    if (rc < 0) return rc;
    size_t used = 0, cap = 0;
    for (;;) {
        if (cap == used) {
            if (cap > SIZE_MAX / sizeof(float) / 2) { rc = -8; break; }
            cap = cap ? cap * 2 : 65536;
            float *l = realloc(*left, cap * sizeof(float));
            if (!l) { rc = -8; break; }
            *left = l;
            float *r = realloc(*right, cap * sizeof(float));
            if (!r) { rc = -8; break; }
            *right = r;
        }
        int64_t n = ovp_audio_cursor_read(c, *left + used, *right + used, cap - used);
        if (n < 0) { rc = (int)n; break; }
        used += n;
        if (used < cap) break;
    }
    ovp_audio_cursor_close(c);
    if (rc < 0) {
        free(*left); free(*right);
        *left = *right = NULL;
    } else *length = (int64_t)used;
    return rc;
}

void ovp_free_audio_buf(float *buf) {
    free(buf);
}

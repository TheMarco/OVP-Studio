#ifndef OVP_FFMPEG_BRIDGE_H
#define OVP_FFMPEG_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

typedef struct OvpVideoDecoder OvpVideoDecoder;

typedef struct {
    int width;
    int height;
    int time_base_num;
    int time_base_den;
    int fps_num;
    int fps_den;
    int hw_videotoolbox_enabled;
    int yuv_full_range;
    int color_trc;
    char codec_name[64];
    uint64_t frames_decoded;
    uint64_t hw_frames;
    uint64_t sw_frames;
    uint64_t hw_to_cpu_transfers;
    double last_decode_ms;
    char hardware_backend[24]; // set only after a hardware frame was received
    uint64_t software_retries;
} OvpDecoderInfo;

OvpVideoDecoder *ovp_vdec_open(const char *path, int stream_index, int try_hardware, OvpDecoderInfo *info);
OvpVideoDecoder *ovp_vdec_open_track(const char *path, int stream_index, const char *proxy_track, intptr_t proxy_handle, int try_hardware, OvpDecoderInfo *info);
void ovp_vdec_close(OvpVideoDecoder *dec);
void ovp_vdec_get_info(OvpVideoDecoder *dec, OvpDecoderInfo *info);
void ovp_vdec_orientation(const OvpVideoDecoder *v, int *rotation, int *flip_y);

// Decode the exact frame covering `target_pts` (last frame with pts <= target_pts).
// Writes straight RGBA8 into `out_rgba` (must hold width * height * 4 bytes).
int ovp_vdec_decode_rgba_at_pts(
    OvpVideoDecoder *dec,
    int64_t target_pts,
    uint8_t *out_rgba,
    int64_t *actual_pts_out
);

// Decode the exact frame covering `target_pts` and return a RETAINED CVPixelBufferRef
// when VideoToolbox hardware decode is active (caller releases via ovp_cv_release).
// Returns 0 for CVPixelBuffer, or 4/8 bytes per pixel for software readback.
int ovp_vdec_decode_hw_or_rgba_at_pts(
    OvpVideoDecoder *dec,
    int64_t target_pts,
    void **out_cv_buf,
    int64_t *actual_pts_out
);

int ovp_vdec_copy_cached_rgba(OvpVideoDecoder *v, uint8_t *data, int bpp);
void ovp_cv_release(void *cv_pixel_buffer);

// Decode an entire audio stream into exact 48 kHz planar f32 stereo buffers.
// Caller frees *out_left and *out_right via ovp_free_audio_buf.
int ovp_decode_audio_48k_planar(
    const char *path,
    int stream_index,
    float **out_left,
    float **out_right,
    int64_t *out_samples,
    int *out_was_mono
);

void ovp_free_audio_buf(float *buf);

#endif

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/channel_layout.h>
#include <libavutil/display.h>
#include <libavutil/error.h>
#include <libavutil/imgutils.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libavutil/rational.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

#include <math.h>
#include <pthread.h>
#include <unistd.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define RC_MEM_AVIO_BUF_SIZE 65536
#define RC_TIMEBASE_100NS ((AVRational){1, 10000000})

static pthread_once_t rc_ffmpeg_once = PTHREAD_ONCE_INIT;

static void rc_ffmpeg_init_once(void) {
    av_log_set_level(AV_LOG_QUIET);
}

static void rc_set_err(char *err_buf, size_t err_len, const char *msg) {
    if (!err_buf || err_len == 0) {
        return;
    }
    if (!msg) {
        err_buf[0] = '\0';
        return;
    }
    snprintf(err_buf, err_len, "%s", msg);
}

static void rc_set_av_err(char *err_buf, size_t err_len, const char *prefix, int errnum) {
    if (!err_buf || err_len == 0) {
        return;
    }
    char avbuf[AV_ERROR_MAX_STRING_SIZE];
    av_strerror(errnum, avbuf, sizeof(avbuf));
    if (prefix && prefix[0] != '\0') {
        snprintf(err_buf, err_len, "%s: %s", prefix, avbuf);
    } else {
        snprintf(err_buf, err_len, "%s", avbuf);
    }
}

typedef struct {
    const uint8_t *data;
    size_t len;
    size_t pos;
} RcMemReader;

static int rc_mem_read(void *opaque, uint8_t *buf, int buf_size) {
    RcMemReader *r = (RcMemReader *)opaque;
    if (!r || buf_size <= 0) {
        return AVERROR(EINVAL);
    }
    if (r->pos >= r->len) {
        return AVERROR_EOF;
    }
    size_t avail = r->len - r->pos;
    size_t n = (size_t)buf_size < avail ? (size_t)buf_size : avail;
    memcpy(buf, r->data + r->pos, n);
    r->pos += n;
    return (int)n;
}

static int64_t rc_mem_seek(void *opaque, int64_t offset, int whence) {
    RcMemReader *r = (RcMemReader *)opaque;
    if (!r) {
        return AVERROR(EINVAL);
    }
    int base_whence = whence & ~AVSEEK_FORCE;
    if (base_whence == AVSEEK_SIZE) {
        return (int64_t)r->len;
    }
    int64_t base = 0;
    if (base_whence == SEEK_SET) {
        base = 0;
    } else if (base_whence == SEEK_CUR) {
        base = (int64_t)r->pos;
    } else if (base_whence == SEEK_END) {
        base = (int64_t)r->len;
    } else {
        return AVERROR(EINVAL);
    }
    if ((offset > 0 && base > INT64_MAX - offset) ||
        (offset < 0 && base < -offset)) {
        return AVERROR(EINVAL);
    }
    int64_t next = base + offset;
    if (next < 0 || (uint64_t)next > (uint64_t)r->len) {
        return AVERROR(EINVAL);
    }
    r->pos = (size_t)next;
    return next;
}

static int rc_is_http_url(const char *url) {
    return url && (strncmp(url, "http://", 7) == 0 || strncmp(url, "https://", 8) == 0);
}

static int rc_open_format(
    const char *url,
    const uint8_t *bytes,
    size_t bytes_len,
    AVFormatContext **out_fmt,
    AVIOContext **out_avio,
    RcMemReader **out_mem,
    char *err_buf,
    size_t err_len
) {
    pthread_once(&rc_ffmpeg_once, rc_ffmpeg_init_once);

    *out_fmt = NULL;
    *out_avio = NULL;
    *out_mem = NULL;

    AVFormatContext *fmt = avformat_alloc_context();
    if (!fmt) {
        rc_set_err(err_buf, err_len, "out of memory allocating format context");
        return AVERROR(ENOMEM);
    }

    AVDictionary *opts = NULL;
    int ret = 0;

    if (url) {
        if (rc_is_http_url(url)) {
            av_dict_set(&opts, "reconnect", "1", 0);
            av_dict_set(&opts, "reconnect_streamed", "1", 0);
            av_dict_set(&opts, "reconnect_delay_max", "5", 0);
            av_dict_set(&opts, "rw_timeout", "15000000", 0);
            /* Large uploads (hundreds of MB): a 1 MiB AVIO buffer cuts the
               number of HTTP round trips on the sequential read far below
               the protocol default, and probing stops after ~1 MiB / 1 s of
               media instead of reading seconds of a high-bitrate file just
               to find its streams (the moov is found by seeking either way). */
            av_dict_set(&opts, "buffer_size", "1048576", 0);
            av_dict_set(&opts, "probesize", "1048576", 0);
            av_dict_set(&opts, "analyzeduration", "1000000", 0);
        }
        ret = avformat_open_input(&fmt, url, NULL, &opts);
        av_dict_free(&opts);
        if (ret < 0) {
            avformat_free_context(fmt);
            rc_set_av_err(err_buf, err_len, "could not open media", ret);
            return ret;
        }
    } else if (bytes && bytes_len > 0) {
        RcMemReader *mem = (RcMemReader *)calloc(1, sizeof(RcMemReader));
        uint8_t *io_buf = (uint8_t *)av_malloc(RC_MEM_AVIO_BUF_SIZE);
        if (!mem || !io_buf) {
            free(mem);
            av_free(io_buf);
            avformat_free_context(fmt);
            rc_set_err(err_buf, err_len, "out of memory allocating memory reader");
            return AVERROR(ENOMEM);
        }
        mem->data = bytes;
        mem->len = bytes_len;
        mem->pos = 0;

        AVIOContext *avio = avio_alloc_context(
            io_buf,
            RC_MEM_AVIO_BUF_SIZE,
            0,
            mem,
            rc_mem_read,
            NULL,
            rc_mem_seek
        );
        if (!avio) {
            free(mem);
            av_free(io_buf);
            avformat_free_context(fmt);
            rc_set_err(err_buf, err_len, "could not allocate AVIO context");
            return AVERROR(ENOMEM);
        }
        fmt->pb = avio;
        fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
        ret = avformat_open_input(&fmt, NULL, NULL, NULL);
        if (ret < 0) {
            /* avformat_open_input frees fmt on failure but not custom avio. */
            if (avio->buffer) {
                av_freep(&avio->buffer);
            }
            avio_context_free(&avio);
            free(mem);
            rc_set_av_err(err_buf, err_len, "could not open video bytes", ret);
            return ret;
        }
        *out_avio = avio;
        *out_mem = mem;
    } else {
        avformat_free_context(fmt);
        rc_set_err(err_buf, err_len, "empty media source");
        return AVERROR(EINVAL);
    }

    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        avformat_close_input(&fmt);
        if (*out_avio) {
            if ((*out_avio)->buffer) {
                av_freep(&(*out_avio)->buffer);
            }
            avio_context_free(out_avio);
        }
        free(*out_mem);
        *out_mem = NULL;
        rc_set_av_err(err_buf, err_len, "could not inspect media streams", ret);
        return ret;
    }

    *out_fmt = fmt;
    return 0;
}

static void rc_close_format(AVFormatContext **fmt, AVIOContext **avio, RcMemReader **mem) {
    if (fmt && *fmt) {
        avformat_close_input(fmt);
    }
    if (avio && *avio) {
        if ((*avio)->buffer) {
            av_freep(&(*avio)->buffer);
        }
        avio_context_free(avio);
    }
    if (mem && *mem) {
        free(*mem);
        *mem = NULL;
    }
}

static int rc_stream_rotation_ccw(const AVStream *st) {
    const uint8_t *sd = NULL;
#if LIBAVFORMAT_VERSION_INT >= AV_VERSION_INT(60, 15, 100)
    const AVPacketSideData *psd = av_packet_side_data_get(
        st->codecpar->coded_side_data,
        st->codecpar->nb_coded_side_data,
        AV_PKT_DATA_DISPLAYMATRIX
    );
    if (psd && psd->size >= 9 * sizeof(int32_t)) {
        sd = psd->data;
    }
#else
    sd = av_stream_get_side_data(st, AV_PKT_DATA_DISPLAYMATRIX, NULL);
#endif
    if (!sd) {
        return 0;
    }
    double theta = av_display_rotation_get((const int32_t *)sd);
    if (isnan(theta)) {
        return 0;
    }
    int deg = (int)llround(theta);
    deg = ((deg % 360) + 360) % 360;
    if (deg >= 45 && deg < 135) {
        return 90;
    }
    if (deg >= 135 && deg < 225) {
        return 180;
    }
    if (deg >= 225 && deg < 315) {
        return 270;
    }
    return 0;
}

static int64_t rc_pts_to_100ns(const AVStream *st, int64_t pts) {
    if (pts == AV_NOPTS_VALUE) {
        return 0;
    }
    int64_t start = (st->start_time != AV_NOPTS_VALUE) ? st->start_time : 0;
    int64_t rel = pts - start;
    if (rel < 0) {
        rel = 0;
    }
    return av_rescale_q(rel, st->time_base, RC_TIMEBASE_100NS);
}

static int rc_seek_stream_100ns(AVFormatContext *fmt, int stream_idx, int64_t pos_100ns) {
    if (pos_100ns < 0) {
        pos_100ns = 0;
    }
    AVStream *st = fmt->streams[stream_idx];
    int64_t start = (st->start_time != AV_NOPTS_VALUE) ? st->start_time : 0;
    int64_t target = start + av_rescale_q(pos_100ns, RC_TIMEBASE_100NS, st->time_base);
    int ret = av_seek_frame(fmt, stream_idx, target, AVSEEK_FLAG_BACKWARD);
    if (ret < 0) {
        ret = avformat_seek_file(fmt, stream_idx, INT64_MIN, target, target, AVSEEK_FLAG_BACKWARD);
    }
    return ret;
}

static int rc_sws_colorspace(enum AVColorSpace cs, int w, int h) {
    switch (cs) {
        case AVCOL_SPC_BT709:
            return SWS_CS_ITU709;
        case AVCOL_SPC_FCC:
            return SWS_CS_FCC;
        case AVCOL_SPC_BT470BG:
        case AVCOL_SPC_SMPTE170M:
            return SWS_CS_ITU601;
        case AVCOL_SPC_SMPTE240M:
            return SWS_CS_SMPTE240M;
        case AVCOL_SPC_BT2020_NCL:
        case AVCOL_SPC_BT2020_CL:
            return SWS_CS_BT2020;
        default:
            return (w > 1024 || h > 576) ? SWS_CS_ITU709 : SWS_CS_ITU601;
    }
}

/* ---------------- Video decoder ---------------- */

typedef struct {
    AVFormatContext *fmt;
    AVIOContext *avio;
    RcMemReader *mem;
    AVCodecContext *dec;
    AVPacket *pkt;
    AVFrame *frame;
    struct SwsContext *sws;
    int stream_idx;
    int eof;
    int draining;
    int rotation_ccw;
    /* Display cap for the RGBA output (0 = source size): a 4K upload is
       converted at most this big, not at 3840x2160 RGBA (~33 MB a frame). */
    int max_w;
    int max_h;
    int sws_w;
    int sws_h;
    int sws_out_w;
    int sws_out_h;
    int sws_fmt;
    int sws_cs;
    int sws_range;
    uint8_t *rgba_buf;
    int rgba_stride;
    size_t rgba_cap;
    uint8_t *rot_buf;
    size_t rot_cap;
} RcVideoDec;

void rc_video_close(RcVideoDec *d) {
    if (!d) {
        return;
    }
    sws_freeContext(d->sws);
    av_frame_free(&d->frame);
    av_packet_free(&d->pkt);
    avcodec_free_context(&d->dec);
    rc_close_format(&d->fmt, &d->avio, &d->mem);
    free(d->rgba_buf);
    free(d->rot_buf);
    free(d);
}

RcVideoDec *rc_video_open(
    const char *url,
    const uint8_t *bytes,
    size_t bytes_len,
    int low_latency,
    int max_w,
    int max_h,
    char *err_buf,
    size_t err_len
) {
    RcVideoDec *d = (RcVideoDec *)calloc(1, sizeof(RcVideoDec));
    if (!d) {
        rc_set_err(err_buf, err_len, "out of memory");
        return NULL;
    }
    d->stream_idx = -1;
    d->sws_fmt = AV_PIX_FMT_NONE;
    d->sws_cs = -1;
    d->sws_range = -1;
    d->max_w = max_w;
    d->max_h = max_h;

    if (rc_open_format(url, bytes, bytes_len, &d->fmt, &d->avio, &d->mem, err_buf, err_len) < 0) {
        free(d);
        return NULL;
    }

    int stream_idx = av_find_best_stream(d->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (stream_idx < 0) {
        rc_set_err(err_buf, err_len, "no video stream found");
        rc_video_close(d);
        return NULL;
    }
    d->stream_idx = stream_idx;

    for (unsigned i = 0; i < d->fmt->nb_streams; i++) {
        if ((int)i != stream_idx) {
            d->fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVStream *st = d->fmt->streams[stream_idx];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        rc_set_err(err_buf, err_len, "unsupported video codec");
        rc_video_close(d);
        return NULL;
    }

    d->dec = avcodec_alloc_context3(codec);
    if (!d->dec) {
        rc_set_err(err_buf, err_len, "out of memory allocating video decoder");
        rc_video_close(d);
        return NULL;
    }

    int ret = avcodec_parameters_to_context(d->dec, st->codecpar);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "invalid video parameters", ret);
        rc_video_close(d);
        return NULL;
    }

    int64_t px = (int64_t)d->dec->width * (int64_t)d->dec->height;
    if (low_latency || px <= 1280 * 720) {
        d->dec->thread_count = 1;
    } else {
        /* Bigger sources decode slower than realtime on few threads. */
        long cores = sysconf(_SC_NPROCESSORS_ONLN);
        d->dec->thread_count = (int)(cores < 2 ? 2 : cores > 8 ? 8 : cores);
    }

    ret = avcodec_open2(d->dec, codec, NULL);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "could not open video decoder", ret);
        rc_video_close(d);
        return NULL;
    }

    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    if (!d->pkt || !d->frame) {
        rc_set_err(err_buf, err_len, "out of memory allocating frame buffers");
        rc_video_close(d);
        return NULL;
    }

    d->rotation_ccw = rc_stream_rotation_ccw(st);
    return d;
}

int64_t rc_video_duration_100ns(RcVideoDec *d) {
    if (!d || !d->fmt || d->stream_idx < 0) {
        return -1;
    }
    AVStream *st = d->fmt->streams[d->stream_idx];
    if (st->duration != AV_NOPTS_VALUE && st->duration > 0) {
        return av_rescale_q(st->duration, st->time_base, RC_TIMEBASE_100NS);
    }
    if (d->fmt->duration != AV_NOPTS_VALUE && d->fmt->duration > 0) {
        return d->fmt->duration * 10;
    }
    return -1;
}

int rc_video_seek_100ns(RcVideoDec *d, int64_t pos_100ns, char *err_buf, size_t err_len) {
    if (!d || !d->fmt || !d->dec) {
        rc_set_err(err_buf, err_len, "invalid video decoder");
        return -1;
    }
    int ret = rc_seek_stream_100ns(d->fmt, d->stream_idx, pos_100ns);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "video seek failed", ret);
        return ret;
    }
    avcodec_flush_buffers(d->dec);
    d->eof = 0;
    d->draining = 0;
    return 0;
}

static int rc_video_convert_frame(
    RcVideoDec *d,
    const uint8_t **out_rgba,
    int *out_w,
    int *out_h,
    int *out_stride,
    char *err_buf,
    size_t err_len
) {
    int w = d->frame->width;
    int h = d->frame->height;
    if (w <= 0 || h <= 0) {
        rc_set_err(err_buf, err_len, "video frame has empty dimensions");
        return -1;
    }

    enum AVPixelFormat src_fmt = (enum AVPixelFormat)d->frame->format;
    int cs = rc_sws_colorspace(d->frame->colorspace, w, h);
    int src_range = (d->frame->color_range == AVCOL_RANGE_JPEG) ? 1 : 0;

    /* Scale in the converter, on the display (post-rotation) size: the
       frame buffers the decoder hands over stay source-sized, but the RGBA
       picture RustCord uploads to a texture does not. Never upscale. */
    int swapped = (d->rotation_ccw == 90 || d->rotation_ccw == 270);
    int disp_w = swapped ? h : w;
    int disp_h = swapped ? w : h;
    int cap_w = d->max_w > 0 ? d->max_w : disp_w;
    int cap_h = d->max_h > 0 ? d->max_h : disp_h;
    if (disp_w > cap_w || disp_h > cap_h) {
        double scale = (double)cap_w / (double)disp_w;
        double hs = (double)cap_h / (double)disp_h;
        if (hs < scale) {
            scale = hs;
        }
        disp_w = (int)(disp_w * scale);
        disp_h = (int)(disp_h * scale);
        if (disp_w < 2) {
            disp_w = 2;
        }
        if (disp_h < 2) {
            disp_h = 2;
        }
    }
    int dst_w = swapped ? disp_h : disp_w;
    int dst_h = swapped ? disp_w : disp_h;

    if (!d->sws || d->sws_w != w || d->sws_h != h || d->sws_out_w != dst_w || d->sws_out_h != dst_h || d->sws_fmt != (int)src_fmt ||
        d->sws_cs != cs || d->sws_range != src_range) {
        d->sws = sws_getCachedContext(
            d->sws,
            w, h, src_fmt,
            dst_w, dst_h, AV_PIX_FMT_RGBA,
            SWS_BILINEAR, NULL, NULL, NULL
        );
        if (!d->sws) {
            rc_set_err(err_buf, err_len, "could not initialize pixel converter");
            return -1;
        }
        const int *inv_table = sws_getCoefficients(cs);
        const int *rgb_table = sws_getCoefficients(SWS_CS_DEFAULT);
        sws_setColorspaceDetails(
            d->sws,
            inv_table, src_range,
            rgb_table, 1,
            0, 1 << 16, 1 << 16
        );
        d->sws_w = w;
        d->sws_h = h;
        d->sws_out_w = dst_w;
        d->sws_out_h = dst_h;
        d->sws_fmt = (int)src_fmt;
        d->sws_cs = cs;
        d->sws_range = src_range;
    }

    size_t stride = (size_t)dst_w * 4;
    size_t need = stride * (size_t)dst_h;
    if (need > d->rgba_cap) {
        uint8_t *buf = (uint8_t *)realloc(d->rgba_buf, need);
        if (!buf) {
            rc_set_err(err_buf, err_len, "out of memory allocating RGBA frame");
            return -1;
        }
        d->rgba_buf = buf;
        d->rgba_cap = need;
    }
    d->rgba_stride = (int)stride;

    uint8_t *dst_planes[4] = {d->rgba_buf, NULL, NULL, NULL};
    int dst_linesize[4] = {d->rgba_stride, 0, 0, 0};
    sws_scale(
        d->sws,
        (const uint8_t *const *)d->frame->data,
        d->frame->linesize,
        0,
        h,
        dst_planes,
        dst_linesize
    );

    if (d->rotation_ccw == 0) {
        *out_rgba = d->rgba_buf;
        *out_w = dst_w;
        *out_h = dst_h;
        *out_stride = d->rgba_stride;
        return 0;
    }
    /* The rotation below works in the packed (pre-rotation) dimensions. */
    w = dst_w;
    h = dst_h;

    if (need > d->rot_cap) {
        uint8_t *buf = (uint8_t *)realloc(d->rot_buf, need);
        if (!buf) {
            rc_set_err(err_buf, err_len, "out of memory allocating rotated frame");
            return -1;
        }
        d->rot_buf = buf;
        d->rot_cap = need;
    }

    const uint32_t *src32 = (const uint32_t *)d->rgba_buf;
    uint32_t *dst32 = (uint32_t *)d->rot_buf;
    if (d->rotation_ccw == 90) {
        /* 90 deg CCW: (x, y) -> (y, w - 1 - x), output size h x w */
        for (int y = 0; y < h; y++) {
            const uint32_t *row = src32 + (size_t)y * (size_t)w;
            for (int x = 0; x < w; x++) {
                dst32[(size_t)(w - 1 - x) * (size_t)h + (size_t)y] = row[x];
            }
        }
        *out_w = h;
        *out_h = w;
        *out_stride = h * 4;
    } else if (d->rotation_ccw == 180) {
        /* 180 deg: (x, y) -> (w - 1 - x, h - 1 - y), output size w x h */
        for (int y = 0; y < h; y++) {
            const uint32_t *row = src32 + (size_t)y * (size_t)w;
            uint32_t *out_row = dst32 + (size_t)(h - 1 - y) * (size_t)w;
            for (int x = 0; x < w; x++) {
                out_row[w - 1 - x] = row[x];
            }
        }
        *out_w = w;
        *out_h = h;
        *out_stride = w * 4;
    } else {
        /* 270 deg CCW (90 deg CW): (x, y) -> (h - 1 - y, x), output size h x w */
        for (int y = 0; y < h; y++) {
            const uint32_t *row = src32 + (size_t)y * (size_t)w;
            int dx = h - 1 - y;
            for (int x = 0; x < w; x++) {
                dst32[(size_t)x * (size_t)h + (size_t)dx] = row[x];
            }
        }
        *out_w = h;
        *out_h = w;
        *out_stride = h * 4;
    }
    *out_rgba = d->rot_buf;
    return 0;
}

int rc_video_next_frame(
    RcVideoDec *d,
    int64_t *out_ts_100ns,
    const uint8_t **out_rgba,
    int *out_w,
    int *out_h,
    int *out_stride,
    char *err_buf,
    size_t err_len
) {
    if (!d || !d->fmt || !d->dec) {
        rc_set_err(err_buf, err_len, "invalid video decoder");
        return -1;
    }

    for (;;) {
        int ret = avcodec_receive_frame(d->dec, d->frame);
        if (ret == 0) {
            int64_t pts = d->frame->best_effort_timestamp;
            if (pts == AV_NOPTS_VALUE) {
                pts = d->frame->pts;
            }
            *out_ts_100ns = rc_pts_to_100ns(d->fmt->streams[d->stream_idx], pts);
            int conv = rc_video_convert_frame(d, out_rgba, out_w, out_h, out_stride, err_buf, err_len);
            av_frame_unref(d->frame);
            return conv < 0 ? -1 : 1;
        }
        if (ret == AVERROR_EOF) {
            return 0;
        }
        if (ret != AVERROR(EAGAIN)) {
            rc_set_av_err(err_buf, err_len, "video decode error", ret);
            return -1;
        }

        if (d->draining) {
            return 0;
        }

        for (;;) {
            if (d->eof) {
                d->draining = 1;
                ret = avcodec_send_packet(d->dec, NULL);
                if (ret < 0 && ret != AVERROR_EOF) {
                    rc_set_av_err(err_buf, err_len, "video flush error", ret);
                    return -1;
                }
                break;
            }

            ret = av_read_frame(d->fmt, d->pkt);
            if (ret == AVERROR_EOF) {
                d->eof = 1;
                continue;
            }
            if (ret < 0) {
                rc_set_av_err(err_buf, err_len, "video read error", ret);
                return -1;
            }
            if (d->pkt->stream_index != d->stream_idx) {
                av_packet_unref(d->pkt);
                continue;
            }

            ret = avcodec_send_packet(d->dec, d->pkt);
            av_packet_unref(d->pkt);
            if (ret == AVERROR_INVALIDDATA) {
                /* Skip a corrupt packet rather than failing the whole stream. */
                continue;
            }
            if (ret < 0 && ret != AVERROR(EAGAIN)) {
                rc_set_av_err(err_buf, err_len, "video packet error", ret);
                return -1;
            }
            break;
        }
    }
}

/* ---------------- Audio decoder ---------------- */

typedef struct {
    AVFormatContext *fmt;
    AVIOContext *avio;
    RcMemReader *mem;
    AVCodecContext *dec;
    AVPacket *pkt;
    AVFrame *frame;
    struct SwrContext *swr;
    int stream_idx;
    int out_channels;
    int out_rate;
    int eof;
    int draining;
    float *pcm_buf;
    size_t pcm_cap;
} RcAudioDec;

void rc_audio_close(RcAudioDec *d) {
    if (!d) {
        return;
    }
    swr_free(&d->swr);
    av_frame_free(&d->frame);
    av_packet_free(&d->pkt);
    avcodec_free_context(&d->dec);
    rc_close_format(&d->fmt, &d->avio, &d->mem);
    free(d->pcm_buf);
    free(d);
}

static int rc_select_audio_stream(AVFormatContext *fmt, int preferred_idx, int preferred_rate) {
    int count = 0;
    int first_audio = -1;
    int default_audio = -1;

    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        if (st->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) {
            continue;
        }
        count++;
        if (first_audio < 0) {
            first_audio = (int)i;
        }
        if (default_audio < 0 && (st->disposition & AV_DISPOSITION_DEFAULT) != 0) {
            default_audio = (int)i;
        }
    }

    if (count == 0) {
        return -1;
    }

    if (preferred_idx >= 0 && (unsigned)preferred_idx < fmt->nb_streams) {
        AVStream *st = fmt->streams[preferred_idx];
        if (st->codecpar->codec_type == AVMEDIA_TYPE_AUDIO &&
            (preferred_rate <= 0 || st->codecpar->sample_rate == preferred_rate)) {
            return preferred_idx;
        }
    }

    if (default_audio >= 0) {
        return default_audio;
    }

    int best = av_find_best_stream(fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    return best >= 0 ? best : first_audio;
}

RcAudioDec *rc_audio_open(
    const char *url,
    const uint8_t *bytes,
    size_t bytes_len,
    int preferred_stream_idx,
    int preferred_rate,
    int *out_channels,
    int *out_rate,
    char *err_buf,
    size_t err_len
) {
    RcAudioDec *d = (RcAudioDec *)calloc(1, sizeof(RcAudioDec));
    if (!d) {
        rc_set_err(err_buf, err_len, "out of memory");
        return NULL;
    }
    d->stream_idx = -1;

    if (rc_open_format(url, bytes, bytes_len, &d->fmt, &d->avio, &d->mem, err_buf, err_len) < 0) {
        free(d);
        return NULL;
    }

    int stream_idx = rc_select_audio_stream(d->fmt, preferred_stream_idx, preferred_rate);
    if (stream_idx < 0) {
        /* No audio stream: caller treats empty err_buf with NULL return as Ok(false). */
        rc_set_err(err_buf, err_len, "");
        rc_audio_close(d);
        return NULL;
    }
    d->stream_idx = stream_idx;

    for (unsigned i = 0; i < d->fmt->nb_streams; i++) {
        if ((int)i != stream_idx) {
            d->fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVStream *st = d->fmt->streams[stream_idx];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        rc_set_err(err_buf, err_len, "unsupported audio codec");
        rc_audio_close(d);
        return NULL;
    }

    d->dec = avcodec_alloc_context3(codec);
    if (!d->dec) {
        rc_set_err(err_buf, err_len, "out of memory allocating audio decoder");
        rc_audio_close(d);
        return NULL;
    }

    int ret = avcodec_parameters_to_context(d->dec, st->codecpar);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "invalid audio parameters", ret);
        rc_audio_close(d);
        return NULL;
    }

    ret = avcodec_open2(d->dec, codec, NULL);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "could not open audio decoder", ret);
        rc_audio_close(d);
        return NULL;
    }

    int in_rate = d->dec->sample_rate > 0 ? d->dec->sample_rate : 48000;
    d->out_rate = in_rate;

#if LIBAVUTIL_VERSION_INT >= AV_VERSION_INT(57, 28, 100)
    int in_ch = d->dec->ch_layout.nb_channels;
    if (in_ch <= 0) {
        in_ch = 2;
    }
    d->out_channels = (in_ch == 1 || in_ch == 2) ? in_ch : 2;

    AVChannelLayout in_layout = {0};
    if (d->dec->ch_layout.nb_channels > 0 && av_channel_layout_check(&d->dec->ch_layout)) {
        av_channel_layout_copy(&in_layout, &d->dec->ch_layout);
    } else {
        av_channel_layout_default(&in_layout, in_ch);
    }
    AVChannelLayout out_layout = {0};
    av_channel_layout_default(&out_layout, d->out_channels);

    enum AVSampleFormat in_fmt = (d->dec->sample_fmt != AV_SAMPLE_FMT_NONE) ? d->dec->sample_fmt : AV_SAMPLE_FMT_FLTP;
    ret = swr_alloc_set_opts2(
        &d->swr,
        &out_layout,
        AV_SAMPLE_FMT_FLT,
        d->out_rate,
        &in_layout,
        in_fmt,
        in_rate,
        0,
        NULL
    );
    av_channel_layout_uninit(&in_layout);
    av_channel_layout_uninit(&out_layout);
#else
    int in_ch = d->dec->channels > 0 ? d->dec->channels : 2;
    d->out_channels = (in_ch == 1 || in_ch == 2) ? in_ch : 2;
    uint64_t in_layout = d->dec->channel_layout ? d->dec->channel_layout : (uint64_t)av_get_default_channel_layout(in_ch);
    uint64_t out_layout = (uint64_t)av_get_default_channel_layout(d->out_channels);
    enum AVSampleFormat in_fmt = (d->dec->sample_fmt != AV_SAMPLE_FMT_NONE) ? d->dec->sample_fmt : AV_SAMPLE_FMT_FLTP;
    d->swr = swr_alloc_set_opts(
        NULL,
        (int64_t)out_layout,
        AV_SAMPLE_FMT_FLT,
        d->out_rate,
        (int64_t)in_layout,
        in_fmt,
        in_rate,
        0,
        NULL
    );
    ret = d->swr ? 0 : AVERROR(ENOMEM);
#endif

    if (ret < 0 || !d->swr) {
        rc_set_av_err(err_buf, err_len, "could not allocate audio resampler", ret < 0 ? ret : AVERROR(ENOMEM));
        rc_audio_close(d);
        return NULL;
    }

    ret = swr_init(d->swr);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "could not initialize audio resampler", ret);
        rc_audio_close(d);
        return NULL;
    }

    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    if (!d->pkt || !d->frame) {
        rc_set_err(err_buf, err_len, "out of memory allocating audio buffers");
        rc_audio_close(d);
        return NULL;
    }

    *out_channels = d->out_channels;
    *out_rate = d->out_rate;
    return d;
}

int rc_audio_seek_100ns(RcAudioDec *d, int64_t pos_100ns, char *err_buf, size_t err_len) {
    if (!d || !d->fmt || !d->dec) {
        rc_set_err(err_buf, err_len, "invalid audio decoder");
        return -1;
    }
    int ret = rc_seek_stream_100ns(d->fmt, d->stream_idx, pos_100ns);
    if (ret < 0) {
        rc_set_av_err(err_buf, err_len, "audio seek failed", ret);
        return ret;
    }
    avcodec_flush_buffers(d->dec);
    if (d->swr) {
        swr_init(d->swr);
    }
    d->eof = 0;
    d->draining = 0;
    return 0;
}

int rc_audio_next_chunk(
    RcAudioDec *d,
    int64_t *out_ts_100ns,
    const float **out_pcm,
    size_t *out_samples,
    char *err_buf,
    size_t err_len
) {
    if (!d || !d->fmt || !d->dec || !d->swr) {
        rc_set_err(err_buf, err_len, "invalid audio decoder");
        return -1;
    }

    for (;;) {
        int ret = avcodec_receive_frame(d->dec, d->frame);
        if (ret == 0) {
            int64_t pts = d->frame->best_effort_timestamp;
            if (pts == AV_NOPTS_VALUE) {
                pts = d->frame->pts;
            }
            *out_ts_100ns = rc_pts_to_100ns(d->fmt->streams[d->stream_idx], pts);

            int max_out = av_rescale_rnd(
                swr_get_delay(d->swr, d->dec->sample_rate > 0 ? d->dec->sample_rate : d->out_rate) + d->frame->nb_samples,
                d->out_rate,
                d->dec->sample_rate > 0 ? d->dec->sample_rate : d->out_rate,
                AV_ROUND_UP
            );
            if (max_out < d->frame->nb_samples) {
                max_out = d->frame->nb_samples;
            }
            size_t need = (size_t)max_out * (size_t)d->out_channels;
            if (need > d->pcm_cap) {
                float *buf = (float *)realloc(d->pcm_buf, need * sizeof(float));
                if (!buf) {
                    av_frame_unref(d->frame);
                    rc_set_err(err_buf, err_len, "out of memory allocating PCM buffer");
                    return -1;
                }
                d->pcm_buf = buf;
                d->pcm_cap = need;
            }

            uint8_t *out_ptr = (uint8_t *)d->pcm_buf;
            int converted = swr_convert(
                d->swr,
                &out_ptr,
                max_out,
                (const uint8_t **)d->frame->extended_data,
                d->frame->nb_samples
            );
            av_frame_unref(d->frame);
            if (converted < 0) {
                rc_set_av_err(err_buf, err_len, "audio resample error", converted);
                return -1;
            }
            if (converted == 0) {
                continue;
            }
            *out_pcm = d->pcm_buf;
            *out_samples = (size_t)converted * (size_t)d->out_channels;
            return 1;
        }
        if (ret == AVERROR_EOF) {
            return 0;
        }
        if (ret != AVERROR(EAGAIN)) {
            rc_set_av_err(err_buf, err_len, "audio decode error", ret);
            return -1;
        }

        if (d->draining) {
            return 0;
        }

        for (;;) {
            if (d->eof) {
                d->draining = 1;
                ret = avcodec_send_packet(d->dec, NULL);
                if (ret < 0 && ret != AVERROR_EOF) {
                    rc_set_av_err(err_buf, err_len, "audio flush error", ret);
                    return -1;
                }
                break;
            }

            ret = av_read_frame(d->fmt, d->pkt);
            if (ret == AVERROR_EOF) {
                d->eof = 1;
                continue;
            }
            if (ret < 0) {
                rc_set_av_err(err_buf, err_len, "audio read error", ret);
                return -1;
            }
            if (d->pkt->stream_index != d->stream_idx) {
                av_packet_unref(d->pkt);
                continue;
            }

            ret = avcodec_send_packet(d->dec, d->pkt);
            av_packet_unref(d->pkt);
            if (ret == AVERROR_INVALIDDATA) {
                continue;
            }
            if (ret < 0 && ret != AVERROR(EAGAIN)) {
                rc_set_av_err(err_buf, err_len, "audio packet error", ret);
                return -1;
            }
            break;
        }
    }
}

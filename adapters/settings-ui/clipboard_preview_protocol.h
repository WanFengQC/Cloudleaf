#ifndef CLOUDLEAF_CLIPBOARD_PREVIEW_PROTOCOL_H
#define CLOUDLEAF_CLIPBOARD_PREVIEW_PROTOCOL_H

#include <stddef.h>
#include <stdint.h>

/* 独立 GTK4 剪贴板预览进程使用的私有有界二进制帧协议（经由 socketpair STDIN 传递）。 */
#define CL_CLIPBOARD_PREVIEW_VERSION 1u
#define CL_CLIPBOARD_PREVIEW_MAX_BYTES 65536u
#define CL_CLIPBOARD_PREVIEW_HEADER_BYTES 20u
#define CL_CLIPBOARD_PREVIEW_PAYLOAD_OVERHEAD 16u

static inline void cl_preview_put_be32(uint8_t *dst, uint32_t value) {
    dst[0] = (uint8_t)((value >> 24) & 0xffu);
    dst[1] = (uint8_t)((value >> 16) & 0xffu);
    dst[2] = (uint8_t)((value >> 8) & 0xffu);
    dst[3] = (uint8_t)(value & 0xffu);
}

static inline void cl_preview_put_be64(uint8_t *dst, uint64_t value) {
    cl_preview_put_be32(dst, (uint32_t)(value >> 32));
    cl_preview_put_be32(dst + 4, (uint32_t)(value & 0xffffffffu));
}

static inline uint32_t cl_preview_get_be32(const uint8_t *src) {
    return ((uint32_t)src[0] << 24) | ((uint32_t)src[1] << 16) |
           ((uint32_t)src[2] << 8) | (uint32_t)src[3];
}

static inline uint64_t cl_preview_get_be64(const uint8_t *src) {
    return ((uint64_t)cl_preview_get_be32(src) << 32) |
           (uint64_t)cl_preview_get_be32(src + 4);
}

static inline int cl_preview_encode_header(uint8_t header[CL_CLIPBOARD_PREVIEW_HEADER_BYTES],
                                           uint64_t task_id,
                                           size_t text_len) {
    if (!task_id || !text_len || text_len > CL_CLIPBOARD_PREVIEW_MAX_BYTES) {
        return 0;
    }
    const uint32_t body_len = (uint32_t)(CL_CLIPBOARD_PREVIEW_PAYLOAD_OVERHEAD + text_len);
    cl_preview_put_be32(header + 0, body_len);
    cl_preview_put_be32(header + 4, CL_CLIPBOARD_PREVIEW_VERSION);
    cl_preview_put_be64(header + 8, task_id);
    cl_preview_put_be32(header + 16, (uint32_t)text_len);
    return 1;
}

static inline int cl_preview_decode_header(const uint8_t header[CL_CLIPBOARD_PREVIEW_HEADER_BYTES],
                                           uint64_t *task_id,
                                           uint32_t *text_len) {
    const uint32_t total_len = cl_preview_get_be32(header + 0);
    const uint32_t version = cl_preview_get_be32(header + 4);
    const uint64_t id = cl_preview_get_be64(header + 8);
    const uint32_t len = cl_preview_get_be32(header + 16);
    if (version != CL_CLIPBOARD_PREVIEW_VERSION || !id || !len ||
        len > CL_CLIPBOARD_PREVIEW_MAX_BYTES ||
        total_len != CL_CLIPBOARD_PREVIEW_PAYLOAD_OVERHEAD + len) {
        return 0;
    }
    *task_id = id;
    *text_len = len;
    return 1;
}

#endif

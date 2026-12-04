#ifndef CLOUDLEAF_NATIVE_H
#define CLOUDLEAF_NATIVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CloudleafSession CloudleafSession;

typedef struct {
    const uint8_t *bytes;
    size_t length;
} CloudleafText;

typedef struct {
    uint64_t revision;
    CloudleafText preedit;
    size_t cursor_bytes;
    size_t cursor_utf16;
    size_t candidate_count;
    size_t highlighted;
    size_t page_start;
    size_t page_size;
} CloudleafFrame;

enum {
    CLOUDLEAF_ACTIVATE = 1,
    CLOUDLEAF_DEACTIVATE,
    CLOUDLEAF_FOCUS_LOST,
};

enum {
    CLOUDLEAF_CHAR = 0,
    CLOUDLEAF_BACKSPACE,
    CLOUDLEAF_SPACE,
    CLOUDLEAF_ENTER,
    CLOUDLEAF_ESCAPE,
    CLOUDLEAF_UP,
    CLOUDLEAF_DOWN,
    CLOUDLEAF_LEFT,
    CLOUDLEAF_RIGHT,
    CLOUDLEAF_PAGE_UP,
    CLOUDLEAF_PAGE_DOWN,
};

/* 每个原生会话单线程使用。所有返回的字节视图仅在下次修改或销毁会话前有效。 */
CloudleafSession *cloudleaf_session_new(void);
void cloudleaf_session_free(CloudleafSession *session);
void cloudleaf_session_lifecycle(CloudleafSession *session, uint32_t event);
uint32_t cloudleaf_session_key(CloudleafSession *session, uint32_t kind, uint32_t scalar);
uint32_t cloudleaf_session_select(CloudleafSession *session, uint64_t revision, size_t index);
CloudleafFrame cloudleaf_session_frame(const CloudleafSession *session);
CloudleafText cloudleaf_session_candidate(const CloudleafSession *session, uint64_t revision, size_t index);

/* 框架无应用写入回执时，交付资格只取一次，退休核心事务，绝不调用成功确认。 */
CloudleafText cloudleaf_session_take_unknown(CloudleafSession *session);

#ifdef __cplusplus
}
#endif
#endif

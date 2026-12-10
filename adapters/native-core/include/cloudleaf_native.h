#ifndef CLOUDLEAF_NATIVE_H
#define CLOUDLEAF_NATIVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CloudleafSession CloudleafSession;
typedef struct CloudleafRuntime CloudleafRuntime;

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

typedef struct {
    uint64_t settings_revision, desired_settings_revision;
    uint64_t resource_revision, desired_resource_revision, resource_generation, user_generation;
    uint32_t resource_state, settings_state, mode, flags;
    CloudleafText resource_sha256, detail;
} CloudleafStatus;

typedef struct {
    uint64_t id, document, epoch, revision, resource_generation;
    CloudleafText text, original, candidate_id;
} CloudleafCommit;

enum {
    CLOUDLEAF_CAP_PRODUCT_RESOURCES = 1,
    CLOUDLEAF_CAP_COMMIT_TRANSACTION = 2,
    CLOUDLEAF_CAP_INPUT_PREFERENCES = 4,
    CLOUDLEAF_CAP_TASK_CONSENT = 8,
};

enum {
    CLOUDLEAF_COMMIT_APPLIED = 1,
    CLOUDLEAF_COMMIT_NOT_APPLIED,
    CLOUDLEAF_COMMIT_UNKNOWN,
};

enum {
    CLOUDLEAF_RESOURCE_PREPARING = 1,
    CLOUDLEAF_RESOURCE_EMERGENCY,
    CLOUDLEAF_RESOURCE_ACTIVE,
    CLOUDLEAF_RESOURCE_DEFERRED,
    CLOUDLEAF_RESOURCE_REJECTED,
    CLOUDLEAF_RESOURCE_RELOAD_REQUIRED,
    CLOUDLEAF_RESOURCE_RECOVERED,
};

enum {
    CLOUDLEAF_SETTING_ANNOTATIONS = 1,
    CLOUDLEAF_SETTING_DEFINITIONS = 2,
    CLOUDLEAF_SETTING_LEARNING = 4,
    CLOUDLEAF_SETTING_RESEARCH_LAYER = 8,
};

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

/* 原生平台独占会话线程。句柄释放后无效。立即复制返回视图，再调用系统或 Rust。 */
uint32_t cloudleaf_native_abi_version(void);
uint64_t cloudleaf_native_capabilities(void);
/* 两个目录须为非空绝对路径，UTF-8，最多各 4096 字节。后台在最后一个持有者释放后退出。 */
CloudleafRuntime *cloudleaf_runtime_new(CloudleafText config_directory, CloudleafText user_directory);
void cloudleaf_runtime_free(CloudleafRuntime *runtime);
CloudleafSession *cloudleaf_session_open(const CloudleafRuntime *runtime);
uint32_t cloudleaf_session_poll(CloudleafSession *session);
CloudleafStatus cloudleaf_session_status(const CloudleafSession *session);
void cloudleaf_session_bind_context(CloudleafSession *session, uint64_t document, uint64_t epoch,
                                    uint32_t sensitive);
uint32_t cloudleaf_session_mode(CloudleafSession *session, uint32_t english);
uint32_t cloudleaf_session_literal(CloudleafSession *session, uint64_t revision);
CloudleafText cloudleaf_session_candidate_annotation(const CloudleafSession *session, uint64_t revision,
                                                      size_t index);

/* revision 为提交所用源帧。id 为零表示没有待启动的提交。 */
CloudleafCommit cloudleaf_session_prepare_commit(const CloudleafSession *session);
/* 原生调用之前先复制所需数据、核对上下文，再消费提交资格。 */
uint32_t cloudleaf_session_begin_commit(CloudleafSession *session, uint64_t id, uint64_t document,
                                        uint64_t epoch);
uint32_t cloudleaf_session_finish_commit(CloudleafSession *session, uint64_t id, uint32_t outcome);
uint32_t cloudleaf_session_last_outcome(const CloudleafSession *session);
uint32_t cloudleaf_session_recover_original(CloudleafSession *session, uint64_t id, uint64_t document,
                                            uint64_t epoch);

#ifndef _WIN32
typedef struct {
    uint64_t id;
    uint32_t kind, state, flags;
    CloudleafText original, result, message, provider;
} CloudleafTask;
enum {
    CLOUDLEAF_TASK_CANDIDATE_ZH_EN = 1,
    CLOUDLEAF_TASK_SELECTION_EN_ZH,
    CLOUDLEAF_TASK_CANDIDATE_DEFINITION,
    CLOUDLEAF_TASK_WORD_DEFINITION,
};
enum {
    CLOUDLEAF_TASK_WORKING = 1,
    CLOUDLEAF_TASK_READY,
    CLOUDLEAF_TASK_FAILED,
    CLOUDLEAF_TASK_CHECKING,
    CLOUDLEAF_TASK_PERMITTED,
    CLOUDLEAF_TASK_CONSENT,
};
enum {
    CLOUDLEAF_TASK_REVIEW_REQUIRED = 1,
    CLOUDLEAF_TASK_CONSENT_REQUIRES_KEY = 2,
};
/* 辅助程序必须是固定部署位置。所有返回数据在调用系统框架前复制。 */
uint64_t cloudleaf_session_start_task(CloudleafSession *session, uint32_t kind,
                                     CloudleafText helper_executable, CloudleafText selected_text);
CloudleafTask cloudleaf_session_task(CloudleafSession *session);
void cloudleaf_session_cancel_task(CloudleafSession *session);
/* 等待授权时 provider 为脱敏来源；选区翻译必须传入复核后的原文。 */
uint32_t cloudleaf_session_authorize_task(CloudleafSession *session, uint64_t id, CloudleafText selection);
/* 识别活动设置的 ASCII 字母。只在原生平台复核 Ctrl+Alt+Shift 后调用。 */
uint32_t cloudleaf_session_translation_shortcut(const CloudleafSession *session, uint32_t scalar);
/* 首次发出后台配置复核，收到凭据后，再令同一事务准备原生提交。 */
uint32_t cloudleaf_session_confirm_task(CloudleafSession *session, uint64_t id, uint32_t risk_ack);
#endif

#ifdef __cplusplus
}
#endif
#endif

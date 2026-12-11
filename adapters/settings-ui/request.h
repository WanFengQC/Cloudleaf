#ifndef CLOUDLEAF_SETTINGS_REQUEST_H
#define CLOUDLEAF_SETTINGS_REQUEST_H

#include <stdint.h>
#include <string.h>
#include "forms.h"

typedef struct {
    void *context;
    const char *(*text)(void *, Field);
    int64_t (*number)(void *, Field);
    bool (*checked)(void *, Field);
    void (*object)(void *, const char *);
    void (*end_object)(void *);
    void (*array)(void *, const char *);
    void (*end_array)(void *);
    void (*put_text)(void *, const char *, const char *);
    void (*put_number)(void *, const char *, int64_t);
    void (*put_bool)(void *, const char *, bool);
    void (*put_null)(void *, const char *);
} FormRequest;

typedef struct {
    int64_t input_revision;
    int64_t user_generation;
    int64_t user_page;
    int64_t resource_revision;
    int64_t translation_revision;
    const char *path;
} FormState;

static void put_fields(FormRequest request, const Field *list, size_t count) {
    void *ctx = request.context;
    for (size_t i = 0; i < count; ++i) {
        const Field field = list[i];
        const char *name = fields[field].key;
        if (fields[field].kind == NUMBER) {
            request.put_number(ctx, name, request.number(ctx, field));
        } else if (fields[field].kind == CHECK) {
            request.put_bool(ctx, name, request.checked(ctx, field));
        } else {
            request.put_text(ctx, name, request.text(ctx, field));
        }
    }
}

static void form_request(FormRequest r, Button button, FormState state) {
    void *ctx = r.context;
    r.object(ctx, NULL);
    r.put_number(ctx, "version", 1);
    r.object(ctx, "command");
    switch (button) {
    case BUTTON_COUNT:
    case REFRESH:
        r.put_text(ctx, "op", button == REFRESH ? "refresh" : "status");
        break;
    case SAVE_INPUT: {
        const Field list[] = {SCHEME, CORRECTION, MIXED_INPUT, CANDIDATE_PAGE_SIZE, MAX_CANDIDATES,
            PUNCTUATION, CANDIDATE_ANNOTATIONS, CANDIDATE_DEFINITIONS,
            CANDIDATE_SHORTCUT, SELECTION_SHORTCUT};
        r.put_text(ctx, "op", "input");
        r.put_number(ctx, "revision", state.input_revision);
        put_fields(r, list, sizeof(list) / sizeof(*list));
        r.array(ctx, "fuzzy_pairs");
        for (Field field = FUZZY_ZHZ; field <= FUZZY_ANANG; ++field) {
            if (r.checked(ctx, field)) r.put_text(ctx, NULL, fields[field].key);
        }
        r.end_array(ctx);
        break;
    }
    case SEARCH: case PREVIOUS: case NEXT:
        r.put_text(ctx, "op", "query");
        r.put_text(ctx, "text", r.text(ctx, QUERY));
        r.put_number(ctx, "page", button == SEARCH ? 0 :
            button == NEXT ? state.user_page + 1 : state.user_page > 0 ? state.user_page - 1 : 0);
        break;
    case ADD: case EDIT: case DELETE_ENTRY: case ENABLE_ENTRY: case DISABLE_ENTRY:
    case IMPORT: case EXPORT: case RESTORE: case SAVE_LEARNING: case CLEAR_LEARNING: {
        static const char *const action[] = {
            [ADD] = "add", [EDIT] = "update", [DELETE_ENTRY] = "remove",
            [ENABLE_ENTRY] = "enabled", [DISABLE_ENTRY] = "enabled",
            [IMPORT] = "import", [EXPORT] = "export", [RESTORE] = "restore",
            [SAVE_LEARNING] = "learning", [CLEAR_LEARNING] = "clear_learning"
        };
        r.put_text(ctx, "op", "user");
        if (state.user_generation < 0) r.put_null(ctx, "generation");
        else r.put_number(ctx, "generation", state.user_generation);
        r.object(ctx, "action");
        r.put_text(ctx, "op", action[button]);
        if (button == ADD || button == EDIT) {
            r.put_text(ctx, "text", r.text(ctx, WORD));
            r.put_text(ctx, "pinyin", r.text(ctx, PINYIN));
        }
        if (button == EDIT || button == DELETE_ENTRY || button == ENABLE_ENTRY || button == DISABLE_ENTRY) {
            r.put_text(ctx, "id", r.text(ctx, ENTRY));
        }
        if (button == IMPORT || button == EXPORT) r.put_text(ctx, "path", state.path);
        if (button == RESTORE) r.put_number(ctx, "backup", r.number(ctx, BACKUP));
        if (button == ENABLE_ENTRY || button == DISABLE_ENTRY || button == SAVE_LEARNING) {
            r.put_bool(ctx, "enabled", button == SAVE_LEARNING ? r.checked(ctx, LEARNING) : button == ENABLE_ENTRY);
        }
        if (buttons[button].confirm) r.put_bool(ctx, "confirmed", true);
        r.end_object(ctx);
        break;
    }
    case VERIFY_RESOURCE: case SELECT_RESOURCE: case ENABLE_SUPPLEMENT: case DISABLE_SUPPLEMENT:
    case ROLLBACK_RESOURCE:
        r.put_text(ctx, "op", "resource");
        r.put_number(ctx, "revision", state.resource_revision);
        r.put_text(ctx, "slot", button == ENABLE_SUPPLEMENT || button == DISABLE_SUPPLEMENT ?
            "supplement" : r.text(ctx, RESOURCE_SLOT));
        r.object(ctx, "action");
        if (button == VERIFY_RESOURCE || button == SELECT_RESOURCE) {
            const Field list[] = {RESOURCE_PATH, RESOURCE_SHA};
            r.put_text(ctx, "op", button == VERIFY_RESOURCE ? "verify" : "select");
            put_fields(r, list, sizeof(list) / sizeof(*list));
        } else if (button == ROLLBACK_RESOURCE) {
            r.put_text(ctx, "op", "rollback");
        } else {
            r.put_text(ctx, "op", "enable");
            r.put_bool(ctx, "enabled", button == ENABLE_SUPPLEMENT);
        }
        r.end_object(ctx);
        break;
    case SAVE_TRANSLATION: {
        const Field list[] = {PROVIDER, DIRECTION, ENDPOINT, MODEL, CONNECT_TIMEOUT, TOTAL_TIMEOUT,
            CACHE_ENABLED, NETWORK_ENABLED, LOOPBACK_HTTP};
        r.put_text(ctx, "op", "translation");
        r.put_number(ctx, "revision", state.translation_revision);
        put_fields(r, list, sizeof(list) / sizeof(*list));
        for (Field field = DICTIONARY_PATH; field <= OFFLINE_GLOSSARY; ++field) {
            const char *path = r.text(ctx, field);
            if (*path) r.put_text(ctx, fields[field].key, path);
            else r.put_null(ctx, fields[field].key);
        }
        break;
    }
    case QUERY_KEY: case SAVE_KEY: case DELETE_KEY:
        r.put_text(ctx, "op", "key");
        r.put_number(ctx, "revision", state.translation_revision);
        r.put_text(ctx, "action", button == QUERY_KEY ? "status" : button == SAVE_KEY ? "save" : "delete");
        break;
    case PROBE:
        r.put_text(ctx, "op", "probe");
        r.put_number(ctx, "revision", state.translation_revision);
        r.put_bool(ctx, "confirmed", true);
        break;
    case DEFINE: {
        const Field list[] = {DEFINITION_TERM, ENGLISH};
        r.put_text(ctx, "op", "define");
        put_fields(r, list, sizeof(list) / sizeof(*list));
        break;
    }
    case APPLY_SOURCE: {
        const Field list[] = {DEFINITION_PATH, DEFINITION_SHA};
        r.put_text(ctx, "op", "definition_source");
        put_fields(r, list, sizeof(list) / sizeof(*list));
        break;
    }
    case DISABLE_SOURCE:
        r.put_text(ctx, "op", "disable_definitions");
        break;
    case COPY_DEFINITION:
        r.put_text(ctx, "op", "status");
        break;
    }
    r.end_object(ctx);
    r.end_object(ctx);
}

static inline int form_request_timeout_ms(Button button) {
    switch (button) {
    case QUERY_KEY:
    case SAVE_KEY:
    case DELETE_KEY:
        /* 覆盖 Linux Secret Service / libsecret 3000ms 及 macOS Keychain 耗时上限。 */
        return 5000;
    case PROBE:
    case VERIFY_RESOURCE:
    case SELECT_RESOURCE:
    case IMPORT:
    case EXPORT:
    case RESTORE:
        return 10000;
    default:
        return 1500;
    }
}

#endif

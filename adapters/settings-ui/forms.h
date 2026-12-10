#ifndef CLOUDLEAF_SETTINGS_FORMS_H
#define CLOUDLEAF_SETTINGS_FORMS_H

#include <stdbool.h>

typedef enum { INPUT, USER, RESOURCES, TRANSLATION, DEFINITIONS, TAB_COUNT } Tab;
typedef enum { TEXT, NUMBER, CHECK, OPTIONS, SECRET, FILE_PATH, ENTRY_SELECT } Kind;
typedef enum {
    SCHEME, CORRECTION, MIXED_INPUT, CANDIDATE_PAGE_SIZE, MAX_CANDIDATES, PUNCTUATION,
    CANDIDATE_ANNOTATIONS, CANDIDATE_DEFINITIONS, CANDIDATE_SHORTCUT, SELECTION_SHORTCUT,
    FUZZY_ZHZ, FUZZY_CHC, FUZZY_SHS, FUZZY_NL, FUZZY_INING, FUZZY_ENENG, FUZZY_ANANG,
    QUERY, ENTRY, WORD, PINYIN, BACKUP, LEARNING,
    RESOURCE_SLOT, RESOURCE_PATH, RESOURCE_SHA,
    PROVIDER, DIRECTION, ENDPOINT, MODEL, CONNECT_TIMEOUT, TOTAL_TIMEOUT, CACHE_ENABLED,
    NETWORK_ENABLED, LOOPBACK_HTTP, DICTIONARY_PATH, OFFLINE_CATALOG, OFFLINE_GLOSSARY, API_KEY,
    DEFINITION_TERM, ENGLISH, DEFINITION_PATH, DEFINITION_SHA, FIELD_COUNT
} Field;

typedef struct { const char *value; const char *label; } Option;
typedef struct {
    Tab tab;
    const char *key;
    const char *label;
    Kind kind;
    const Option *options;
} FieldSpec;

static const char *const tabs[] = {"输入", "用户词典", "资源", "翻译", "双语释义"};
static const Option schemes[] = {{"full", "全拼"}, {"abbreviated", "简拼"}, {"xiaohe", "小鹤双拼"}, {NULL, NULL}};
static const Option punctuation[] = {{"chinese", "中文标点"}, {"ascii", "半角标点"}, {NULL, NULL}};
static const Option slots[] = {{"base", "基础词库"}, {"supplement", "补充词库"}, {NULL, NULL}};
static const Option providers[] = {{"dictionary", "本地词典"}, {"offline_model", "离线模型"}, {"online", "自定义在线 API"}, {"local_service", "本机回环服务"}, {NULL, NULL}};
static const Option directions[] = {{"chinese_english", "中译英"}, {"english_chinese", "英译中"}, {"auto_english", "自动识别 → 英文"}, {"auto_chinese", "自动识别 → 中文"}, {NULL, NULL}};

static const FieldSpec fields[] = {
    [SCHEME] = {INPUT, "scheme", "拼音方案", OPTIONS, schemes},
    [CORRECTION] = {INPUT, "correction", "纠错", CHECK, NULL},
    [MIXED_INPUT] = {INPUT, "mixed_input", "中英混排", CHECK, NULL},
    [CANDIDATE_PAGE_SIZE] = {INPUT, "page_size", "每页候选数", NUMBER, NULL},
    [MAX_CANDIDATES] = {INPUT, "max_candidates", "最多候选数", NUMBER, NULL},
    [PUNCTUATION] = {INPUT, "punctuation", "标点宽度", OPTIONS, punctuation},
    [CANDIDATE_ANNOTATIONS] = {INPUT, "candidate_annotations", "候选静态注释", CHECK, NULL},
    [CANDIDATE_DEFINITIONS] = {INPUT, "candidate_definitions", "候选释义", CHECK, NULL},
    [CANDIDATE_SHORTCUT] = {INPUT, "candidate_shortcut", "候选翻译快捷字母（Ctrl+Alt+Shift，留空关闭）", TEXT, NULL},
    [SELECTION_SHORTCUT] = {INPUT, "selection_shortcut", "选区翻译快捷字母（Ctrl+Alt+Shift，留空关闭）", TEXT, NULL},
    [FUZZY_ZHZ] = {INPUT, "zh_z", "模糊音 zh / z", CHECK, NULL},
    [FUZZY_CHC] = {INPUT, "ch_c", "模糊音 ch / c", CHECK, NULL},
    [FUZZY_SHS] = {INPUT, "sh_s", "模糊音 sh / s", CHECK, NULL},
    [FUZZY_NL] = {INPUT, "n_l", "模糊音 n / l", CHECK, NULL},
    [FUZZY_INING] = {INPUT, "in_ing", "模糊音 in / ing", CHECK, NULL},
    [FUZZY_ENENG] = {INPUT, "en_eng", "模糊音 en / eng", CHECK, NULL},
    [FUZZY_ANANG] = {INPUT, "an_ang", "模糊音 an / ang", CHECK, NULL},
    [QUERY] = {USER, "text", "搜索中文或拼音", TEXT, NULL},
    [ENTRY] = {USER, "id", "当前页词条", ENTRY_SELECT, NULL},
    [WORD] = {USER, "text", "词条正文", TEXT, NULL},
    [PINYIN] = {USER, "pinyin", "拼音", TEXT, NULL},
    [BACKUP] = {USER, "backup", "要恢复的备份代次", NUMBER, NULL},
    [LEARNING] = {USER, "enabled", "允许学习（需宿主证实写入）", CHECK, NULL},
    [RESOURCE_SLOT] = {RESOURCES, "slot", "资源位", OPTIONS, slots},
    [RESOURCE_PATH] = {RESOURCES, "path", "词库文件", FILE_PATH, NULL},
    [RESOURCE_SHA] = {RESOURCES, "sha256", "已核验 SHA-256", TEXT, NULL},
    [PROVIDER] = {TRANSLATION, "provider", "提供者", OPTIONS, providers},
    [DIRECTION] = {TRANSLATION, "direction", "默认方向", OPTIONS, directions},
    [ENDPOINT] = {TRANSLATION, "endpoint", "API Endpoint", TEXT, NULL},
    [MODEL] = {TRANSLATION, "model", "模型名称", TEXT, NULL},
    [CONNECT_TIMEOUT] = {TRANSLATION, "connect_timeout_secs", "连接超时（秒）", NUMBER, NULL},
    [TOTAL_TIMEOUT] = {TRANSLATION, "total_timeout_secs", "总超时（秒）", NUMBER, NULL},
    [CACHE_ENABLED] = {TRANSLATION, "cache_enabled", "内存缓存", CHECK, NULL},
    [NETWORK_ENABLED] = {TRANSLATION, "network_enabled", "开启网络提供者", CHECK, NULL},
    [LOOPBACK_HTTP] = {TRANSLATION, "allow_loopback_http", "允许本机 HTTP", CHECK, NULL},
    [DICTIONARY_PATH] = {TRANSLATION, "dictionary_path", "本地词典 catalog.json", FILE_PATH, NULL},
    [OFFLINE_CATALOG] = {TRANSLATION, "offline_catalog", "离线模型目录的 catalog.json", FILE_PATH, NULL},
    [OFFLINE_GLOSSARY] = {TRANSLATION, "offline_glossary", "离线术语表", FILE_PATH, NULL},
    [API_KEY] = {TRANSLATION, NULL, "API Key", SECRET, NULL},
    [DEFINITION_TERM] = {DEFINITIONS, "text", "词语或短语", TEXT, NULL},
    [ENGLISH] = {DEFINITIONS, "english", "英文原始义项精确反查", CHECK, NULL},
    [DEFINITION_PATH] = {DEFINITIONS, "path", "研究释义索引", FILE_PATH, NULL},
    [DEFINITION_SHA] = {DEFINITIONS, "sha256", "索引 SHA-256", TEXT, NULL},
};

typedef enum {
    SAVE_INPUT, REFRESH, SEARCH, PREVIOUS, NEXT,
    ADD, EDIT, DELETE_ENTRY, ENABLE_ENTRY, DISABLE_ENTRY, IMPORT, EXPORT, RESTORE,
    SAVE_LEARNING, CLEAR_LEARNING, VERIFY_RESOURCE, SELECT_RESOURCE,
    ENABLE_SUPPLEMENT, DISABLE_SUPPLEMENT, ROLLBACK_RESOURCE,
    SAVE_TRANSLATION, QUERY_KEY, SAVE_KEY, DELETE_KEY, PROBE,
    DEFINE, COPY_DEFINITION, APPLY_SOURCE, DISABLE_SOURCE, BUTTON_COUNT
} Button;

typedef struct { Tab tab; const char *label; const char *confirm; } ButtonSpec;
static const ButtonSpec buttons[] = {
    [SAVE_INPUT] = {INPUT, "保存输入设置", NULL},
    [REFRESH] = {INPUT, "重新读取输入设置与词库", NULL},
    [SEARCH] = {USER, "搜索", NULL},
    [PREVIOUS] = {USER, "上一页", NULL},
    [NEXT] = {USER, "下一页", NULL},
    [ADD] = {USER, "添加", NULL},
    [EDIT] = {USER, "保存词条修改", NULL},
    [DELETE_ENTRY] = {USER, "删除词条", "确定删除当前选中的词条？"},
    [ENABLE_ENTRY] = {USER, "启用词条", NULL},
    [DISABLE_ENTRY] = {USER, "停用词条", NULL},
    [IMPORT] = {USER, "从文件导入", NULL},
    [EXPORT] = {USER, "导出到文件", NULL},
    [RESTORE] = {USER, "恢复指定备份", "确定从所填代次恢复词库？"},
    [SAVE_LEARNING] = {USER, "保存学习设置", NULL},
    [CLEAR_LEARNING] = {USER, "清除学习", "确定永久清除词库学习记录？"},
    [VERIFY_RESOURCE] = {RESOURCES, "校验文件", NULL},
    [SELECT_RESOURCE] = {RESOURCES, "应用资源", NULL},
    [ENABLE_SUPPLEMENT] = {RESOURCES, "启用补充层", "确定显式启用研究补充词库？"},
    [DISABLE_SUPPLEMENT] = {RESOURCES, "停用补充层", NULL},
    [ROLLBACK_RESOURCE] = {RESOURCES, "回退资源位", "确定恢复选中资源位的上一版本？"},
    [SAVE_TRANSLATION] = {TRANSLATION, "应用翻译配置", NULL},
    [QUERY_KEY] = {TRANSLATION, "查询密钥状态", NULL},
    [SAVE_KEY] = {TRANSLATION, "安全保存密钥", NULL},
    [DELETE_KEY] = {TRANSLATION, "删除密钥", "确定删除当前已应用端点的密钥？"},
    [PROBE] = {TRANSLATION, "测试连接", "允许向当前已应用的端点发送一次固定探测短句“Cloudleaf connectivity check.”？"},
    [DEFINE] = {DEFINITIONS, "查询释义", NULL},
    [COPY_DEFINITION] = {DEFINITIONS, "复制释义", NULL},
    [APPLY_SOURCE] = {DEFINITIONS, "启用研究释义来源", "确定启用该研究释义索引？"},
    [DISABLE_SOURCE] = {DEFINITIONS, "停用候选释义来源", NULL},
};

static const char *const credential_values[] = {"saved", "missing", "unavailable", "denied", "locked", "checking", "unknown", NULL};
static const char *const credential_labels[] = {"已保存", "未保存", "不可用", "访问被拒绝", "需要解锁", "查询中", "请查询已应用端点", NULL};

#endif

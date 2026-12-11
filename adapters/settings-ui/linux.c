#define _POSIX_C_SOURCE 200809L
#define GDK_VERSION_MIN_REQUIRED GDK_VERSION_4_0
#define GDK_VERSION_MAX_ALLOWED GDK_VERSION_4_0
#include <errno.h>
#include <gtk/gtk.h>
#include <json-glib/json-glib.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "bridge.h"
#include "clipboard_preview_protocol.h"
#include "request.h"

typedef struct {
    GtkApplication *application;
    GtkWindow *window;
    GtkWidget *field[FIELD_COUNT];
    GtkLabel *notice[TAB_COUNT];
    GtkLabel *fault;
    GtkTextBuffer *definition;
    CloudleafSettings connection;
    JsonNode *snapshot;
    const char *executable;
    guint polling;
    gboolean smoke;
    int smoke_exit;
} Settings;

typedef struct { Settings *ui; JsonBuilder *json; } Build;

static JsonObject *obj(JsonObject *parent, const char *key) {
    JsonNode *value = parent ? json_object_get_member(parent, key) : NULL;
    return value && JSON_NODE_HOLDS_OBJECT(value) ? json_node_get_object(value) : NULL;
}

static JsonArray *arr(JsonObject *parent, const char *key) {
    JsonNode *value = parent ? json_object_get_member(parent, key) : NULL;
    return value && JSON_NODE_HOLDS_ARRAY(value) ? json_node_get_array(value) : NULL;
}

static const char *string(JsonObject *parent, const char *key) {
    JsonNode *value = parent ? json_object_get_member(parent, key) : NULL;
    return value && json_node_get_value_type(value) == G_TYPE_STRING ? json_node_get_string(value) : "";
}

static gint64 number(JsonObject *parent, const char *key, gint64 fallback) {
    JsonNode *value = parent ? json_object_get_member(parent, key) : NULL;
    return value && json_node_get_value_type(value) == G_TYPE_INT64 ? json_node_get_int(value) : fallback;
}

static gboolean checked(JsonObject *parent, const char *key) {
    JsonNode *value = parent ? json_object_get_member(parent, key) : NULL;
    return value && json_node_get_value_type(value) == G_TYPE_BOOLEAN && json_node_get_boolean(value);
}

static JsonObject *current(const Settings *ui) {
    return ui->snapshot ? json_node_get_object(ui->snapshot) : NULL;
}

static JsonObject *selected_entry(Settings *ui) {
    JsonArray *entries = arr(obj(current(ui), "user"), "entries");
    const guint row = gtk_drop_down_get_selected(GTK_DROP_DOWN(ui->field[ENTRY]));
    if (!entries || row >= json_array_get_length(entries)) return NULL;
    return json_array_get_object_element(entries, row);
}

static const char *field_text(void *state, Field field) {
    Settings *ui = ((Build *)state)->ui;
    if (field == ENTRY) return string(selected_entry(ui), "id");
    if (fields[field].kind == OPTIONS) {
        const guint value = gtk_drop_down_get_selected(GTK_DROP_DOWN(ui->field[field]));
        for (guint index = 0; fields[field].options[index].value; ++index) {
            if (index == value) return fields[field].options[index].value;
        }
        return "";
    }
    return gtk_editable_get_text(GTK_EDITABLE(ui->field[field]));
}

static int64_t field_number(void *state, Field field) {
    const char *text = field_text(state, field);
    char *end = NULL;
    const gint64 value = g_ascii_strtoll(text, &end, 10);
    return end != text && !*end && value >= 0 ? value : 0;
}

static bool field_checked(void *state, Field field) {
    return gtk_check_button_get_active(GTK_CHECK_BUTTON(((Build *)state)->ui->field[field]));
}

static JsonBuilder *member(void *state, const char *key) {
    JsonBuilder *builder = ((Build *)state)->json;
    if (key) json_builder_set_member_name(builder, key);
    return builder;
}

static void begin_object(void *s, const char *k) { json_builder_begin_object(member(s, k)); }
static void end_object(void *s) { json_builder_end_object(member(s, NULL)); }
static void begin_array(void *s, const char *k) { json_builder_begin_array(member(s, k)); }
static void end_array(void *s) { json_builder_end_array(member(s, NULL)); }
static void put_text(void *s, const char *k, const char *v) { json_builder_add_string_value(member(s, k), v); }
static void put_number(void *s, const char *k, int64_t v) { json_builder_add_int_value(member(s, k), v); }
static void put_bool(void *s, const char *k, bool v) { json_builder_add_boolean_value(member(s, k), v); }
static void put_null(void *s, const char *k) { json_builder_add_null_value(member(s, k)); }

static void set_fields(Settings *ui, JsonObject *source, Field first, Field last) {
    for (Field field = first; field <= last; ++field) {
        const FieldSpec spec = fields[field];
        if (spec.kind == CHECK) {
            gtk_check_button_set_active(GTK_CHECK_BUTTON(ui->field[field]), checked(source, spec.key));
        } else if (spec.kind == NUMBER) {
            char value[24];
            g_snprintf(value, sizeof(value), "%" G_GINT64_FORMAT, number(source, spec.key, 0));
            gtk_editable_set_text(GTK_EDITABLE(ui->field[field]), value);
        } else if (spec.kind == OPTIONS) {
            for (guint index = 0; spec.options[index].value; ++index) {
                if (!strcmp(spec.options[index].value, string(source, spec.key))) {
                    gtk_drop_down_set_selected(GTK_DROP_DOWN(ui->field[field]), index);
                    break;
                }
            }
        } else {
            gtk_editable_set_text(GTK_EDITABLE(ui->field[field]), string(source, spec.key));
        }
    }
}

static const char *credential_label(const char *code) {
    for (size_t i = 0; credential_values[i]; ++i) {
        if (!strcmp(credential_values[i], code)) return credential_labels[i];
    }
    return "不可用";
}

static void entry_selected(GObject *caller, GParamSpec *property, gpointer data) {
    (void)caller;
    (void)property;
    Settings *ui = data;
    JsonObject *item = selected_entry(ui);
    gtk_editable_set_text(GTK_EDITABLE(ui->field[WORD]), string(item, "text"));
    gtk_editable_set_text(GTK_EDITABLE(ui->field[PINYIN]), string(item, "pinyin"));
}

static void render_input(Settings *ui, JsonObject *root, JsonObject *old, gboolean refresh) {
    const gint64 revision = number(obj(root, "input"), "revision", 0);
    if (number(root, "input_serial", 0) != number(old, "input_serial", -1) || refresh) {
        JsonObject *input = obj(root, "input");
        set_fields(ui, input, SCHEME, CANDIDATE_DEFINITIONS);
        JsonObject *keys = obj(input, "translation_shortcuts");
        gtk_editable_set_text(GTK_EDITABLE(ui->field[CANDIDATE_SHORTCUT]), string(keys, "candidate"));
        gtk_editable_set_text(GTK_EDITABLE(ui->field[SELECTION_SHORTCUT]), string(keys, "selection"));
        JsonArray *fuzzy = arr(input, "fuzzy_pairs");
        for (Field field = FUZZY_ZHZ; field <= FUZZY_ANANG; ++field) {
            gboolean selected = FALSE;
            for (guint i = 0; fuzzy && i < json_array_get_length(fuzzy); ++i) {
                if (!strcmp(fields[field].key, json_array_get_string_element(fuzzy, i))) selected = TRUE;
            }
            gtk_check_button_set_active(GTK_CHECK_BUTTON(ui->field[field]), selected);
        }
    }
    g_autoptr(GString) status = g_string_new(string(root, "input_notice"));
    g_string_append_printf(status, "\n磁盘修订：%" G_GINT64_FORMAT "\n%s", revision, string(root, "input_host_notice"));
    JsonArray *hosts = arr(root, "input_hosts");
    for (guint i = 0; hosts && i < json_array_get_length(hosts); ++i) {
        JsonObject *host = json_array_get_object_element(hosts, i);
        const gint64 pending = number(host, "pending_revision", 0);
        g_string_append_printf(status,
            "\n宿主 %s · PID %" G_GINT64_FORMAT " · 活动 %" G_GINT64_FORMAT " · 待应用 %" G_GINT64_FORMAT
            "\n%s %s\n资源 %s", string(host, "host_id"), number(host, "pid", 0),
            number(host, "active_revision", 0), pending, string(host, "status"), string(host, "reason"),
            string(host, "resource"));
    }
    gtk_label_set_text(ui->notice[INPUT], status->str);
}

static void render_user(Settings *ui, JsonObject *root, JsonObject *old, gboolean refresh) {
    JsonObject *user = obj(root, "user");
    JsonObject *previous = obj(old, "user");
    JsonArray *entries = arr(user, "entries");
    const gint64 generation = number(user, "generation", -1);
    const gboolean same_generation = generation == number(previous, "generation", -2);
    gboolean changed = !same_generation || refresh;
    JsonNode *current_entries = user ? json_object_get_member(user, "entries") : NULL;
    JsonNode *previous_entries = previous ? json_object_get_member(previous, "entries") : NULL;
    if (current_entries && (!previous_entries || !json_node_equal(current_entries, previous_entries))) changed = TRUE;
    if (changed) {
        g_autoptr(GtkStringList) list = gtk_string_list_new(NULL);
        GtkDropDown *dropdown = GTK_DROP_DOWN(ui->field[ENTRY]);
        g_signal_handlers_block_by_func(dropdown, entry_selected, ui);
        for (guint i = 0; entries && i < json_array_get_length(entries); ++i) {
            JsonObject *entry = json_array_get_object_element(entries, i);
            g_autofree char *label = g_strdup_printf("%s  ·  %s  ·  %s", string(entry, "text"), string(entry, "pinyin"),
                                                    checked(entry, "enabled") ? "启用" : "停用");
            gtk_string_list_append(list, label);
        }
        gtk_drop_down_set_model(dropdown, G_LIST_MODEL(list));
        gtk_drop_down_set_selected(dropdown, GTK_INVALID_LIST_POSITION);
        g_signal_handlers_unblock_by_func(dropdown, entry_selected, ui);
        if (!same_generation || refresh) {
            gtk_check_button_set_active(GTK_CHECK_BUTTON(ui->field[LEARNING]), checked(user, "learning"));
        }
    }
    g_autoptr(GString) status = g_string_new(string(user, "notice"));
    g_string_append_printf(status, "\n代次 %" G_GINT64_FORMAT " · 第 %" G_GINT64_FORMAT " / %" G_GINT64_FORMAT
                           " 页 · %" G_GINT64_FORMAT " 项", generation, number(user, "page", 0) + 1,
                           number(user, "pages", 1), number(user, "matches", 0));
    if (checked(user, "needs_refresh")) g_string_append(status, "\n请重新读取词库后再编辑。");
    g_string_append(status, "\n可用备份：");
    JsonArray *backups = arr(user, "backups");
    for (guint i = 0; backups && i < json_array_get_length(backups); ++i) {
        g_string_append_printf(status, " %" G_GINT64_FORMAT, json_array_get_int_element(backups, i));
    }
    gtk_label_set_text(ui->notice[USER], status->str);
}

static void render_resources(Settings *ui, JsonObject *root) {
    JsonObject *resources = obj(root, "resources");
    g_autoptr(GString) status = g_string_new(string(root, "resource_notice"));
    g_string_append_printf(status, "\n期望修订 %" G_GINT64_FORMAT " · 补充层 %s",
                           number(resources, "revision", 0), checked(resources, "supplement_enabled") ? "启用" : "停用");
    for (size_t i = 0; i < 2; ++i) {
        JsonObject *artifact = obj(resources, slots[i].value);
        JsonArray *verified = arr(root, "verify_notice");
        const char *notice = verified && i < json_array_get_length(verified) ? json_array_get_string_element(verified, (guint)i) : "";
        g_string_append_printf(status, "\n%s：%s\n期望 SHA：%s\n%s", slots[i].label,
                               string(artifact, "path"), string(artifact, "sha256"), notice);
    }
    JsonArray *hosts = arr(root, "resource_hosts");
    if (!hosts || !json_array_get_length(hosts)) g_string_append(status, "\n未收到存活宿主回执");
    for (guint i = 0; hosts && i < json_array_get_length(hosts); ++i) {
        JsonObject *host = json_array_get_object_element(hosts, i);
        g_string_append_printf(status,
            "\n%s · PID %" G_GINT64_FORMAT " · 活动修订 %" G_GINT64_FORMAT " / 期望 %" G_GINT64_FORMAT
            "\n%s %s\n基础 SHA：%s\n补充 SHA：%s\n快照 SHA：%s\n用户词库代次 %" G_GINT64_FORMAT " %s",
            string(host, "host_id"), number(host, "pid", 0), number(host, "revision", 0),
            number(host, "desired_revision", 0), string(host, "status"), string(host, "error"),
            string(host, "base"), string(host, "supplement"), string(host, "snapshot"),
            number(host, "user_generation", 0), string(host, "user_error"));
    }
    g_string_append(status, "\n超出热切换预算时，请收尾输入，关闭并重新打开宿主。");
    gtk_label_set_text(ui->notice[RESOURCES], status->str);
}

static void render(Settings *ui, JsonNode *previous, Button button) {
    JsonObject *root = current(ui);
    JsonObject *old = previous ? json_node_get_object(previous) : NULL;
    const gboolean refresh = button == REFRESH;
    render_input(ui, root, old, refresh);
    render_user(ui, root, old, refresh);
    render_resources(ui, root);
    JsonObject *translation = obj(root, "translation");
    if (number(root, "translation_serial", 0) != number(old, "translation_serial", -1) || refresh) {
        set_fields(ui, translation, PROVIDER, OFFLINE_GLOSSARY);
    }
    g_autofree char *status = g_strdup_printf("%s\n已应用端点：%s\n凭据：%s", string(root, "translation_notice"),
        string(translation, "endpoint"), credential_label(string(root, "credential")));
    gtk_label_set_text(ui->notice[TRANSLATION], status);
    JsonObject *source = obj(root, "definition_source");
    if (!old || refresh || button == APPLY_SOURCE || button == DISABLE_SOURCE) {
        set_fields(ui, source, DEFINITION_PATH, DEFINITION_SHA);
    }
    JsonObject *definition = obj(root, "definition");
    if (strcmp(string(definition, "text"), string(obj(old, "definition"), "text"))) {
        gtk_text_buffer_set_text(ui->definition, string(definition, "text"), -1);
    }
    gtk_label_set_text(ui->notice[DEFINITIONS], string(definition, "notice"));
}

static gboolean exchange(Settings *ui, Button button, const char *path) {
    JsonObject *root = current(ui);
    JsonObject *translation = obj(root, "translation");
    FormState state = {
        .input_revision = number(obj(root, "input"), "revision", 1),
        .user_generation = number(obj(root, "user"), "generation", -1),
        .user_page = number(obj(root, "user"), "page", 0),
        .resource_revision = number(obj(root, "resources"), "revision", 0),
        .translation_revision = number(translation, "revision", 1), .path = path,
    };
    g_autoptr(JsonBuilder) builder = json_builder_new();
    Build build = {.ui = ui, .json = builder};
    if (button >= QUERY_KEY && button <= PROBE &&
        (strcmp(field_text(&build, ENDPOINT), string(translation, "endpoint")) ||
         strcmp(field_text(&build, PROVIDER), string(translation, "provider")))) {
        gtk_label_set_text(ui->fault, "端点或提供者已编辑，请先应用翻译设置。");
        return FALSE;
    }
    g_autofree char *secret = NULL;
    size_t length = 0;
    if (button == SAVE_KEY) {
        const char *value = field_text(&build, API_KEY);
        length = strlen(value);
        if (!length || length > CL_SECRET_LIMIT) {
            gtk_label_set_text(ui->fault, "请输入有效长度的密钥。");
            return FALSE;
        }
        secret = g_strdup(value);
        gtk_editable_set_text(GTK_EDITABLE(ui->field[API_KEY]), "");
    }
    form_request((FormRequest){&build, field_text, field_number, field_checked,
        begin_object, end_object, begin_array, end_array, put_text, put_number, put_bool, put_null}, button, state);
    g_autoptr(JsonNode) document = json_builder_get_root(builder);
    g_autoptr(JsonGenerator) generator = json_generator_new();
    json_generator_set_root(generator, document);
    gsize size;
    g_autofree char *command = json_generator_to_data(generator, &size);
    g_autofree char *reply = cloudleaf_settings_exchange_timeout(
        &ui->connection, command, size, secret, length, form_request_timeout_ms(button));
    if (secret) cloudleaf_settings_clear(secret, length);
    g_autoptr(JsonParser) parser = json_parser_new();
    if (!reply || !json_parser_load_from_data(parser, reply, -1, NULL) ||
        !JSON_NODE_HOLDS_OBJECT(json_parser_get_root(parser)) ||
        number(json_node_get_object(json_parser_get_root(parser)), "version", 0) != 1) {
        gtk_label_set_text(
            ui->fault,
            ui->connection.last_timed_out
                ? "后台操作等待超时，已断开旧连接防止重复执行或结果错位；请核对实际状态后重新打开设置中心。"
                : "设置后台不可用，请重新打开设置中心。");
        cloudleaf_settings_close(&ui->connection);
        return FALSE;
    }
    g_autoptr(JsonNode) previous = ui->snapshot;
    ui->snapshot = json_node_ref(json_parser_get_root(parser));
    const char *fault = string(current(ui), "fault");
    if (*fault || button != BUTTON_COUNT) gtk_label_set_text(ui->fault, fault);
    render(ui, previous, button);
    return !*fault;
}

static guint tagged(gpointer object) {
    return GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(object), "cloudleaf-field"));
}

static void file_chosen(GtkNativeDialog *dialog, int result, Settings *ui) {
    if (result == GTK_RESPONSE_ACCEPT) {
        g_autoptr(GFile) file = gtk_file_chooser_get_file(GTK_FILE_CHOOSER(dialog));
        g_autofree char *path = file ? g_file_get_path(file) : NULL;
        if (!path) {
            gtk_label_set_text(ui->fault, "请选择当前用户可访问的本地文件。");
        } else if (tagged(dialog) < FIELD_COUNT) {
            gtk_editable_set_text(GTK_EDITABLE(ui->field[tagged(dialog)]), path);
        } else {
            exchange(ui, (Button)(tagged(dialog) - FIELD_COUNT), path);
        }
    }
    g_object_unref(dialog);
}

static void choose(Settings *ui, guint tag, gboolean save) {
    GtkFileChooserNative *dialog = gtk_file_chooser_native_new(save ? "导出到本地文件" : "选择本地文件",
        ui->window, save ? GTK_FILE_CHOOSER_ACTION_SAVE : GTK_FILE_CHOOSER_ACTION_OPEN,
        save ? "导出" : "选择", "取消");
    g_object_set_data(G_OBJECT(dialog), "cloudleaf-field", GUINT_TO_POINTER(tag));
    g_signal_connect(dialog, "response", G_CALLBACK(file_chosen), ui);
    gtk_native_dialog_show(GTK_NATIVE_DIALOG(dialog));
}

static void choose_path(GtkButton *button, Settings *ui) {
    choose(ui, tagged(button), FALSE);
}

static void confirmed(GtkDialog *dialog, int result, Settings *ui) {
    if (result == GTK_RESPONSE_ACCEPT) exchange(ui, (Button)tagged(dialog), NULL);
    gtk_window_destroy(GTK_WINDOW(dialog));
}

static void clicked(GtkButton *control, Settings *ui) {
    const Button button = (Button)tagged(control);
    if (button == IMPORT || button == EXPORT) {
        choose(ui, FIELD_COUNT + button, button == EXPORT);
    } else if (button == COPY_DEFINITION) {
        const char *value = string(obj(current(ui), "definition"), "text");
        if (*value) {
            gdk_clipboard_set_text(gtk_widget_get_clipboard(GTK_WIDGET(ui->window)), value);
            gtk_label_set_text(ui->fault, "释义已交给剪贴板。");
        }
    } else if (buttons[button].confirm) {
        GtkWidget *dialog = gtk_message_dialog_new(ui->window, GTK_DIALOG_MODAL, GTK_MESSAGE_QUESTION,
                                                  GTK_BUTTONS_NONE, "%s", buttons[button].confirm);
        gtk_dialog_add_buttons(GTK_DIALOG(dialog), "取消", GTK_RESPONSE_CANCEL, "确认", GTK_RESPONSE_ACCEPT, NULL);
        g_object_set_data(G_OBJECT(dialog), "cloudleaf-field", GUINT_TO_POINTER(button));
        g_signal_connect(dialog, "response", G_CALLBACK(confirmed), ui);
        gtk_window_present(GTK_WINDOW(dialog));
    } else {
        exchange(ui, button, NULL);
    }
}

static GtkWidget *new_button(Button button, Settings *ui) {
    GtkWidget *control = gtk_button_new_with_label(buttons[button].label);
    g_object_set_data(G_OBJECT(control), "cloudleaf-field", GUINT_TO_POINTER(button));
    g_signal_connect(control, "clicked", G_CALLBACK(clicked), ui);
    return control;
}

static GtkWidget *new_field(Field field, Settings *ui) {
    const FieldSpec spec = fields[field];
    GtkWidget *widget;
    if (spec.kind == CHECK) {
        widget = gtk_check_button_new();
    } else if (spec.kind == OPTIONS || spec.kind == ENTRY_SELECT) {
        g_autoptr(GtkStringList) list = gtk_string_list_new(NULL);
        for (guint i = 0; spec.options && spec.options[i].value; ++i) {
            gtk_string_list_append(list, spec.options[i].label);
        }
        widget = gtk_drop_down_new(G_LIST_MODEL(g_steal_pointer(&list)), NULL);
        if (field == ENTRY) g_signal_connect(widget, "notify::selected", G_CALLBACK(entry_selected), ui);
    } else if (spec.kind == SECRET) {
        widget = gtk_password_entry_new();
    } else {
        widget = gtk_entry_new();
        gtk_entry_set_max_length(GTK_ENTRY(widget), spec.kind == NUMBER ? 19 : spec.kind == FILE_PATH ? 4096 : 2048);
        if (spec.kind == NUMBER) gtk_entry_set_input_purpose(GTK_ENTRY(widget), GTK_INPUT_PURPOSE_DIGITS);
    }
    gtk_widget_set_hexpand(widget, TRUE);
    ui->field[field] = widget;
    if (spec.kind != FILE_PATH) return widget;
    GtkWidget *box = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6);
    gtk_box_append(GTK_BOX(box), widget);
    GtkWidget *choose_button = gtk_button_new_with_label("选择…");
    g_object_set_data(G_OBJECT(choose_button), "cloudleaf-field", GUINT_TO_POINTER(field));
    g_signal_connect(choose_button, "clicked", G_CALLBACK(choose_path), ui);
    gtk_box_append(GTK_BOX(box), choose_button);
    return box;
}

static GtkWidget *tab(Settings *ui, Tab page) {
    GtkWidget *scroll = gtk_scrolled_window_new();
    gtk_widget_set_vexpand(scroll, TRUE);
    GtkWidget *box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 12);
    gtk_widget_set_margin_start(box, 20);
    gtk_widget_set_margin_end(box, 20);
    gtk_widget_set_margin_top(box, 16);
    gtk_widget_set_margin_bottom(box, 16);
    gtk_scrolled_window_set_child(GTK_SCROLLED_WINDOW(scroll), box);
    GtkWidget *grid = gtk_grid_new();
    gtk_grid_set_column_spacing(GTK_GRID(grid), 16);
    gtk_grid_set_row_spacing(GTK_GRID(grid), 6);
    gtk_box_append(GTK_BOX(box), grid);
    int row = 0;
    for (Field field = 0; field < FIELD_COUNT; ++field) {
        if (fields[field].tab != page) continue;
        GtkWidget *label = gtk_label_new(fields[field].label);
        gtk_label_set_xalign(GTK_LABEL(label), 0);
        gtk_widget_set_halign(label, GTK_ALIGN_START);
        GtkWidget *widget = new_field(field, ui);
        gtk_label_set_mnemonic_widget(GTK_LABEL(label), ui->field[field]);
        gtk_grid_attach(GTK_GRID(grid), label, 0, row, 1, 1);
        gtk_grid_attach(GTK_GRID(grid), widget, 1, row++, 1, 1);
    }
    GtkWidget *actions = gtk_flow_box_new();
    gtk_flow_box_set_column_spacing(GTK_FLOW_BOX(actions), 6);
    gtk_flow_box_set_row_spacing(GTK_FLOW_BOX(actions), 6);
    gtk_flow_box_set_min_children_per_line(GTK_FLOW_BOX(actions), 2);
    gtk_flow_box_set_selection_mode(GTK_FLOW_BOX(actions), GTK_SELECTION_NONE);
    for (Button button = 0; button < BUTTON_COUNT; ++button) {
        if (buttons[button].tab == page && button != REFRESH) {
            gtk_flow_box_insert(GTK_FLOW_BOX(actions), new_button(button, ui), -1);
        }
    }
    gtk_box_append(GTK_BOX(box), actions);
    ui->notice[page] = GTK_LABEL(gtk_label_new("正在读取…"));
    gtk_label_set_wrap(ui->notice[page], TRUE);
    gtk_label_set_selectable(ui->notice[page], TRUE);
    gtk_label_set_xalign(ui->notice[page], 0);
    gtk_box_append(GTK_BOX(box), GTK_WIDGET(ui->notice[page]));
    if (page == DEFINITIONS) {
        GtkWidget *definition = gtk_text_view_new();
        gtk_text_view_set_editable(GTK_TEXT_VIEW(definition), FALSE);
        gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(definition), GTK_WRAP_WORD_CHAR);
        gtk_widget_set_size_request(definition, -1, 130);
        ui->definition = gtk_text_view_get_buffer(GTK_TEXT_VIEW(definition));
        gtk_box_append(GTK_BOX(box), definition);
    }
    return scroll;
}

static gboolean tick(gpointer data) {
    Settings *ui = data;
    if (ui->connection.pid <= 0) return G_SOURCE_CONTINUE;
    exchange(ui, BUTTON_COUNT, NULL);
    return G_SOURCE_CONTINUE;
}

static gboolean smoke(gpointer data) {
    Settings *ui = data;
    ui->smoke_exit = !exchange(ui, REFRESH, NULL) || !GTK_IS_DROP_DOWN(ui->field[SCHEME]) ||
        !GTK_IS_PASSWORD_ENTRY(ui->field[API_KEY]) || !GTK_IS_DROP_DOWN(ui->field[ENTRY]);
    g_application_quit(G_APPLICATION(ui->application));
    return G_SOURCE_REMOVE;
}

static void activate(GtkApplication *application, Settings *ui) {
    ui->window = GTK_WINDOW(gtk_application_window_new(application));
    gtk_window_set_title(ui->window, "云笺设置");
    gtk_window_set_default_size(ui->window, 880, 750);
    GtkWidget *layout = gtk_box_new(GTK_ORIENTATION_VERTICAL, 8);
    gtk_window_set_child(ui->window, layout);
    GtkWidget *header = gtk_header_bar_new();
    gtk_window_set_titlebar(ui->window, header);
    gtk_header_bar_pack_end(GTK_HEADER_BAR(header), new_button(REFRESH, ui));
    ui->fault = GTK_LABEL(gtk_label_new(""));
    gtk_label_set_wrap(ui->fault, TRUE);
    gtk_box_append(GTK_BOX(layout), GTK_WIDGET(ui->fault));
    GtkWidget *notebook = gtk_notebook_new();
    gtk_widget_set_vexpand(notebook, TRUE);
    gtk_box_append(GTK_BOX(layout), notebook);
    for (Tab page = 0; page < TAB_COUNT; ++page) {
        gtk_notebook_append_page(GTK_NOTEBOOK(notebook), tab(ui, page), gtk_label_new(tabs[page]));
    }
    gtk_window_present(ui->window);
    if (cloudleaf_settings_open(&ui->connection, ui->executable)) {
        exchange(ui, BUTTON_COUNT, NULL);
        ui->polling = g_timeout_add(350, tick, ui);
    } else {
        gtk_label_set_text(ui->fault, "未找到可运行的云笺设置后台。");
    }
    if (ui->smoke) g_timeout_add(300, smoke, ui);
}

typedef struct {
    GtkWindow *window;
    GtkLabel *status;
    GtkWidget *copy_button;
    uint64_t task_id;
    char *text;
    gboolean verify_mode;
    gboolean copied;
} ClipboardPreview;

static int read_exact_stdin(uint8_t *buffer, size_t length, int timeout_ms) {
    size_t offset = 0;
    const gint64 deadline = g_get_monotonic_time() + (gint64)timeout_ms * 1000;
    while (offset < length) {
        const gint64 remaining_us = deadline - g_get_monotonic_time();
        if (remaining_us <= 0) return 0;
        const int wait_ms = (int)((remaining_us + 999) / 1000);
        struct pollfd item = {.fd = STDIN_FILENO, .events = POLLIN};
        const int ready = poll(&item, 1, wait_ms);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0) return 0;
        const ssize_t count = read(STDIN_FILENO, buffer + offset, length - offset);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) return 0;
        offset += (size_t)count;
    }
    return 1;
}

static int load_preview_frame(uint64_t *task_id, char **out_text) {
    uint8_t header[CL_CLIPBOARD_PREVIEW_HEADER_BYTES];
    uint32_t text_len = 0;
    if (!read_exact_stdin(header, sizeof(header), 2000) ||
        !cl_preview_decode_header(header, task_id, &text_len)) {
        return 0;
    }
    char *text = g_malloc((gsize)text_len + 1);
    if (!read_exact_stdin((uint8_t *)text, (size_t)text_len, 2000) ||
        memchr(text, 0, (size_t)text_len) != NULL ||
        !g_utf8_validate(text, (gssize)text_len, NULL)) {
        g_free(text);
        return 0;
    }
    text[text_len] = '\0';
    *out_text = text;
    return 1;
}

static void preview_copy_clicked(GtkButton *button, gpointer data) {
    (void)button;
    ClipboardPreview *preview = data;
    GdkClipboard *clipboard = gtk_widget_get_clipboard(GTK_WIDGET(preview->window));
    if (!clipboard || !preview->text || !*preview->text) {
        gtk_label_set_text(preview->status, "无法获取当前窗口剪贴板，请手动选中上方译文复制。");
        return;
    }
    /* 仅在用户显式点击后调用 GDK Clipboard API 写入本次译文，不读取原有剪贴板。 */
    gdk_clipboard_set_text(clipboard, preview->text);
    preview->copied = TRUE;
    gtk_label_set_text(preview->status, "已将译文交给系统剪贴板；粘贴完成后可关闭本窗口。");
}

static void preview_close_clicked(GtkButton *button, gpointer data) {
    (void)button;
    ClipboardPreview *preview = data;
    gtk_window_close(preview->window);
}

static gboolean preview_verify_trigger(gpointer data) {
    ClipboardPreview *preview = data;
    if (preview->copied) {
        return G_SOURCE_REMOVE;
    }
    g_signal_emit_by_name(preview->copy_button, "clicked");
    if (preview->copied) {
        GdkClipboard *clipboard = gtk_widget_get_clipboard(GTK_WIDGET(preview->window));
        if (clipboard) {
            gdk_display_sync(gdk_clipboard_get_display(clipboard));
        }
        fputs("preview-copied\n", stdout);
        fflush(stdout);
    }
    return G_SOURCE_REMOVE;
}

static void activate_preview(GtkApplication *application, gpointer data) {
    ClipboardPreview *preview = data;
    preview->window = GTK_WINDOW(gtk_application_window_new(application));
    gtk_window_set_title(preview->window, "云笺译文预览与复制");
    gtk_window_set_default_size(preview->window, 560, 340);

    GtkWidget *layout = gtk_box_new(GTK_ORIENTATION_VERTICAL, 10);
    gtk_widget_set_margin_start(layout, 16);
    gtk_widget_set_margin_end(layout, 16);
    gtk_widget_set_margin_top(layout, 14);
    gtk_widget_set_margin_bottom(layout, 14);
    gtk_window_set_child(preview->window, layout);

    g_autofree char *caption = g_strdup_printf(
        "当前图形会话不支持后台直接写入剪贴板（任务 #%" G_GUINT64_FORMAT "）。\n"
        "请核对下方译文后点击「复制译文」，或手动选择复制；不会自动粘贴或改动原文档。",
        (guint64)preview->task_id);
    GtkWidget *intro = gtk_label_new(caption);
    gtk_label_set_wrap(GTK_LABEL(intro), TRUE);
    gtk_label_set_xalign(GTK_LABEL(intro), 0);
    gtk_box_append(GTK_BOX(layout), intro);

    GtkWidget *scroll = gtk_scrolled_window_new();
    gtk_widget_set_vexpand(scroll, TRUE);
    GtkWidget *view = gtk_text_view_new();
    gtk_text_view_set_editable(GTK_TEXT_VIEW(view), FALSE);
    gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(view), GTK_WRAP_WORD_CHAR);
    gtk_text_buffer_set_text(gtk_text_view_get_buffer(GTK_TEXT_VIEW(view)), preview->text, -1);
    gtk_scrolled_window_set_child(GTK_SCROLLED_WINDOW(scroll), view);
    gtk_box_append(GTK_BOX(layout), scroll);

    preview->status = GTK_LABEL(gtk_label_new("等待用户点击「复制译文」（未改动系统剪贴板）。"));
    gtk_label_set_wrap(preview->status, TRUE);
    gtk_label_set_xalign(preview->status, 0);
    gtk_box_append(GTK_BOX(layout), GTK_WIDGET(preview->status));

    GtkWidget *actions = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
    gtk_widget_set_halign(actions, GTK_ALIGN_END);
    preview->copy_button = gtk_button_new_with_label("复制译文");
    g_signal_connect(preview->copy_button, "clicked", G_CALLBACK(preview_copy_clicked), preview);
    gtk_box_append(GTK_BOX(actions), preview->copy_button);
    GtkWidget *close_button = gtk_button_new_with_label("关闭");
    g_signal_connect(close_button, "clicked", G_CALLBACK(preview_close_clicked), preview);
    gtk_box_append(GTK_BOX(actions), close_button);
    gtk_box_append(GTK_BOX(layout), actions);

    gtk_window_present(preview->window);
    if (preview->verify_mode) {
        g_timeout_add(120, preview_verify_trigger, preview);
    }
}

static int run_clipboard_preview(char *program, gboolean verify_mode) {
    ClipboardPreview preview = {.verify_mode = verify_mode};
    if (!load_preview_frame(&preview.task_id, &preview.text)) {
        return 3;
    }
    GtkApplication *app = gtk_application_new("cn.cloudleaf.preview", G_APPLICATION_NON_UNIQUE);
    g_signal_connect(app, "activate", G_CALLBACK(activate_preview), &preview);
    char *app_argv[] = {program, NULL};
    const int result = g_application_run(G_APPLICATION(app), 1, app_argv);
    g_object_unref(app);
    g_free(preview.text);
    return result;
}

int main(int argc, char **argv) {
    if (argc == 2 && (!strcmp(argv[1], "--clipboard-preview") ||
                      !strcmp(argv[1], "--clipboard-preview-verify"))) {
        return run_clipboard_preview(argv[0], !strcmp(argv[1], "--clipboard-preview-verify"));
    }
    Settings ui = {.executable = argv[0], .smoke = argc == 2 && !strcmp(argv[1], "--smoke")};
    if (argc != 1 && !ui.smoke) return 2;
    ui.application = gtk_application_new("cn.cloudleaf.settings", G_APPLICATION_NON_UNIQUE);
    g_signal_connect(ui.application, "activate", G_CALLBACK(activate), &ui);
    const int result = g_application_run(G_APPLICATION(ui.application), 1, argv);
    if (ui.polling) g_source_remove(ui.polling);
    cloudleaf_settings_close(&ui.connection);
    g_clear_pointer(&ui.snapshot, json_node_unref);
    g_object_unref(ui.application);
    return result ? result : ui.smoke_exit;
}

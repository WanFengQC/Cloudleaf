#import <AppKit/AppKit.h>
#include <stdlib.h>

#include "bridge.h"
#include "request.h"

static NSString *text(const char *value) {
    return value ? [NSString stringWithUTF8String:value] ?: @"" : @"";
}

static NSDictionary *object(id value) {
    return [value isKindOfClass:NSDictionary.class] ? value : @{};
}

static NSArray *array(id value) {
    return [value isKindOfClass:NSArray.class] ? value : @[];
}

static NSString *string(id value) {
    return [value isKindOfClass:NSString.class] ? value : @"";
}

static int64_t number(id value, int64_t fallback) {
    return [value isKindOfClass:NSNumber.class] ? [value longLongValue] : fallback;
}

@interface Settings : NSObject <NSApplicationDelegate>
@property(nonatomic, copy) NSString *executable;
@property(nonatomic) BOOL smoke;
@property(nonatomic) int smokeExit;
- (const char *)fieldText:(Field)field;
- (int64_t)fieldNumber:(Field)field;
- (BOOL)fieldChecked:(Field)field;
@end

@interface JsonBuild : NSObject
@property(nonatomic, weak) Settings *ui;
@property(nonatomic, strong) NSMutableArray *containers;
@property(nonatomic, strong) NSDictionary *root;
- (void)add:(id)value key:(const char *)key;
@end

@implementation JsonBuild
- (void)add:(id)value key:(const char *)key {
    id container = self.containers.lastObject;
    if (key) {
        [(NSMutableDictionary *)container setObject:value forKey:text(key)];
    } else if (container) {
        [(NSMutableArray *)container addObject:value];
    } else {
        self.root = value;
    }
}
@end

static JsonBuild *builder(void *bridge) { return (__bridge JsonBuild *)bridge; }
static const char *field_text(void *s, Field f) { return [builder(s).ui fieldText:f]; }
static int64_t field_number(void *s, Field f) { return [builder(s).ui fieldNumber:f]; }
static bool field_checked(void *s, Field f) { return [builder(s).ui fieldChecked:f]; }
static void begin_object(void *s, const char *k) {
    NSMutableDictionary *value = [NSMutableDictionary dictionary];
    [builder(s) add:value key:k];
    [builder(s).containers addObject:value];
}
static void end_object(void *s) { [builder(s).containers removeLastObject]; }
static void begin_array(void *s, const char *k) {
    NSMutableArray *value = [NSMutableArray array];
    [builder(s) add:value key:k];
    [builder(s).containers addObject:value];
}
static void end_array(void *s) { [builder(s).containers removeLastObject]; }
static void put_text(void *s, const char *k, const char *v) { [builder(s) add:text(v) key:k]; }
static void put_number(void *s, const char *k, int64_t v) { [builder(s) add:@(v) key:k]; }
static void put_bool(void *s, const char *k, bool v) { [builder(s) add:@(v) key:k]; }
static void put_null(void *s, const char *k) { [builder(s) add:NSNull.null key:k]; }

@implementation Settings {
    CloudleafSettings _connection;
    NSWindow *_window;
    NSControl *_field[FIELD_COUNT];
    NSTextField *_notice[TAB_COUNT];
    NSTextField *_fault;
    NSTextView *_definition;
    NSTimer *_poller;
    NSDictionary *_snapshot;
}

- (NSDictionary *)selectedEntry {
    NSArray *entries = array(object(_snapshot[@"user"])[@"entries"]);
    const NSInteger index = [(NSPopUpButton *)_field[ENTRY] indexOfSelectedItem];
    return index >= 0 && (NSUInteger)index < entries.count ? object(entries[(NSUInteger)index]) : @{};
}

- (const char *)fieldText:(Field)field {
    if (field == ENTRY) return string([self selectedEntry][@"id"]).UTF8String;
    if (fields[field].kind == OPTIONS) {
        const NSInteger index = [(NSPopUpButton *)_field[field] indexOfSelectedItem];
        for (NSInteger i = 0; fields[field].options[i].value; ++i) {
            if (i == index) return fields[field].options[i].value;
        }
        return "";
    }
    return _field[field].stringValue.UTF8String;
}

- (int64_t)fieldNumber:(Field)field {
    NSScanner *parser = [NSScanner scannerWithString:_field[field].stringValue];
    long long value = 0;
    return [parser scanLongLong:&value] && parser.isAtEnd && value >= 0 ? value : 0;
}

- (BOOL)fieldChecked:(Field)field {
    return [(NSButton *)_field[field] state] == NSControlStateValueOn;
}

- (void)setFields:(NSDictionary *)source from:(Field)first to:(Field)last {
    for (Field field = first; field <= last; ++field) {
        const FieldSpec spec = fields[field];
        id value = source[text(spec.key)];
        if (spec.kind == CHECK) {
            [(NSButton *)_field[field] setState:number(value, 0) ? NSControlStateValueOn : NSControlStateValueOff];
        } else if (spec.kind == NUMBER) {
            _field[field].stringValue = [NSString stringWithFormat:@"%lld", (long long)number(value, 0)];
        } else if (spec.kind == OPTIONS) {
            for (NSInteger index = 0; spec.options[index].value; ++index) {
                if ([string(value) isEqualToString:text(spec.options[index].value)]) {
                    [(NSPopUpButton *)_field[field] selectItemAtIndex:index];
                    break;
                }
            }
        } else {
            _field[field].stringValue = string(value);
        }
    }
}

- (void)selectEntry:(id)sender {
    (void)sender;
    NSDictionary *entry = [self selectedEntry];
    _field[WORD].stringValue = string(entry[@"text"]);
    _field[PINYIN].stringValue = string(entry[@"pinyin"]);
}

- (void)renderInput:(NSDictionary *)previous refresh:(BOOL)refresh {
    NSDictionary *input = object(_snapshot[@"input"]);
    if (number(_snapshot[@"input_serial"], 0) != number(previous[@"input_serial"], -1) || refresh) {
        [self setFields:input from:SCHEME to:CANDIDATE_DEFINITIONS];
        NSDictionary *keys = object(input[@"translation_shortcuts"]);
        _field[CANDIDATE_SHORTCUT].stringValue = string(keys[@"candidate"]);
        _field[SELECTION_SHORTCUT].stringValue = string(keys[@"selection"]);
        NSArray *fuzzy = array(input[@"fuzzy_pairs"]);
        for (Field field = FUZZY_ZHZ; field <= FUZZY_ANANG; ++field) {
            [(NSButton *)_field[field] setState:[fuzzy containsObject:text(fields[field].key)] ?
                NSControlStateValueOn : NSControlStateValueOff];
        }
    }
    NSMutableString *status = [NSMutableString stringWithFormat:@"%@\n磁盘修订：%@\n%@",
        string(_snapshot[@"input_notice"]), input[@"revision"] ?: @0, string(_snapshot[@"input_host_notice"])];
    for (NSDictionary *host in array(_snapshot[@"input_hosts"])) {
        [status appendFormat:@"\n宿主 %@ · PID %@ · 活动 %@ · 待应用 %lld\n%@ %@\n资源 %@",
            host[@"host_id"], host[@"pid"], host[@"active_revision"], (long long)number(host[@"pending_revision"], 0),
            string(host[@"status"]), string(host[@"reason"]), string(host[@"resource"])];
    }
    _notice[INPUT].stringValue = status;
}

- (void)renderUser:(NSDictionary *)previous refresh:(BOOL)refresh {
    NSDictionary *user = object(_snapshot[@"user"]);
    NSDictionary *old = object(previous[@"user"]);
    const BOOL sameGeneration = [user[@"generation"] isEqual:old[@"generation"]];
    NSArray *entries = array(user[@"entries"]);
    if (!sameGeneration || refresh || ![entries isEqual:array(old[@"entries"])]) {
        NSPopUpButton *list = (NSPopUpButton *)_field[ENTRY];
        [list removeAllItems];
        for (NSDictionary *entry in entries) {
            [list addItemWithTitle:[NSString stringWithFormat:@"%@  ·  %@  ·  %@",
                string(entry[@"text"]), string(entry[@"pinyin"]), number(entry[@"enabled"], 0) ? @"启用" : @"停用"]];
        }
        [list selectItem:nil];
        if (!sameGeneration || refresh) {
            [(NSButton *)_field[LEARNING] setState:number(user[@"learning"], 0) ?
                NSControlStateValueOn : NSControlStateValueOff];
        }
    }
    NSMutableArray<NSString *> *backups = [NSMutableArray array];
    for (id backup in array(user[@"backups"])) [backups addObject:[backup description]];
    _notice[USER].stringValue = [NSString stringWithFormat:
        @"%@\n代次 %lld · 第 %lld / %lld 页 · %lld 项\n可用备份：%@%@",
        string(user[@"notice"]), (long long)number(user[@"generation"], -1), (long long)number(user[@"page"], 0) + 1,
        (long long)number(user[@"pages"], 1), (long long)number(user[@"matches"], 0), [backups componentsJoinedByString:@" "],
        number(user[@"needs_refresh"], 0) ? @"\n请重新读取词库后再编辑。" : @""];
}

- (void)renderResources {
    NSDictionary *resources = object(_snapshot[@"resources"]);
    NSMutableString *status = [NSMutableString stringWithFormat:@"%@\n期望修订 %lld · 补充层 %@",
        string(_snapshot[@"resource_notice"]), (long long)number(resources[@"revision"], 0),
        number(resources[@"supplement_enabled"], 0) ? @"启用" : @"停用"];
    NSArray *verification = array(_snapshot[@"verify_notice"]);
    for (size_t i = 0; i < 2; ++i) {
        NSDictionary *artifact = object(resources[text(slots[i].value)]);
        [status appendFormat:@"\n%s：%@\n期望 SHA：%@\n%@", slots[i].label, string(artifact[@"path"]),
            string(artifact[@"sha256"]), i < verification.count ? string(verification[i]) : @""];
    }
    NSArray *hosts = array(_snapshot[@"resource_hosts"]);
    if (!hosts.count) [status appendString:@"\n未收到存活宿主回执"];
    for (NSDictionary *host in hosts) {
        [status appendFormat:@"\n%@ · PID %@ · 活动修订 %@ / 期望 %@\n%@ %@\n基础 SHA：%@\n补充 SHA：%@"
            "\n快照 SHA：%@\n用户词库代次 %lld %@", host[@"host_id"], host[@"pid"], host[@"revision"],
            host[@"desired_revision"], string(host[@"status"]), string(host[@"error"]), string(host[@"base"]),
            string(host[@"supplement"]), string(host[@"snapshot"]), (long long)number(host[@"user_generation"], 0),
            string(host[@"user_error"])];
    }
    [status appendString:@"\n超出热切换预算时，请收尾输入，关闭并重新打开宿主。"];
    _notice[RESOURCES].stringValue = status;
}

- (void)render:(NSDictionary *)previous button:(Button)button {
    const BOOL refresh = button == REFRESH;
    [self renderInput:previous refresh:refresh];
    [self renderUser:previous refresh:refresh];
    [self renderResources];
    NSDictionary *translation = object(_snapshot[@"translation"]);
    if (number(_snapshot[@"translation_serial"], 0) != number(previous[@"translation_serial"], -1) || refresh) {
        [self setFields:translation from:PROVIDER to:OFFLINE_GLOSSARY];
    }
    NSString *credential = @"不可用";
    for (size_t i = 0; credential_values[i]; ++i) {
        if ([string(_snapshot[@"credential"]) isEqualToString:text(credential_values[i])]) {
            credential = text(credential_labels[i]);
            break;
        }
    }
    _notice[TRANSLATION].stringValue = [NSString stringWithFormat:@"%@\n已应用端点：%@\n凭据：%@",
        string(_snapshot[@"translation_notice"]), string(translation[@"endpoint"]), credential];
    if (!previous || refresh || button == APPLY_SOURCE || button == DISABLE_SOURCE) {
        [self setFields:object(_snapshot[@"definition_source"]) from:DEFINITION_PATH to:DEFINITION_SHA];
    }
    NSDictionary *definition = object(_snapshot[@"definition"]);
    _notice[DEFINITIONS].stringValue = string(definition[@"notice"]);
    NSString *result = string(definition[@"text"]);
    if (![_definition.string isEqualToString:result]) _definition.string = result;
}

- (BOOL)exchange:(Button)button path:(NSString *)path {
    NSDictionary *translation = object(_snapshot[@"translation"]);
    if (button >= QUERY_KEY && button <= PROBE &&
        (strcmp([self fieldText:ENDPOINT], string(translation[@"endpoint"]).UTF8String) ||
         strcmp([self fieldText:PROVIDER], string(translation[@"provider"]).UTF8String))) {
        _fault.stringValue = @"端点或提供者已编辑，请先应用翻译设置。";
        return NO;
    }
    FormState state = {
        .input_revision = number(object(_snapshot[@"input"])[@"revision"], 1),
        .user_generation = number(object(_snapshot[@"user"])[@"generation"], -1),
        .user_page = number(object(_snapshot[@"user"])[@"page"], 0),
        .resource_revision = number(object(_snapshot[@"resources"])[@"revision"], 0),
        .translation_revision = number(translation[@"revision"], 1), .path = path.UTF8String,
    };
    JsonBuild *build = [JsonBuild new];
    build.containers = [NSMutableArray array];
    build.ui = self;
    form_request((FormRequest){(__bridge void *)build, field_text, field_number, field_checked,
        begin_object, end_object, begin_array, end_array, put_text, put_number, put_bool, put_null}, button, state);
    NSData *packet = [NSJSONSerialization dataWithJSONObject:build.root options:0 error:NULL];
    char secret[CL_SECRET_LIMIT + 1] = {0};
    size_t length = 0;
    if (button == SAVE_KEY) {
        if (![_field[API_KEY].stringValue getCString:secret maxLength:sizeof(secret) encoding:NSUTF8StringEncoding] ||
            !(length = strlen(secret))) {
            cloudleaf_settings_clear(secret, sizeof(secret));
            _fault.stringValue = @"请输入有效长度的密钥。";
            return NO;
        }
        _field[API_KEY].stringValue = @"";
    }
    char *reply = cloudleaf_settings_exchange_timeout(
        &_connection, packet.bytes, packet.length, secret, length, form_request_timeout_ms(button));
    cloudleaf_settings_clear(secret, sizeof(secret));
    NSDictionary *parsed = reply ? object([NSJSONSerialization JSONObjectWithData:
        [NSData dataWithBytes:reply length:strlen(reply)] options:0 error:NULL]) : @{};
    free(reply);
    if (number(parsed[@"version"], 0) != 1) {
        _fault.stringValue = _connection.last_timed_out
            ? @"后台操作等待超时，已断开旧连接防止重复执行或结果错位；请核对实际状态后重新打开设置中心。"
            : @"设置后台不可用，请重新打开设置中心。";
        cloudleaf_settings_close(&_connection);
        return NO;
    }
    NSDictionary *previous = _snapshot;
    _snapshot = parsed;
    NSString *fault = string(parsed[@"fault"]);
    if (fault.length || button != BUTTON_COUNT) _fault.stringValue = fault;
    [self render:previous button:button];
    return !fault.length;
}

- (void)choosePath:(NSButton *)sender {
    const Field field = (Field)sender.tag;
    NSOpenPanel *picker = [NSOpenPanel openPanel];
    picker.canChooseDirectories = NO;
    picker.allowsMultipleSelection = NO;
    [picker beginSheetModalForWindow:_window completionHandler:^(NSModalResponse answer) {
        if (answer == NSModalResponseOK && picker.URL.isFileURL) self->_field[field].stringValue = picker.URL.path;
    }];
}

- (void)perform:(NSButton *)sender {
    const Button button = (Button)sender.tag;
    if (button == IMPORT || button == EXPORT) {
        NSSavePanel *picker = button == IMPORT ? [NSOpenPanel openPanel] : [NSSavePanel savePanel];
        [picker beginSheetModalForWindow:_window completionHandler:^(NSModalResponse answer) {
            if (answer == NSModalResponseOK && picker.URL.isFileURL) [self exchange:button path:picker.URL.path];
        }];
    } else if (button == COPY_DEFINITION) {
        NSString *value = string(object(_snapshot[@"definition"])[@"text"]);
        if (value.length) {
            NSPasteboard *pasteboard = [NSPasteboard generalPasteboard];
            [pasteboard clearContents];
            _fault.stringValue = [pasteboard setString:value forType:NSPasteboardTypeString] ?
                @"释义已复制。" : @"复制失败，释义仍保留。";
        }
    } else if (buttons[button].confirm) {
        NSAlert *alert = [NSAlert new];
        alert.messageText = text(buttons[button].confirm);
        [alert addButtonWithTitle:@"确认"];
        [alert addButtonWithTitle:@"取消"];
        [alert beginSheetModalForWindow:_window completionHandler:^(NSModalResponse answer) {
            if (answer == NSAlertFirstButtonReturn) [self exchange:button path:nil];
        }];
    } else {
        [self exchange:button path:nil];
    }
}

- (NSButton *)newButton:(Button)button {
    NSButton *control = [NSButton buttonWithTitle:text(buttons[button].label) target:self action:@selector(perform:)];
    control.tag = button;
    return control;
}

- (NSView *)newField:(Field)field {
    const FieldSpec spec = fields[field];
    NSControl *control;
    if (spec.kind == CHECK) {
        control = [NSButton checkboxWithTitle:@"" target:nil action:nil];
    } else if (spec.kind == OPTIONS || spec.kind == ENTRY_SELECT) {
        NSPopUpButton *picker = [[NSPopUpButton alloc] initWithFrame:NSZeroRect pullsDown:NO];
        for (size_t i = 0; spec.options && spec.options[i].value; ++i) {
            [picker addItemWithTitle:text(spec.options[i].label)];
        }
        if (field == ENTRY) {
            picker.target = self;
            picker.action = @selector(selectEntry:);
        }
        control = picker;
    } else if (spec.kind == SECRET) {
        control = [NSSecureTextField textFieldWithString:@""];
    } else {
        control = [NSTextField textFieldWithString:@""];
    }
    control.translatesAutoresizingMaskIntoConstraints = NO;
    if (spec.kind != CHECK) [control.widthAnchor constraintGreaterThanOrEqualToConstant:320].active = YES;
    _field[field] = control;
    if (spec.kind != FILE_PATH) return control;
    NSButton *choose = [NSButton buttonWithTitle:@"选择…" target:self action:@selector(choosePath:)];
    choose.tag = field;
    NSStackView *row = [NSStackView stackViewWithViews:@[control, choose]];
    row.orientation = NSUserInterfaceLayoutOrientationHorizontal;
    return row;
}

- (NSView *)newTab:(Tab)tab {
    NSScrollView *scroll = [NSScrollView new];
    scroll.hasVerticalScroller = YES;
    NSView *document = [NSView new];
    document.translatesAutoresizingMaskIntoConstraints = NO;
    scroll.documentView = document;
    NSStackView *body = [NSStackView new];
    body.orientation = NSUserInterfaceLayoutOrientationVertical;
    body.alignment = NSLayoutAttributeLeading;
    body.spacing = 10;
    body.translatesAutoresizingMaskIntoConstraints = NO;
    [document addSubview:body];
    [NSLayoutConstraint activateConstraints:@[
        [document.widthAnchor constraintEqualToAnchor:scroll.contentView.widthAnchor],
        [body.topAnchor constraintEqualToAnchor:document.topAnchor constant:14],
        [body.leadingAnchor constraintEqualToAnchor:document.leadingAnchor constant:16],
        [body.trailingAnchor constraintEqualToAnchor:document.trailingAnchor constant:-16],
        [body.bottomAnchor constraintEqualToAnchor:document.bottomAnchor constant:-14],
    ]];
    NSMutableArray *rows = [NSMutableArray array];
    for (Field field = 0; field < FIELD_COUNT; ++field) {
        if (fields[field].tab != tab) continue;
        NSTextField *label = [NSTextField labelWithString:text(fields[field].label)];
        NSView *input = [self newField:field];
        _field[field].accessibilityLabel = label.stringValue;
        [rows addObject:@[label, input]];
    }
    NSGridView *grid = [NSGridView gridViewWithViews:rows];
    grid.rowSpacing = 8;
    grid.columnSpacing = 14;
    [grid columnAtIndex:0].xPlacement = NSGridCellPlacementLeading;
    [body addArrangedSubview:grid];
    NSMutableArray *actionRow = [NSMutableArray array];
    for (Button button = 0; button < BUTTON_COUNT; ++button) {
        if (buttons[button].tab != tab || button == REFRESH) continue;
        [actionRow addObject:[self newButton:button]];
        if (actionRow.count == 3) {
            [body addArrangedSubview:[NSStackView stackViewWithViews:actionRow.copy]];
            [actionRow removeAllObjects];
        }
    }
    if (actionRow.count) [body addArrangedSubview:[NSStackView stackViewWithViews:actionRow]];
    _notice[tab] = [NSTextField wrappingLabelWithString:@"正在读取…"];
    _notice[tab].selectable = YES;
    [body addArrangedSubview:_notice[tab]];
    [_notice[tab].widthAnchor constraintLessThanOrEqualToAnchor:body.widthAnchor].active = YES;
    if (tab == DEFINITIONS) {
        NSScrollView *results = [NSTextView scrollableTextView];
        _definition = (NSTextView *)results.documentView;
        _definition.editable = NO;
        [body addArrangedSubview:results];
        [NSLayoutConstraint activateConstraints:@[
            [results.heightAnchor constraintEqualToConstant:180],
            [results.widthAnchor constraintEqualToAnchor:body.widthAnchor],
        ]];
    }
    return scroll;
}

- (void)tick:(NSTimer *)timer {
    (void)timer;
    if (_connection.pid > 0) [self exchange:BUTTON_COUNT path:nil];
}

- (void)completeSmoke:(NSTimer *)timer {
    (void)timer;
    self.smokeExit = (![self exchange:REFRESH path:nil] || ![_field[SCHEME] isKindOfClass:NSPopUpButton.class] ||
        ![_field[API_KEY] isKindOfClass:NSSecureTextField.class] || ![_field[ENTRY] isKindOfClass:NSPopUpButton.class]);
    [_poller invalidate];
    cloudleaf_settings_close(&_connection);
    [NSApp stop:nil];
    [NSApp postEvent:[NSEvent otherEventWithType:NSEventTypeApplicationDefined location:NSZeroPoint
        modifierFlags:0 timestamp:0 windowNumber:0 context:nil subtype:0 data1:0 data2:0] atStart:YES];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    _window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 900, 740)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    _window.title = @"云笺设置";
    _window.minSize = NSMakeSize(780, 470);
    _fault = [NSTextField wrappingLabelWithString:@""];
    NSStackView *header = [NSStackView stackViewWithViews:@[_fault, [self newButton:REFRESH]]];
    NSTabView *notebook = [NSTabView new];
    for (Tab page = 0; page < TAB_COUNT; ++page) {
        NSTabViewItem *item = [[NSTabViewItem alloc] initWithIdentifier:@(page)];
        item.label = text(tabs[page]);
        item.view = [self newTab:page];
        [notebook addTabViewItem:item];
    }
    NSStackView *contents = [NSStackView stackViewWithViews:@[header, notebook]];
    contents.edgeInsets = NSEdgeInsetsMake(10, 12, 10, 12);
    contents.orientation = NSUserInterfaceLayoutOrientationVertical;
    contents.alignment = NSLayoutAttributeWidth;
    _window.contentView = contents;
    NSMenu *menu = [NSMenu new];
    NSMenuItem *application = [NSMenuItem new];
    application.submenu = [NSMenu new];
    [application.submenu addItemWithTitle:@"关闭云笺设置" action:@selector(terminate:) keyEquivalent:@"q"];
    [menu addItem:application];
    NSApp.mainMenu = menu;
    [_window center];
    [_window makeKeyAndOrderFront:nil];
    [NSApp activate];
    if (cloudleaf_settings_open(&_connection, self.executable.fileSystemRepresentation)) {
        [self exchange:BUTTON_COUNT path:nil];
        _poller = [NSTimer scheduledTimerWithTimeInterval:0.35 target:self selector:@selector(tick:) userInfo:nil repeats:YES];
    } else {
        _fault.stringValue = @"未找到可运行的云笺设置后台。";
    }
    if (self.smoke) {
        [NSTimer scheduledTimerWithTimeInterval:0.3 target:self selector:@selector(completeSmoke:) userInfo:nil repeats:NO];
    }
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return YES;
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    (void)notification;
    [_poller invalidate];
    cloudleaf_settings_close(&_connection);
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        Settings *settings = [Settings new];
        settings.smoke = argc == 2 && !strcmp(argv[1], "--smoke");
        if (argc != 1 && !settings.smoke) return 2;
        settings.executable = text(argv[0]);
        NSApplication *application = [NSApplication sharedApplication];
        application.delegate = settings;
        [application setActivationPolicy:NSApplicationActivationPolicyRegular];
        [application run];
        return settings.smokeExit;
    }
}

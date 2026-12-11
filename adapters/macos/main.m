#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <InputMethodKit/InputMethodKit.h>
#include <math.h>
#include <stdlib.h>
#include <stdint.h>

#include "cloudleaf_native.h"

typedef struct {
    NSRect frame;
    NSRect visibleFrame;
} CloudleafScreenMetrics;

static BOOL cloudleafAnchorIsUsable(NSRect rect) {
    return isfinite(rect.origin.x) && isfinite(rect.origin.y) &&
           isfinite(rect.size.width) && isfinite(rect.size.height) &&
           rect.size.width >= 0 && rect.size.height >= 0 &&
           (rect.size.width > 0 || rect.size.height > 0);
}

static BOOL cloudleafPointInRectInclusive(NSPoint point, NSRect rect) {
    return point.x >= NSMinX(rect) && point.x <= NSMaxX(rect) &&
           point.y >= NSMinY(rect) && point.y <= NSMaxY(rect);
}

static CGFloat cloudleafPointDistanceSquaredToRect(NSPoint point, NSRect rect) {
    const CGFloat dx = point.x < NSMinX(rect) ? NSMinX(rect) - point.x
                     : (point.x > NSMaxX(rect) ? point.x - NSMaxX(rect) : 0);
    const CGFloat dy = point.y < NSMinY(rect) ? NSMinY(rect) - point.y
                     : (point.y > NSMaxY(rect) ? point.y - NSMaxY(rect) : 0);
    return dx * dx + dy * dy;
}

static NSRect cloudleafSelectScreenVisibleFrame(NSRect anchor,
                                                const CloudleafScreenMetrics *screens,
                                                NSUInteger count,
                                                NSRect fallback) {
    if (!screens || !count) {
        return fallback;
    }
    const NSPoint caret = NSMakePoint(NSMinX(anchor), NSMinY(anchor));
    for (NSUInteger i = 0; i < count; ++i) {
        if (cloudleafPointInRectInclusive(caret, screens[i].frame)) {
            return screens[i].visibleFrame;
        }
    }
    const NSRect probe = NSMakeRect(NSMinX(anchor), NSMinY(anchor),
                                    MAX(NSWidth(anchor), (CGFloat)1),
                                    MAX(NSHeight(anchor), (CGFloat)1));
    for (NSUInteger i = 0; i < count; ++i) {
        if (NSIntersectsRect(screens[i].frame, probe)) {
            return screens[i].visibleFrame;
        }
    }
    NSUInteger best = 0;
    CGFloat bestDistance = cloudleafPointDistanceSquaredToRect(caret, screens[0].frame);
    for (NSUInteger i = 1; i < count; ++i) {
        const CGFloat distance = cloudleafPointDistanceSquaredToRect(caret, screens[i].frame);
        if (distance < bestDistance) {
            bestDistance = distance;
            best = i;
        }
    }
    return screens[best].visibleFrame;
}

static NSPoint cloudleafPlaceCandidateOrigin(NSRect anchor,
                                             NSSize panelSize,
                                             const CloudleafScreenMetrics *screens,
                                             NSUInteger count,
                                             NSRect fallback,
                                             BOOL *placed) {
    if (placed) {
        *placed = NO;
    }
    if (!cloudleafAnchorIsUsable(anchor) || !isfinite(panelSize.width) || !isfinite(panelSize.height) ||
        panelSize.width <= 0 || panelSize.height <= 0) {
        return NSZeroPoint;
    }
    const NSRect bounds = cloudleafSelectScreenVisibleFrame(anchor, screens, count, fallback);
    if (!isfinite(bounds.origin.x) || !isfinite(bounds.origin.y) ||
        !isfinite(bounds.size.width) || !isfinite(bounds.size.height) ||
        NSIsEmptyRect(bounds)) {
        return NSZeroPoint;
    }
    CGFloat y = NSMinY(anchor) - panelSize.height;
    if (y < NSMinY(bounds)) {
        y = NSMaxY(anchor);
    }
    const CGFloat maxX = MAX(NSMinX(bounds), NSMaxX(bounds) - panelSize.width);
    const CGFloat maxY = MAX(NSMinY(bounds), NSMaxY(bounds) - panelSize.height);
    const CGFloat x = MAX(NSMinX(bounds), MIN(NSMinX(anchor), maxX));
    const CGFloat clampedY = MAX(NSMinY(bounds), MIN(y, maxY));
    if (placed) {
        *placed = YES;
    }
    return NSMakePoint(x, clampedY);
}

@interface CloudleafCandidateButton : NSButton
@property(nonatomic) uint64_t sourceRevision;
@property(nonatomic) NSUInteger sourceIndex;
@end

@implementation CloudleafCandidateButton
@end

static NSString *copyText(CloudleafText text) {
    if (!text.length) {
        return @"";
    }
    return [[NSString alloc] initWithBytes:text.bytes length:text.length encoding:NSUTF8StringEncoding];
}

static CloudleafText dataText(NSData *bytes) {
    return (CloudleafText){(const uint8_t *)bytes.bytes, bytes.length};
}

static CloudleafRuntime *installedRuntime;

static void stopRuntime(void) {
    cloudleaf_runtime_free(installedRuntime);
}

static CloudleafRuntime *openRuntime(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSURL *support = [[NSFileManager defaultManager] URLsForDirectory:NSApplicationSupportDirectory
                                                                inDomains:NSUserDomainMask].firstObject;
        NSURL *config = [support URLByAppendingPathComponent:@"Cloudleaf" isDirectory:YES];
        if (config && cloudleaf_native_abi_version() == 2) {
            __attribute__((objc_precise_lifetime)) NSData *configuration =
                [config.path dataUsingEncoding:NSUTF8StringEncoding];
            NSURL *userDirectory = [config URLByAppendingPathComponent:@"user" isDirectory:YES];
            __attribute__((objc_precise_lifetime)) NSData *users =
                [userDirectory.path dataUsingEncoding:NSUTF8StringEncoding];
            installedRuntime = cloudleaf_runtime_new(dataText(configuration), dataText(users));
            if (installedRuntime) {
                atexit(stopRuntime);
            }
        }
    });
    return installedRuntime;
}

static BOOL supportedClient(id client) {
    return client &&
           [client respondsToSelector:@selector(markedRange)] &&
           [client respondsToSelector:@selector(selectedRange)] &&
           [client respondsToSelector:@selector(setMarkedText:selectionRange:replacementRange:)] &&
           [client respondsToSelector:@selector(insertText:replacementRange:)] &&
           [client respondsToSelector:@selector(attributedSubstringFromRange:)];
}

static BOOL normalize(NSEvent *event, uint32_t *kind, uint32_t *scalar) {
    if (event.type != NSEventTypeKeyDown ||
        (event.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl |
                                NSEventModifierFlagOption))) {
        return NO;
    }
    NSString *input = event.characters;
    if (input.length == 2) {
        const unichar high = [input characterAtIndex:0];
        const unichar low = [input characterAtIndex:1];
        if (!CFStringIsSurrogateHighCharacter(high) || !CFStringIsSurrogateLowCharacter(low)) {
            return NO;
        }
        *kind = CLOUDLEAF_CHAR;
        *scalar = CFStringGetLongCharacterForSurrogatePair(high, low);
        return YES;
    }
    if (input.length != 1) {
        return NO;
    }
    const unichar c = [input characterAtIndex:0];
    switch (c) {
    case NSDeleteCharacter:
    case NSBackspaceCharacter: *kind = CLOUDLEAF_BACKSPACE; break;
    case ' ': *kind = CLOUDLEAF_SPACE; break;
    case '\r':
    case '\n':
    case NSEnterCharacter: *kind = CLOUDLEAF_ENTER; break;
    case 27: *kind = CLOUDLEAF_ESCAPE; break;
    case NSUpArrowFunctionKey: *kind = CLOUDLEAF_UP; break;
    case NSDownArrowFunctionKey: *kind = CLOUDLEAF_DOWN; break;
    case NSLeftArrowFunctionKey: *kind = CLOUDLEAF_LEFT; break;
    case NSRightArrowFunctionKey: *kind = CLOUDLEAF_RIGHT; break;
    case NSPageUpFunctionKey: *kind = CLOUDLEAF_PAGE_UP; break;
    case NSPageDownFunctionKey: *kind = CLOUDLEAF_PAGE_DOWN; break;
    default:
        if (c < 0x20 || (c >= 0xd800 && c <= 0xdfff) || (c >= 0xf700 && c <= 0xf8ff)) {
            return NO;
        }
        *kind = CLOUDLEAF_CHAR;
        *scalar = c;
        break;
    }
    return YES;
}

@interface CloudleafDocumentSession : NSObject
- (instancetype)initWithRuntime:(CloudleafRuntime *)runtime;
- (void)activateServer:(id)sender;
- (void)deactivateServer:(id)sender;
- (BOOL)handleEvent:(NSEvent *)event client:(id)sender;
- (void)hidePalettes;
- (void)cancelComposition;
- (void)commitComposition:(id)sender;
- (NSMenu *)menu;
- (BOOL)performMenuCommand:(SEL)action info:(NSDictionary *)info;
- (void)publishTo:(id<IMKTextInput, NSObject>)client;
- (void)refreshTask;
- (BOOL)updatePrivacy;
- (void)finishWithoutDelivery:(id<IMKTextInput, NSObject>)client lifecycle:(uint32_t)event;
- (void)taskNotice:(NSString *)message;
- (void)cancelTask:(NSButton *)button;
- (void)toggleMode:(NSMenuItem *)item;
- (void)startTask:(NSMenuItem *)item;
- (BOOL)startTaskKind:(uint32_t)kind explain:(BOOL)explain;
- (void)openSettings:(NSMenuItem *)item;
- (void)recoverOriginal:(NSMenuItem *)item;
@end

@implementation CloudleafDocumentSession {
    CloudleafSession *_session;
    __weak id<IMKTextInput, NSObject> _focusedClient;
    NSPanel *_candidates;
    NSPanel *_taskPanel;
    NSTextView *_taskBody;
    NSTextField *_taskStatus;
    NSButton *_taskConfirm;
    NSButton *_taskCopy;
    uint32_t _shownTaskState;
    NSString *_ownedText;
    NSRange _ownedRange;
    NSRange _insertionAnchor;
    NSRange _taskSelection;
    NSRange _replacementSelection;
    NSTimer *_pollTimer;
    uint64_t _document;
    uint64_t _epoch;
    uint64_t _recoverable;
    uint64_t _shownTask;
    BOOL _checkingMark;
    BOOL _sensitive;
    BOOL _active;
}

- (instancetype)initWithRuntime:(CloudleafRuntime *)runtime {
    self = [super init];
    if (self) {
        _session = cloudleaf_session_open(runtime);
        _ownedRange = NSMakeRange(NSNotFound, 0);
        _insertionAnchor = _ownedRange;
        _taskSelection = _ownedRange;
        _replacementSelection = _ownedRange;
    }
    return self;
}

- (void)dealloc {
    [_pollTimer invalidate];
    [_candidates orderOut:nil];
    [_taskPanel orderOut:nil];
    cloudleaf_session_free(_session);
}

- (void)activateServer:(id)sender {
    static uint64_t nextDocument;
    [_pollTimer invalidate];
    [_candidates orderOut:nil];
    [_taskPanel orderOut:nil];
    _ownedText = nil;
    _ownedRange = NSMakeRange(NSNotFound, 0);
    _insertionAnchor = _ownedRange;
    _taskSelection = _ownedRange;
    _replacementSelection = _ownedRange;
    _shownTask = 0;
    _recoverable = 0;
    _active = _session && supportedClient(sender);
    _focusedClient = sender;
    _document = ++nextDocument;
    ++_epoch;
    _sensitive = !_active || IsSecureEventInputEnabled();
    cloudleaf_session_bind_context(_session, _document, _epoch, _sensitive);
    cloudleaf_session_lifecycle(_session, CLOUDLEAF_ACTIVATE);
    if (_active) {
        __weak CloudleafDocumentSession *weakSelf = self;
        _pollTimer = [NSTimer scheduledTimerWithTimeInterval:0.4 repeats:YES block:^(NSTimer *timer) {
            (void)timer;
            [weakSelf pollActiveRuntime];
        }];
    }
}

- (void)pollActiveRuntime {
    if (_active && [self updatePrivacy]) {
        cloudleaf_session_poll(_session);
        [self refreshTask];
    }
}

- (BOOL)updatePrivacy {
    if (IsSecureEventInputEnabled()) {
        if (!_sensitive) {
            [self finishWithoutDelivery:nil lifecycle:CLOUDLEAF_FOCUS_LOST];
        }
        return NO;
    }
    if (_sensitive) {
        _sensitive = NO;
        ++_epoch;
        cloudleaf_session_bind_context(_session, _document, _epoch, 0);
        cloudleaf_session_lifecycle(_session, CLOUDLEAF_ACTIVATE);
    }
    return YES;
}

- (BOOL)matchesClient:(id<IMKTextInput, NSObject>)client epoch:(uint64_t)epoch
             revision:(uint64_t)revision {
    return _active && client && client == _focusedClient && epoch == _epoch &&
           !IsSecureEventInputEnabled() && cloudleaf_session_frame(_session).revision == revision;
}

- (BOOL)ownsCurrentMark:(id<IMKTextInput, NSObject>)client {
    const uint64_t epoch = _epoch;
    const uint64_t revision = cloudleaf_session_frame(_session).revision;
    const NSRange owned = _ownedRange;
    NSString *expected = _ownedText;
    if (!expected || owned.location == NSNotFound || expected.length != owned.length || _checkingMark ||
        ![self matchesClient:client epoch:epoch revision:revision]) {
        return NO;
    }
    _checkingMark = YES;
    BOOL owns = NO;
    if (NSEqualRanges(client.markedRange, owned) && [self matchesClient:client epoch:epoch revision:revision]) {
        const NSRange selection = client.selectedRange;
        if (selection.location >= owned.location && selection.location - owned.location <= owned.length &&
            selection.length <= owned.length - (selection.location - owned.location) &&
            [self matchesClient:client epoch:epoch revision:revision]) {
            NSString *visible = [client attributedSubstringFromRange:owned].string;
            owns = [visible isEqualToString:expected] && [self matchesClient:client epoch:epoch revision:revision];
        }
    }
    _checkingMark = NO;
    return owns;
}

- (void)finishWithoutDelivery:(id<IMKTextInput, NSObject>)client lifecycle:(uint32_t)event {
    const uint64_t epoch = _epoch;
    const NSRange old = _ownedRange;
    const BOOL owns = client && [self ownsCurrentMark:client];
    if (epoch != _epoch) {
        return;
    }
    _ownedText = nil;
    _ownedRange = NSMakeRange(NSNotFound, 0);
    _insertionAnchor = _ownedRange;
    _taskSelection = _ownedRange;
    _replacementSelection = _ownedRange;
    _shownTask = 0;
    _recoverable = 0;
    ++_epoch;
    if (event == CLOUDLEAF_DEACTIVATE) {
        [_pollTimer invalidate];
        _pollTimer = nil;
        _active = NO;
        _focusedClient = nil;
    }
    _sensitive = !_active || IsSecureEventInputEnabled();
    cloudleaf_session_lifecycle(_session, event);
    if (_active) {
        // FocusLost 清除 Rust 目标。仍处于活动文档的取消要绑定新的焦点代次。
        cloudleaf_session_bind_context(_session, _document, _epoch, _sensitive);
    }
    [_candidates orderOut:nil];
    [_taskPanel orderOut:nil];
    if (owns && !IsSecureEventInputEnabled()) {
        [client setMarkedText:@"" selectionRange:NSMakeRange(0, 0) replacementRange:old];
    }
}

- (void)deactivateServer:(id)sender {
    if (sender == _focusedClient) {
        [self finishWithoutDelivery:nil lifecycle:CLOUDLEAF_DEACTIVATE];
    }
}

- (BOOL)handleEvent:(NSEvent *)event client:(id)sender {
    uint32_t kind = 0;
    uint32_t scalar = 0;
    if (!_active || _checkingMark || sender != _focusedClient || event.type != NSEventTypeKeyDown) {
        return NO;
    }
    if (![self updatePrivacy]) {
        return NO;
    }
    const NSEventModifierFlags mask = NSEventModifierFlagControl | NSEventModifierFlagOption |
        NSEventModifierFlagShift | NSEventModifierFlagCommand | NSEventModifierFlagFunction;
    if ((event.modifierFlags & mask) == (mask & ~(NSEventModifierFlagCommand | NSEventModifierFlagFunction))) {
        NSString *letter = event.charactersIgnoringModifiers;
        if (letter.length == 1) {
            kind = cloudleaf_session_translation_shortcut(_session, [letter characterAtIndex:0]);
            return kind && [self startTaskKind:kind explain:NO];
        }
        return NO;
    }
    if (!normalize(event, &kind, &scalar)) {
        return NO;
    }
    id<IMKTextInput, NSObject> client = sender;
    const uint64_t epoch = _epoch;
    const uint64_t revision = cloudleaf_session_frame(_session).revision;
    if (_ownedText && ![self ownsCurrentMark:client]) {
        if (_epoch == epoch) {
            [self finishWithoutDelivery:nil lifecycle:CLOUDLEAF_FOCUS_LOST];
        }
        return NO;
    }
    NSRange anchor = NSMakeRange(NSNotFound, 0);
    if (!_ownedText) {
        const NSRange selection = client.selectedRange;
        // 允许选中正文后直接起拼覆写，仅拒绝非法范围、溢出范围或外部未结束组合。
        if (selection.location == NSNotFound || selection.length > NSUIntegerMax - selection.location ||
            client.markedRange.location != NSNotFound ||
            ![self matchesClient:client epoch:epoch revision:revision]) {
            return NO;
        }
        anchor = selection;
    }
    if (!cloudleaf_session_key(_session, kind, scalar)) {
        return NO;
    }
    if (!_ownedText) {
        _insertionAnchor = anchor;
    }
    [self publishTo:client];
    [self refreshTask];
    return YES;
}

- (void)hidePalettes {
    [_candidates orderOut:nil];
    [self cancelTask:nil];
}

- (void)cancelComposition {
    if (_checkingMark) {
        [self finishWithoutDelivery:nil lifecycle:CLOUDLEAF_FOCUS_LOST];
        return;
    }
    // 系统取消转换恢复原输入，用户按 Esc 则撤销预编辑。
    [self commitComposition:_focusedClient];
}

- (void)commitComposition:(id)sender {
    // 框架要求结束组合时只交付明确归属的拼音原文。
    if (sender == _focusedClient && [self ownsCurrentMark:sender]) {
        const uint64_t revision = cloudleaf_session_frame(_session).revision;
        if (cloudleaf_session_literal(_session, revision)) {
            [self publishTo:sender];
        }
    }
}

- (NSMenu *)menu {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"云笺"];
    const CloudleafStatus status = cloudleaf_session_status(_session);
    NSMenuItem *mode = [menu addItemWithTitle:(status.mode == 1 ? @"切换到中文" : @"切换到英文")
                                      action:@selector(toggleMode:) keyEquivalent:@""];
    mode.target = self;
    mode.enabled = _active && !IsSecureEventInputEnabled();
    NSArray<NSString *> *captions = @[@"翻译当前候选为英文", @"翻译所选英文为中文", @"查看当前候选的释义", @"查询所选词语"];
    for (NSUInteger index = 0; index < captions.count; ++index) {
        NSMenuItem *action = [menu addItemWithTitle:captions[index] action:@selector(startTask:) keyEquivalent:@""];
        action.target = self;
        action.tag = (NSInteger)index + CLOUDLEAF_TASK_CANDIDATE_ZH_EN;
        action.enabled = mode.enabled && (index < 2 || (status.flags & CLOUDLEAF_SETTING_DEFINITIONS));
    }
    if (_recoverable) {
        NSMenuItem *recovery = [menu addItemWithTitle:@"恢复原文" action:@selector(recoverOriginal:)
                                      keyEquivalent:@""];
        recovery.target = self;
        recovery.enabled = mode.enabled;
    }
    NSMenuItem *settings = [menu addItemWithTitle:@"打开云笺设置" action:@selector(openSettings:) keyEquivalent:@""];
    settings.target = self;
    settings.enabled = mode.enabled;
    NSString *detail = copyText(status.detail);
    if (detail.length) {
        NSString *identity = copyText(status.resource_sha256);
        if (identity.length >= 12) {
            detail = [NSString stringWithFormat:@"%@ · 资源 %@", detail, [identity substringToIndex:12]];
        }
        NSMenuItem *entry = [menu addItemWithTitle:detail action:NULL keyEquivalent:@""];
        entry.enabled = NO;
    }
    menu.autoenablesItems = NO;
    return menu;
}

- (BOOL)performMenuCommand:(SEL)action info:(NSDictionary *)info {
    if (action != @selector(toggleMode:) && action != @selector(startTask:) &&
        action != @selector(recoverOriginal:) && action != @selector(openSettings:)) {
        return NO;
    }
    id item = info[kIMKCommandMenuItemName];
    id client = info[kIMKCommandClientName];
    if (_active && client == _focusedClient && [item isKindOfClass:NSMenuItem.class] &&
        [(NSMenuItem *)item action] == action && [(NSMenuItem *)item isEnabled]) {
        if (action == @selector(toggleMode:)) {
            [self toggleMode:item];
        } else if (action == @selector(startTask:)) {
            [self startTask:item];
        } else if (action == @selector(recoverOriginal:)) {
            [self recoverOriginal:item];
        } else {
            [self openSettings:item];
        }
    }
    return YES;
}

- (void)openSettings:(NSMenuItem *)item {
    (void)item;
    if (!_active || ![self updatePrivacy]) {
        return;
    }
    static NSTask *settings;
    if (settings.running) {
        return;
    }
    NSString *directory = [NSBundle.mainBundle.executablePath stringByDeletingLastPathComponent];
    NSURL *executable = [NSURL fileURLWithPath:[directory stringByAppendingPathComponent:@"cloudleaf-settings-ui"]];
    settings = [[NSTask alloc] init];
    settings.executableURL = executable;
    settings.standardInput = NSFileHandle.fileHandleWithNullDevice;
    settings.standardOutput = NSFileHandle.fileHandleWithNullDevice;
    settings.standardError = NSFileHandle.fileHandleWithNullDevice;
    if (![settings launchAndReturnError:NULL]) {
        [self taskNotice:@"无法启动云笺设置，请检查发行组件。"];
    }
}

- (void)toggleMode:(NSMenuItem *)item {
    (void)item;
    if (_active && [self updatePrivacy]) {
        const CloudleafStatus status = cloudleaf_session_status(_session);
        cloudleaf_session_mode(_session, status.mode == 0);
    }
}

- (void)recoverOriginal:(NSMenuItem *)item {
    (void)item;
    id<IMKTextInput, NSObject> client = _focusedClient;
    if (_recoverable && [self ownsCurrentMark:client] &&
        cloudleaf_session_recover_original(_session, _recoverable, _document, _epoch)) {
        _recoverable = 0;
        [self publishTo:client];
    }
}

- (NSString *)selectedText:(id<IMKTextInput, NSObject>)client range:(NSRange *)range {
    const uint64_t epoch = _epoch;
    const uint64_t revision = cloudleaf_session_frame(_session).revision;
    const NSRange selected = client.selectedRange;
    if (selected.location == NSNotFound || !selected.length || selected.length > 4096 ||
        ![self matchesClient:client epoch:epoch revision:revision]) {
        return nil;
    }
    NSString *text = [client attributedSubstringFromRange:selected].string;
    if (text.length != selected.length || ![self matchesClient:client epoch:epoch revision:revision]) {
        return nil;
    }
    if (!NSEqualRanges(client.selectedRange, selected) || ![self matchesClient:client epoch:epoch revision:revision]) {
        return nil;
    }
    *range = selected;
    return text;
}

- (void)startTask:(NSMenuItem *)item {
    [self startTaskKind:(uint32_t)item.tag explain:YES];
}

- (BOOL)startTaskKind:(uint32_t)kind explain:(BOOL)explain {
    id<IMKTextInput, NSObject> client = _focusedClient;
    if (!_active || !client || ![self updatePrivacy]) {
        return NO;
    }
    NSRange range = NSMakeRange(NSNotFound, 0);
    NSString *selected = @"";
    if (kind == CLOUDLEAF_TASK_SELECTION_EN_ZH || kind == CLOUDLEAF_TASK_WORD_DEFINITION) {
        selected = [self selectedText:client range:&range];
        if (!selected) {
            if (explain) [self taskNotice:@"请在支持读取选区的应用中选中一段文字。"];
            return NO;
        }
    } else if (![self ownsCurrentMark:client]) {
        if (explain) [self taskNotice:@"请先输入并高亮一个候选。"];
        return NO;
    }
    NSString *directory = [NSBundle.mainBundle.executablePath stringByDeletingLastPathComponent];
    NSString *helper = [directory stringByAppendingPathComponent:@"cloudleaf-translation-panel"];
    __attribute__((objc_precise_lifetime)) NSData *path = [helper dataUsingEncoding:NSUTF8StringEncoding];
    __attribute__((objc_precise_lifetime)) NSData *source = [selected dataUsingEncoding:NSUTF8StringEncoding];
    if ((kind == CLOUDLEAF_TASK_SELECTION_EN_ZH || kind == CLOUDLEAF_TASK_WORD_DEFINITION) &&
        (!source || !source.length)) {
        if (explain) [self taskNotice:@"所选文本包含无效 Unicode 代理项，无法启动任务。"];
        return NO;
    }
    if (!cloudleaf_session_start_task(_session, kind, dataText(path), dataText(source))) {
        if (explain) [self taskNotice:@"无法启动任务，请检查选区、释义开关或翻译组件。"];
        return NO;
    }
    _taskSelection = range;
    [self refreshTask];
    return YES;
}

- (void)showTaskPanel {
    if (!_taskPanel) {
        const NSRect frame = NSMakeRect(0, 0, 460, 268);
        _taskPanel = [[NSPanel alloc] initWithContentRect:frame
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        _taskPanel.title = @"云笺翻译与释义";
        _taskPanel.level = NSFloatingWindowLevel;
        _taskPanel.becomesKeyOnlyIfNeeded = YES;
        _taskStatus = [NSTextField wrappingLabelWithString:@""];
        _taskStatus.frame = NSMakeRect(12, 214, 436, 44);
        [_taskPanel.contentView addSubview:_taskStatus];
        NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(12, 48, 436, 166)];
        scroll.hasVerticalScroller = YES;
        _taskBody = [[NSTextView alloc] initWithFrame:scroll.bounds];
        _taskBody.editable = NO;
        _taskBody.verticallyResizable = YES;
        scroll.documentView = _taskBody;
        [_taskPanel.contentView addSubview:scroll];
        _taskCopy = [NSButton buttonWithTitle:@"复制结果" target:self action:@selector(copyTask:)];
        _taskCopy.frame = NSMakeRect(12, 10, 92, 30);
        [_taskPanel.contentView addSubview:_taskCopy];
        _taskConfirm = [NSButton buttonWithTitle:@"确认" target:self action:@selector(confirmTask:)];
        _taskConfirm.frame = NSMakeRect(116, 10, 186, 30);
        [_taskPanel.contentView addSubview:_taskConfirm];
        NSButton *close = [NSButton buttonWithTitle:@"保留原文并关闭" target:self action:@selector(cancelTask:)];
        close.frame = NSMakeRect(314, 10, 134, 30);
        [_taskPanel.contentView addSubview:close];
        if ([_candidates isVisible]) {
            [_taskPanel setFrameTopLeftPoint:NSMakePoint(NSMinX(_candidates.frame), NSMaxY(_candidates.frame))];
        } else {
            [_taskPanel center];
        }
    }
    [_taskPanel orderFrontRegardless];
}

- (void)taskNotice:(NSString *)message {
    cloudleaf_session_cancel_task(_session);
    _shownTask = 0;
    [self showTaskPanel];
    _taskStatus.stringValue = message;
    _taskBody.string = @"";
    _taskCopy.enabled = NO;
    _taskConfirm.enabled = NO;
}

- (BOOL)stillOwnsTask:(CloudleafTask)task client:(id<IMKTextInput, NSObject>)client {
    if (!_active || !client || client != _focusedClient || IsSecureEventInputEnabled()) {
        return NO;
    }
    if (task.kind == CLOUDLEAF_TASK_CANDIDATE_ZH_EN || task.kind == CLOUDLEAF_TASK_CANDIDATE_DEFINITION) {
        return [self ownsCurrentMark:client];
    }
    NSString *original = copyText(task.original);
    NSRange range = NSMakeRange(NSNotFound, 0);
    NSString *text = [self selectedText:client range:&range];
    return NSEqualRanges(range, _taskSelection) && [text isEqualToString:original];
}

- (void)refreshTask {
    const CloudleafTask task = cloudleaf_session_task(_session);
    id<IMKTextInput, NSObject> client = _focusedClient;
    if (!task.id || !client || ![self stillOwnsTask:task client:client]) {
        if (task.id || _shownTask) {
            [self cancelTask:nil];
        }
        return;
    }
    const CloudleafTask current = cloudleaf_session_task(_session);
    if (task.id != current.id) {
        return;
    }
    NSString *original = copyText(current.original);
    NSString *result = copyText(current.result);
    NSString *message = copyText(current.message);
    NSString *provider = copyText(current.provider);
    _shownTask = current.id;
    _shownTaskState = current.state;
    [self showTaskPanel];
    if (current.state == CLOUDLEAF_TASK_CONSENT) {
        NSString *direction = current.kind == CLOUDLEAF_TASK_SELECTION_EN_ZH ? @"英译中" : @"中译英";
        NSString *service = current.flags & CLOUDLEAF_TASK_CONSENT_REQUIRES_KEY
            ? @"在线服务，使用该端点的 API Key" : @"本机回环服务，无需密钥";
        message = [NSString stringWithFormat:@"%@ · %@\n允许后才发送下方原文", direction, service];
    }
    _taskStatus.stringValue = provider.length ? [NSString stringWithFormat:@"%@ · %@", provider, message] : message;
    NSString *body = [NSString stringWithFormat:@"原文\n%@\n\n结果\n%@", original, result];
    if (![_taskBody.string isEqualToString:body]) {
        _taskBody.string = body;
    }
    _taskCopy.enabled = result.length > 0;
    _taskConfirm.enabled = current.kind <= CLOUDLEAF_TASK_SELECTION_EN_ZH &&
        (current.state == CLOUDLEAF_TASK_READY || current.state == CLOUDLEAF_TASK_PERMITTED ||
         current.state == CLOUDLEAF_TASK_CONSENT);
    _taskConfirm.title = current.state == CLOUDLEAF_TASK_CONSENT ? @"本次允许发送" :
        (current.state == CLOUDLEAF_TASK_PERMITTED ? @"确认写入" :
        ((current.flags & CLOUDLEAF_TASK_REVIEW_REQUIRED) ? @"接受风险并检查写入" : @"检查写入"));
}

- (void)copyTask:(NSButton *)button {
    (void)button;
    const CloudleafTask task = cloudleaf_session_task(_session);
    if (task.id && task.id == _shownTask && [self stillOwnsTask:task client:_focusedClient]) {
        const CloudleafTask current = cloudleaf_session_task(_session);
        NSString *text = current.id == task.id ? copyText(current.result) : nil;
        if (text.length) {
            [NSPasteboard.generalPasteboard clearContents];
            [NSPasteboard.generalPasteboard setString:text forType:NSPasteboardTypeString];
        }
    }
}

- (void)cancelTask:(NSButton *)button {
    (void)button;
    cloudleaf_session_cancel_task(_session);
    _shownTask = 0;
    _taskSelection = NSMakeRange(NSNotFound, 0);
    [_taskPanel orderOut:nil];
}

- (void)confirmTask:(NSButton *)button {
    (void)button;
    id<IMKTextInput, NSObject> client = _focusedClient;
    const CloudleafTask task = cloudleaf_session_task(_session);
    if (!task.id || task.id != _shownTask || task.state != _shownTaskState ||
        ![self stillOwnsTask:task client:client]) {
        return;
    }
    if (task.state == CLOUDLEAF_TASK_CONSENT) {
        NSData *selection = nil;
        if (task.kind == CLOUDLEAF_TASK_SELECTION_EN_ZH) {
            NSRange range = NSMakeRange(NSNotFound, 0);
            NSString *text = [self selectedText:client range:&range];
            if (!NSEqualRanges(range, _taskSelection)) {
                [self cancelTask:nil];
                return;
            }
            selection = [text dataUsingEncoding:NSUTF8StringEncoding];
            if (!selection || !selection.length) {
                [self cancelTask:nil];
                return;
            }
        }
        if (cloudleaf_session_authorize_task(_session, task.id, dataText(selection))) {
            [self refreshTask];
        }
        return;
    }
    if (!cloudleaf_session_confirm_task(_session, task.id, (task.flags & CLOUDLEAF_TASK_REVIEW_REQUIRED) != 0)) {
        return;
    }
    if (task.state == CLOUDLEAF_TASK_PERMITTED) {
        _replacementSelection = _taskSelection;
        const uint64_t epoch = _epoch;
        [self publishTo:client];
        if (_epoch == epoch && _focusedClient == client) {
            [self cancelTask:nil];
        }
    } else {
        [self refreshTask];
    }
}

- (void)publishTo:(id<IMKTextInput, NSObject>)client {
    const uint64_t epoch = _epoch;
    const CloudleafCommit commit = cloudleaf_session_prepare_commit(_session);
    const uint64_t revision = cloudleaf_session_frame(_session).revision;
    if (commit.id) {
        NSString *result = copyText(commit.text);
        const BOOL hadMark = _ownedText != nil;
        const BOOL replacesSelection = !hadMark && _replacementSelection.location != NSNotFound;
        const NSRange target = hadMark ? _ownedRange : (replacesSelection ? _replacementSelection : _insertionAnchor);
        _replacementSelection = NSMakeRange(NSNotFound, 0);
        BOOL sameRange;
        if (replacesSelection) {
            NSString *original = copyText(commit.original);
            NSRange current = NSMakeRange(NSNotFound, 0);
            NSString *text = [self selectedText:client range:&current];
            sameRange = NSEqualRanges(target, current) && [original isEqualToString:text];
        } else {
            sameRange = hadMark ? [self ownsCurrentMark:client] : NSEqualRanges(client.selectedRange, target);
        }
        if (!result.length || !sameRange || target.location == NSNotFound ||
            ![self matchesClient:client epoch:epoch revision:revision] ||
            !cloudleaf_session_begin_commit(_session, commit.id, _document, _epoch)) {
            if (cloudleaf_session_finish_commit(_session, commit.id, CLOUDLEAF_COMMIT_NOT_APPLIED)) {
                _recoverable = commit.id;
            }
            return;
        }
        _recoverable = 0;
        _ownedText = nil;
        _ownedRange = NSMakeRange(NSNotFound, 0);
        _insertionAnchor = _ownedRange;
        // IMK 的交付调用没有客户端文档回执。
        [client insertText:result replacementRange:target];
        if (cloudleaf_session_finish_commit(_session, commit.id, CLOUDLEAF_COMMIT_UNKNOWN) &&
            _epoch == epoch && _focusedClient == client && !_ownedText) {
            [_candidates orderOut:nil];
        }
        return;
    }

    const CloudleafFrame frame = cloudleaf_session_frame(_session);
    NSString *composition = copyText(frame.preedit);
    if (!composition.length) {
        [self finishWithoutDelivery:client lifecycle:CLOUDLEAF_FOCUS_LOST];
        return;
    }
    const NSRange target = _ownedText ? _ownedRange : _insertionAnchor;
    [client setMarkedText:composition selectionRange:NSMakeRange(frame.cursor_utf16, 0)
          replacementRange:target];
    if (![self matchesClient:client epoch:epoch revision:frame.revision]) {
        return;
    }
    const NSRange mark = client.markedRange;
    if (![self matchesClient:client epoch:epoch revision:frame.revision] || mark.location == NSNotFound ||
        mark.length != composition.length) {
        return;
    }
    _ownedText = composition;
    _ownedRange = mark;
    [self showCandidates:frame client:client];
}

- (void)chooseCandidate:(CloudleafCandidateButton *)button {
    id<IMKTextInput, NSObject> client = _focusedClient;
    if (!client || !_active || ![self ownsCurrentMark:client] || IsSecureEventInputEnabled()) {
        return;
    }
    if (cloudleaf_session_select(_session, button.sourceRevision, button.sourceIndex)) {
        [self publishTo:client];
    }
}

- (void)showCandidates:(CloudleafFrame)frame client:(id<IMKTextInput, NSObject>)client {
    const uint64_t epoch = _epoch;
    NSRect anchor = NSZeroRect;
    if (!frame.candidate_count || _ownedRange.location == NSNotFound ||
        ![client respondsToSelector:@selector(attributesForCharacterIndex:lineHeightRectangle:)]) {
        [_candidates orderOut:nil];
        return;
    }
    [client attributesForCharacterIndex:frame.cursor_utf16 lineHeightRectangle:&anchor];
    if (![self matchesClient:client epoch:epoch revision:frame.revision]) {
        return;
    }
    if (!cloudleafAnchorIsUsable(anchor) && frame.cursor_utf16 > 0) {
        // 部分宿主在组合末尾索引返回空矩形，回退查询组合首字符坐标。
        anchor = NSZeroRect;
        [client attributesForCharacterIndex:0 lineHeightRectangle:&anchor];
        if (![self matchesClient:client epoch:epoch revision:frame.revision]) {
            return;
        }
    }
    if (!cloudleafAnchorIsUsable(anchor)) {
        [_candidates orderOut:nil];
        return;
    }
    if (!_candidates) {
        _candidates = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 240, 80)
                                               styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskNonactivatingPanel
                                                 backing:NSBackingStoreBuffered defer:NO];
        _candidates.title = @"云笺候选";
        _candidates.level = NSFloatingWindowLevel;
        _candidates.becomesKeyOnlyIfNeeded = YES;
        _candidates.releasedWhenClosed = NO;
    }

    const NSUInteger end = MIN(frame.candidate_count, frame.page_start + frame.page_size);
    const CGFloat rowHeight = 26;
    const CGFloat width = 244;
    const CGFloat height = rowHeight * (end - frame.page_start) + 8;
    NSView *rows = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
    for (NSUInteger index = frame.page_start; index < end; ++index) {
        NSString *text = copyText(cloudleaf_session_candidate(_session, frame.revision, index));
        NSString *annotation = copyText(cloudleaf_session_candidate_annotation(_session, frame.revision, index));
        NSString *title = [NSString stringWithFormat:@"%lu  %@", (unsigned long)(index - frame.page_start + 1), text];
        if (annotation.length) {
            title = [NSString stringWithFormat:@"%@   %@", title, annotation];
        }
        CloudleafCandidateButton *button = [[CloudleafCandidateButton alloc] initWithFrame:
            NSMakeRect(4, height - rowHeight * (index - frame.page_start + 1) - 4, width - 8, rowHeight)];
        button.title = title;
        button.target = self;
        button.action = @selector(chooseCandidate:);
        button.sourceRevision = frame.revision;
        button.sourceIndex = index;
        if (index == frame.highlighted) {
            button.font = [NSFont boldSystemFontOfSize:[NSFont systemFontSize]];
        }
        [rows addSubview:button];
    }
    _candidates.contentView = rows;
    [_candidates setContentSize:NSMakeSize(width, height)];
    const NSSize panelSize = _candidates.frame.size;
    NSArray<NSScreen *> *screens = NSScreen.screens;
    NSMutableData *metricsData = [NSMutableData dataWithLength:screens.count * sizeof(CloudleafScreenMetrics)];
    CloudleafScreenMetrics *metrics = (CloudleafScreenMetrics *)metricsData.mutableBytes;
    for (NSUInteger i = 0; i < screens.count; ++i) {
        metrics[i].frame = screens[i].frame;
        metrics[i].visibleFrame = screens[i].visibleFrame;
    }
    NSScreen *fallbackScreen = _candidates.screen ?: NSScreen.mainScreen;
    const NSRect fallback = fallbackScreen ? fallbackScreen.visibleFrame : NSZeroRect;
    BOOL placed = NO;
    const NSPoint origin = cloudleafPlaceCandidateOrigin(
        anchor, panelSize, metrics, screens.count, fallback, &placed);
    if (!placed) {
        [_candidates orderOut:nil];
        return;
    }
    [_candidates setFrameOrigin:origin];
    [_candidates orderFrontRegardless];
}

#ifdef CLOUDLEAF_IMK_REPLAY
- (BOOL)replayCandidatesVisible {
    return [_candidates isVisible];
}

- (NSRect)replayCandidatesFrame {
    return _candidates ? _candidates.frame : NSZeroRect;
}

- (BOOL)replayStartTaskKind:(uint32_t)kind {
    return [self startTaskKind:kind explain:NO];
}

- (void)replayRefreshTask {
    [self refreshTask];
}

- (void)replayConfirmTask {
    [self confirmTask:nil];
}

- (void)replayCancelTask {
    [self cancelTask:nil];
}

- (uint64_t)replayShownTask {
    return _shownTask;
}

- (uint32_t)replayShownTaskState {
    return _shownTaskState;
}

- (NSString *)replayTaskStatusText {
    return _taskStatus ? _taskStatus.stringValue : @"";
}

- (CloudleafSession *)replaySessionHandle {
    return _session;
}
#endif

@end

@interface CloudleafInputController : IMKInputController
@end

@implementation CloudleafInputController {
    CloudleafDocumentSession *_document;
}

- (instancetype)initWithServer:(IMKServer *)server delegate:(id)delegate client:(id)client {
    self = [super initWithServer:server delegate:delegate client:client];
    if (self) {
        _document = [[CloudleafDocumentSession alloc] initWithRuntime:openRuntime()];
    }
    return self;
}

- (NSUInteger)recognizedEvents:(id)sender {
    (void)sender;
    return NSEventMaskKeyDown;
}

- (void)activateServer:(id)sender { [_document activateServer:sender]; }
- (void)deactivateServer:(id)sender { [_document deactivateServer:sender]; }
- (void)hidePalettes { [_document hidePalettes]; }
- (void)commitComposition:(id)sender { [_document commitComposition:sender]; }
- (void)cancelComposition { [_document cancelComposition]; }
- (BOOL)handleEvent:(NSEvent *)event client:(id)sender { return [_document handleEvent:event client:sender]; }
- (NSMenu *)menu { return [_document menu]; }

- (void)doCommandBySelector:(SEL)action commandDictionary:(NSDictionary *)info {
    if (![_document performMenuCommand:action info:info]) {
        [super doCommandBySelector:action commandDictionary:info];
    }
}
@end

#ifndef CLOUDLEAF_IMK_REPLAY
int main(void) {
    @autoreleasepool {
        NSBundle *bundle = NSBundle.mainBundle;
        NSString *connection = [bundle objectForInfoDictionaryKey:@"InputMethodConnectionName"];
        NSString *identifier = bundle.bundleIdentifier;
        if (!connection.length || !identifier.length) {
            return 1;
        }
        __attribute__((objc_precise_lifetime)) IMKServer *server = [[IMKServer alloc] initWithName:connection bundleIdentifier:identifier];
        if (!server) {
            return 2;
        }
        [NSApplication sharedApplication];
        [NSApp run];
        return 0;
    }
}
#endif

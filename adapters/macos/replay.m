#define CLOUDLEAF_IMK_REPLAY 1
#import "main.m"
#include <math.h>
#include <stdio.h>
#include <sys/stat.h>

@interface ReplayClient : NSObject
@property(nonatomic, strong) NSMutableString *document;
@property(nonatomic) NSRange markedRange;
@property(nonatomic) NSRange selectedRange;
@property(nonatomic, strong) NSMutableArray<NSString *> *deliveries;
@property(nonatomic) NSRange lastReplacement;
@property(nonatomic) NSRect caretRect;
@property(nonatomic) BOOL failEndIndexRect;
@property(nonatomic) BOOL failAllRect;
@property(nonatomic) NSUInteger lastQueriedIndex;
@property(nonatomic) NSUInteger rectQueryCount;
@property(nonatomic, copy) void (^afterDelivery)(void);
@end

@implementation ReplayClient

- (instancetype)init {
    self = [super init];
    if (self) {
        // 代理对使错误地按 Unicode 标量换算的范围可被观察。
        _document = [@"😀" mutableCopy];
        _markedRange = NSMakeRange(NSNotFound, 0);
        _selectedRange = NSMakeRange(_document.length, 0);
        _deliveries = [NSMutableArray array];
        _caretRect = NSMakeRect(240, 420, 0, 18);
    }
    return self;
}

- (NSAttributedString *)attributedSubstringFromRange:(NSRange)range {
    if (range.location == NSNotFound || range.location > _document.length ||
        range.length > _document.length - range.location) {
        return nil;
    }
    return [[NSAttributedString alloc] initWithString:[_document substringWithRange:range]];
}

- (NSDictionary *)attributesForCharacterIndex:(NSUInteger)index lineHeightRectangle:(NSRect *)lineRect {
    _lastQueriedIndex = index;
    _rectQueryCount += 1;
    if (!lineRect) {
        return @{};
    }
    if (_failAllRect) {
        *lineRect = NSZeroRect;
        return @{};
    }
    if (_failEndIndexRect && _markedRange.location != NSNotFound && index >= _markedRange.length) {
        *lineRect = NSZeroRect;
        return @{};
    }
    *lineRect = _caretRect;
    return @{};
}

- (void)setMarkedText:(id)input selectionRange:(NSRange)selection replacementRange:(NSRange)target {
    NSString *text = [input isKindOfClass:NSAttributedString.class] ? [input string] : input;
    [_document replaceCharactersInRange:target withString:text];
    _markedRange = text.length ? NSMakeRange(target.location, text.length) : NSMakeRange(NSNotFound, 0);
    _selectedRange = NSMakeRange(target.location + selection.location, selection.length);
}

- (void)insertText:(id)input replacementRange:(NSRange)target {
    NSString *text = [input isKindOfClass:NSAttributedString.class] ? [input string] : input;
    [_document replaceCharactersInRange:target withString:text];
    _markedRange = NSMakeRange(NSNotFound, 0);
    _selectedRange = NSMakeRange(target.location + text.length, 0);
    _lastReplacement = target;
    [_deliveries addObject:text];
    if (_afterDelivery) {
        _afterDelivery();
    }
}
@end

static void require(BOOL condition, NSString *message) {
    if (!condition) {
        fprintf(stderr, "%s\n", message.UTF8String);
        exit(1);
    }
}

static BOOL approx(CGFloat a, CGFloat b) {
    return fabs((double)(a - b)) < 0.01;
}

static BOOL press(CloudleafDocumentSession *controller, ReplayClient *client, NSString *characters) {
    NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                                modifierFlags:0 timestamp:0 windowNumber:0 context:nil
                                   characters:characters charactersIgnoringModifiers:characters
                                    isARepeat:NO keyCode:0];
    return [controller handleEvent:event client:client];
}

static void nihao(CloudleafDocumentSession *controller, ReplayClient *client) {
    for (NSString *key in @[@"n", @"i", @"h", @"a", @"o"]) {
        require(press(controller, client, key), @"pinyin key was not handled");
    }
}

static BOOL menuHasResource(CloudleafDocumentSession *controller, NSString *prefix) {
    for (NSMenuItem *item in [controller menu].itemArray) {
        if ([item.title containsString:prefix]) {
            return YES;
        }
    }
    return NO;
}

static void verifyCoordinateMatrix(void) {
    // 5 屏组合：主屏 + 左负坐标副屏 + 右副屏 + 上副屏 + 下负坐标副屏（含菜单栏与 Dock 留空）。
    const CloudleafScreenMetrics screens[] = {
        {NSMakeRect(0, 0, 1440, 900), NSMakeRect(0, 60, 1440, 815)},           // 0: 主屏（Retina 逻辑坐标）
        {NSMakeRect(-1920, 0, 1920, 1080), NSMakeRect(-1920, 0, 1920, 1055)},  // 1: 左侧副屏（负 X）
        {NSMakeRect(1440, 0, 1920, 1080), NSMakeRect(1440, 0, 1920, 1055)},    // 2: 右侧副屏
        {NSMakeRect(0, 900, 1440, 900), NSMakeRect(0, 900, 1440, 875)},        // 3: 上方副屏
        {NSMakeRect(0, -900, 1440, 900), NSMakeRect(0, -900, 1440, 875)},      // 4: 下方副屏（负 Y）
    };
    const NSUInteger count = sizeof(screens) / sizeof(screens[0]);
    const NSRect fallback = screens[0].visibleFrame;
    const NSSize panel = NSMakeSize(244, 140);
    BOOL placed = NO;

    // 1. 主屏常规光标（含零宽 1D 竖线光标矩形 width=0, height=18）。
    NSPoint pt = cloudleafPlaceCandidateOrigin(NSMakeRect(400, 500, 0, 18), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 400) && approx(pt.y, 360), @"primary screen zero-width caret failed");

    // 2. 左侧副屏（负 X 坐标）+ 零宽光标：不得被主屏回退拉回主屏。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(-900, 500, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, -900) && approx(pt.y, 360), @"left negative-X secondary screen failed");

    // 3. 右侧副屏 + 零宽光标 + 靠右边缘收敛在右侧副屏 visibleFrame 内。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(3300, 500, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 1440 + 1920 - 244) && approx(pt.y, 360), @"right secondary screen clamping failed");

    // 4. 上方副屏。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(500, 1400, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 500) && approx(pt.y, 1260), @"top secondary screen failed");

    // 5. 下方副屏（负 Y 坐标）。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(500, -400, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 500) && approx(pt.y, -540), @"bottom negative-Y secondary screen failed");

    // 6. 光标位于屏幕底部（紧贴 Dock 上沿）：候选窗向上翻转至光标行上方。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(300, 80, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 300) && approx(pt.y, 100), @"bottom-edge flip above line failed");

    // 7. 光标位于屏幕顶部（紧贴菜单栏下方）：候选窗向下放置且不越出顶部。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(300, 855, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 300) && approx(pt.y, 715), @"top-edge placement failed");

    // 8. 滚动容器内光标轻微滚出左侧副屏左边缘：选最近屏幕（左侧副屏）而非跳主屏。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(-1950, 400, 0, 20), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, -1920) && approx(pt.y, 260), @"off-edge scrolled container nearest-screen failed");

    // 9. 竖排/横线退化光标（width=18, height=0）：同样有效并收敛在可见区域。
    pt = cloudleafPlaceCandidateOrigin(NSMakeRect(600, 400, 18, 0), panel, screens, count, fallback, &placed);
    require(placed && approx(pt.x, 600) && approx(pt.y, 260), @"vertical-text orientation anchor failed");

    // 10. 非法锚点（零矩形、负尺寸、NaN）：必须拒绝定位，绝不跳到主屏左下角 (0, 0)。
    (void)cloudleafPlaceCandidateOrigin(NSZeroRect, panel, screens, count, fallback, &placed);
    require(!placed, @"NSZeroRect should not be placed");
    (void)cloudleafPlaceCandidateOrigin(NSMakeRect(100, 100, -5, 18), panel, screens, count, fallback, &placed);
    require(!placed, @"negative width anchor should not be placed");
    (void)cloudleafPlaceCandidateOrigin(NSMakeRect(NAN, 100, 0, 18), panel, screens, count, fallback, &placed);
    require(!placed, @"NaN anchor should not be placed");
}

static void installMockTranslationBroker(void) {
    NSString *directory = [NSBundle.mainBundle.executablePath stringByDeletingLastPathComponent];
    NSString *helperPath = [directory stringByAppendingPathComponent:@"cloudleaf-translation-panel"];
    NSString *script =
        @"#!/usr/bin/env python3\n"
        "import json, struct, sys, time\n"
        "assert sys.argv[1] == '--native-broker'\n"
        "inp, out = sys.stdin.buffer, sys.stdout.buffer\n"
        "def recv():\n"
        "    hdr = inp.read(4)\n"
        "    if len(hdr) < 4: return None\n"
        "    (n,) = struct.unpack('>I', hdr)\n"
        "    return json.loads(inp.read(n).decode('utf-8'))\n"
        "def send(obj):\n"
        "    data = json.dumps(obj, ensure_ascii=False).encode('utf-8')\n"
        "    out.write(struct.pack('>I', len(data)) + data)\n"
        "    out.flush()\n"
        "start = recv()\n"
        "assert start and start['command'] == 'start'\n"
        "req = start['request']\n"
        "orig = start['original']\n"
        "if 'DELAY_LATE' in orig:\n"
        "    time.sleep(0.35)\n"
        "ready = {\n"
        "    'task_id': req['request_id'],\n"
        "    'version': 1,\n"
        "    'request': req,\n"
        "    'direction': start['direction'],\n"
        "    'provider': 'offline-replay',\n"
        "    'provider_version': 'r43a',\n"
        "    'config_revision': 1,\n"
        "    'text': '【译:' + orig + '】',\n"
        "}\n"
        "send({'protocol': 2, 'request': req, 'snapshot': {\n"
        "    'message': '译文已就绪', 'consent': None, 'ready': ready,\n"
        "    'needs_review': False, 'confirmation': None, 'terminal': True,\n"
        "}})\n"
        "check = recv()\n"
        "if check and check.get('command') == 'check_write':\n"
        "    send({'protocol': 2, 'request': req, 'snapshot': {\n"
        "        'message': '允许写入', 'consent': None, 'ready': ready,\n"
        "        'needs_review': False, 'confirmation': 1, 'terminal': True,\n"
        "    }})\n";
    NSError *error = nil;
    require([script writeToFile:helperPath atomically:YES encoding:NSUTF8StringEncoding error:&error],
            @"failed to write mock broker script");
    require(chmod(helperPath.UTF8String, 0700) == 0, @"failed to chmod mock broker script");
}

static BOOL startSelectionTask(CloudleafDocumentSession *controller, NSTimeInterval timeout) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:timeout];
    while (deadline.timeIntervalSinceNow > 0) {
        if ([controller replayStartTaskKind:CLOUDLEAF_TASK_SELECTION_EN_ZH]) {
            return YES;
        }
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
    }
    return NO;
}

static BOOL waitForTaskState(CloudleafDocumentSession *controller, uint32_t expectedState, NSTimeInterval timeout) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:timeout];
    while (deadline.timeIntervalSinceNow > 0) {
        [controller replayRefreshTask];
        if ([controller replayShownTask] != 0 && [controller replayShownTaskState] == expectedState) {
            return YES;
        }
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    }
    return NO;
}

static void verifySelectionReplacementCase(CloudleafDocumentSession *controller,
                                           ReplayClient *client,
                                           NSString *prefix,
                                           NSString *selected,
                                           NSString *suffix,
                                           NSString *label) {
    client.document = [[NSString stringWithFormat:@"%@%@%@", prefix, selected, suffix] mutableCopy];
    client.markedRange = NSMakeRange(NSNotFound, 0);
    const NSRange target = NSMakeRange(prefix.length, selected.length);
    client.selectedRange = target;
    const NSUInteger deliveriesBefore = client.deliveries.count;

    require(startSelectionTask(controller, 2.0),
            [NSString stringWithFormat:@"%@: failed to start selection translation", label]);
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0),
            [NSString stringWithFormat:@"%@: translation did not reach READY", label]);

    // 第一次确认：进入 PERMITTED 复核态。
    [controller replayConfirmTask];
    require(waitForTaskState(controller, CLOUDLEAF_TASK_PERMITTED, 5.0),
            [NSString stringWithFormat:@"%@: translation did not reach PERMITTED", label]);

    // 第二次确认：单次替换交付（Unknown 态，无自动重试）。
    [controller replayConfirmTask];
    NSString *expectedReplacement = [NSString stringWithFormat:@"【译:%@】", selected];
    NSString *expectedDoc = [NSString stringWithFormat:@"%@%@%@", prefix, expectedReplacement, suffix];
    require(client.deliveries.count == deliveriesBefore + 1,
            [NSString stringWithFormat:@"%@: delivery count mismatch", label]);
    require(NSEqualRanges(client.lastReplacement, target),
            [NSString stringWithFormat:@"%@: UTF-16 replacement range mismatch", label]);
    require([client.document isEqualToString:expectedDoc],
            [NSString stringWithFormat:@"%@: resulting document mismatch (got %@)", label, client.document]);
    // 确认后重复点击确认不得再次写入。
    [controller replayConfirmTask];
    require(client.deliveries.count == deliveriesBefore + 1,
            [NSString stringWithFormat:@"%@: duplicate confirm caused second write", label]);
}

static void verifySelectionMatrix(CloudleafDocumentSession *controller, ReplayClient *client, ReplayClient *other) {
    [controller activateServer:client];

    // 1–9: ASCII、中英混合、中文标点、Emoji、UTF-16 代理对、组合字符、反向选择规范化、跨行、多段。
    verifySelectionReplacementCase(controller, client, @"Lead ", @"Hello world", @" Tail", @"1-ascii");
    verifySelectionReplacementCase(controller, client, @"前缀", @"中英 mixed 123", @"后缀", @"2-mixed-zh-en");
    verifySelectionReplacementCase(controller, client, @"“", @"你好，世界！", @"”", @"3-zh-punct");
    verifySelectionReplacementCase(controller, client, @"😀", @"🚀🎉", @"🌟", @"4-emoji");
    // UTF-16 代理对（数学/音乐非 BMP 字符 U+1D11E + U+1F468 ZWJ 组合）。
    verifySelectionReplacementCase(controller, client, @"\U0001D11E", @"clef \U0001D11E text", @"\U0001F600", @"5-surrogate-pairs");
    // 组合字符（e + combining acute accent U+0301）。
    verifySelectionReplacementCase(controller, client, @"a", @"cafe\u0301 resume\u0301", @"z", @"6-combining-marks");
    // 反向选择在 AppKit 中以升序 NSRange 表达（锚点在末尾，光标在起点）。
    verifySelectionReplacementCase(controller, client, @"01234", @"reversed", @"56789", @"7-reversed-normalized");
    // 跨行选择。
    verifySelectionReplacementCase(controller, client, @"line0\n", @"line1\nline2", @"\nline3", @"8-multiline");
    // 多段编辑（连续两次不同段落替换）。
    verifySelectionReplacementCase(controller, client, @"P1\n\n", @"Paragraph Two", @"\n\nP3", @"9-multiparagraph");

    // 10. 翻译期间选区文本被修改：必须自动取消并拒绝写入。
    client.document = [@"before alpha after" mutableCopy];
    client.selectedRange = NSMakeRange(7, 5);
    NSUInteger deliveries = client.deliveries.count;
    require(startSelectionTask(controller, 2.0), @"10-mutated start failed");
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0), @"10-mutated ready failed");
    [client.document replaceCharactersInRange:NSMakeRange(7, 5) withString:@"bravo"];
    [controller replayConfirmTask];
    [controller replayRefreshTask];
    require(client.deliveries.count == deliveries && [client.document isEqualToString:@"before bravo after"],
            @"10-mutated selection was overwritten");

    // 11. 选区内容相同但位置偏移：必须拒绝写入。
    client.document = [@"same and same" mutableCopy];
    client.selectedRange = NSMakeRange(0, 4);
    require(startSelectionTask(controller, 2.0), @"11-moved start failed");
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0), @"11-moved ready failed");
    client.selectedRange = NSMakeRange(9, 4); // 内容仍是 "same"，但 UTF-16 位置已改变
    [controller replayConfirmTask];
    [controller replayRefreshTask];
    require(client.deliveries.count == deliveries && [client.document isEqualToString:@"same and same"],
            @"11-moved identical text was overwritten");

    // 12. 翻译期间客户端失焦：必须取消且不写入。
    client.document = [@"focus test" mutableCopy];
    client.selectedRange = NSMakeRange(0, 5);
    require(startSelectionTask(controller, 2.0), @"12-focus-loss start failed");
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0), @"12-focus-loss ready failed");
    [controller deactivateServer:client];
    [controller activateServer:other];
    [controller replayConfirmTask];
    require(client.deliveries.count == deliveries && [client.document isEqualToString:@"focus test"],
            @"12-focus-loss wrote to unfocused client");
    [controller deactivateServer:other];
    [controller activateServer:client];

    // 13. 文档关闭 / 选区清空变为 NSNotFound：必须取消且不写入。
    client.document = [@"closing doc" mutableCopy];
    client.selectedRange = NSMakeRange(0, 7);
    require(startSelectionTask(controller, 2.0), @"13-doc-close start failed");
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0), @"13-doc-close ready failed");
    client.document = [@"" mutableCopy];
    client.selectedRange = NSMakeRange(NSNotFound, 0);
    [controller replayConfirmTask];
    [controller replayRefreshTask];
    require(client.deliveries.count == deliveries && [controller replayShownTask] == 0,
            @"13-doc-close did not cancel task");

    // 14. 翻译结果迟到（中途失焦/更改选区后才返回）：不得重新打开或写入。
    client.document = [@"DELAY_LATE body" mutableCopy];
    client.selectedRange = NSMakeRange(0, 10);
    require(startSelectionTask(controller, 2.0), @"14-late start failed");
    [controller deactivateServer:client];
    [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.45]];
    [controller activateServer:client];
    [controller replayRefreshTask];
    require([controller replayShownTask] == 0 && client.deliveries.count == deliveries &&
            [client.document isEqualToString:@"DELAY_LATE body"],
            @"14-late result leaked into reactivated session");

    // 15. 重复点击确认（在 READY 态之后、PERMITTED 态连续两次确认）只能单次交付。
    client.document = [@"double confirm check" mutableCopy];
    client.selectedRange = NSMakeRange(0, 6);
    require(startSelectionTask(controller, 2.0), @"15-dup start failed");
    require(waitForTaskState(controller, CLOUDLEAF_TASK_READY, 5.0), @"15-dup ready failed");
    [controller replayConfirmTask];
    require(waitForTaskState(controller, CLOUDLEAF_TASK_PERMITTED, 5.0), @"15-dup permitted failed");
    [controller replayConfirmTask];
    [controller replayConfirmTask];
    [controller replayConfirmTask];
    require(client.deliveries.count == deliveries + 1 &&
            [client.document isEqualToString:@"【译:double】 confirm check"],
            @"15-duplicate confirm delivered more than once");
}

int main(int argc, char *argv[]) {
    @autoreleasepool {
        require(argc == 3, @"expected exact temporary configuration and user paths");
        [NSApplication sharedApplication];
        verifyCoordinateMatrix();
        installMockTranslationBroker();

        NSString *config = [NSString stringWithUTF8String:argv[1]];
        NSString *users = [NSString stringWithUTF8String:argv[2]];
        __attribute__((objc_precise_lifetime)) NSData *configBytes = [config dataUsingEncoding:NSUTF8StringEncoding];
        __attribute__((objc_precise_lifetime)) NSData *usersBytes = [users dataUsingEncoding:NSUTF8StringEncoding];
        CloudleafRuntime *runtime = cloudleaf_runtime_new(dataText(configBytes), dataText(usersBytes));
        require(runtime != NULL, @"shared runtime was not constructed");
        NSString *connection = [@"org.cloudleaf.replay." stringByAppendingString:NSUUID.UUID.UUIDString];
        __attribute__((objc_precise_lifetime)) IMKServer *server =
            [[IMKServer alloc] initWithName:connection bundleIdentifier:NSBundle.mainBundle.bundleIdentifier];
        require(server != nil, @"isolated IMK SDK server was not constructed");
        ReplayClient *first = [[ReplayClient alloc] init];
        ReplayClient *other = [[ReplayClient alloc] init];
        CloudleafDocumentSession *controller = [[CloudleafDocumentSession alloc] initWithRuntime:runtime];
        require(controller != nil, @"IMK document session was not constructed");

        [controller activateServer:first];
        NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:20];
        BOOL activeResource = NO;
        while (!activeResource && deadline.timeIntervalSinceNow > 0) {
            activeResource = menuHasResource(controller, @"03891e9e7540");
            if (!activeResource) {
                [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.2]];
            }
        }
        require(activeResource, @"approved CC-CEDICT did not reach IMK");

        // 新建独立 Session 必须立即继承已核验生产快照，绝不回退 64 条原型词典。
        CloudleafDocumentSession *secondSession = [[CloudleafDocumentSession alloc] initWithRuntime:runtime];
        require(secondSession != nil, @"second IMK document session was not constructed");
        require(menuHasResource(secondSession, @"03891e9e7540"),
                @"new IMK session fell back to startup dictionary instead of inheriting production snapshot");
        secondSession = nil;

        NSMenuItem *mode = [controller menu].itemArray.firstObject;
        require([controller performMenuCommand:mode.action info:@{
            kIMKCommandMenuItemName: mode, kIMKCommandClientName: other
        }], @"stale menu command did not resolve locally");
        require(press(controller, first, @"n") && press(controller, first, @"\033"),
                @"stale client changed the input mode");
        require([controller performMenuCommand:mode.action info:@{
            kIMKCommandMenuItemName: mode, kIMKCommandClientName: first
        }] && !press(controller, first, @"n"), @"current client could not switch to English");
        mode = [controller menu].itemArray.firstObject;
        require([controller performMenuCommand:mode.action info:@{
            kIMKCommandMenuItemName: mode, kIMKCommandClientName: first
        }], @"current client could not switch back to Chinese");

        // 覆盖真实 attributesForCharacterIndex:lineHeightRectangle:（含零宽光标与末尾索引回退）。
        first.failEndIndexRect = YES;
        first.rectQueryCount = 0;
        nihao(controller, first);
        require([first.document isEqualToString:@"😀nihao"] && NSEqualRanges(first.markedRange, NSMakeRange(2, 5)) &&
                NSEqualRanges(first.selectedRange, NSMakeRange(7, 0)), @"UTF-16 marked text or caret differs");
        require(first.rectQueryCount > 0 && first.lastQueriedIndex == 0,
                @"end-of-marked-text fallback to index 0 did not run");
        first.failEndIndexRect = NO;

        // 非法零矩形锚点必须隐藏候选窗，不能跳到主屏左下角。
        first.failAllRect = YES;
        require(press(controller, first, @"\x7f"), @"backspace failed");
        require(![controller replayCandidatesVisible], @"unusable zero rect left candidate window visible");
        first.failAllRect = NO;
        require(press(controller, first, @"o"), @"retyping o failed");
        require(!press(controller, other, @"a"), @"inactive client supplied a key");

        __weak ReplayClient *weakFirst = first;
        first.afterDelivery = ^{
            [controller deactivateServer:weakFirst];
            [controller activateServer:other];
        };
        require(press(controller, first, @" "), @"candidate selection key was not handled");
        first.afterDelivery = nil;
        require([first.deliveries isEqualToArray:@[@"你好"]] && NSEqualRanges(first.lastReplacement, NSMakeRange(2, 5)) &&
                [first.document isEqualToString:@"😀你好"], @"exactly-once native replacement failed");
        [controller commitComposition:first];
        require(first.deliveries.count == 1 && !other.deliveries.count, @"old client committed to new document");

        // 普通中文输入覆写选中文本（不再因 selection.length != 0 被拒绝）。
        other.document = [@"前hello后" mutableCopy];
        other.markedRange = NSMakeRange(NSNotFound, 0);
        other.selectedRange = NSMakeRange(1, 5);
        nihao(controller, other);
        require([other.document isEqualToString:@"前nihao后"] && NSEqualRanges(other.markedRange, NSMakeRange(1, 5)),
                @"ordinary Chinese typing did not replace active selection");
        require(press(controller, other, @" "), @"space commit after selection overwrite failed");
        require([other.document isEqualToString:@"前你好后"], @"final committed text after selection overwrite differs");

        // 选中文本时直接输入中文标点同样安全覆写选区。
        other.document = [@"😀world!" mutableCopy];
        other.markedRange = NSMakeRange(NSNotFound, 0);
        other.selectedRange = NSMakeRange(2, 5);
        require(press(controller, other, @","), @"punctuation over selection was not handled");
        require([other.document isEqualToString:@"😀，!"], @"punctuation did not replace selection cleanly");

        other.document = [@"😀" mutableCopy];
        other.markedRange = NSMakeRange(NSNotFound, 0);
        other.selectedRange = NSMakeRange(2, 0);
        [other.deliveries removeAllObjects];

        nihao(controller, other);
        [controller commitComposition:other];
        require([other.deliveries isEqualToArray:@[@"nihao"]], @"client end did not preserve original text");
        nihao(controller, other);
        [controller cancelComposition];
        require([other.deliveries isEqualToArray:@[@"nihao", @"nihao"]], @"framework cancel did not restore original");

        nihao(controller, other);
        const NSRange external = other.markedRange;
        [other.document replaceCharactersInRange:external withString:@"changed"];
        require(!press(controller, other, @" "), @"external mark did not prevent selection");
        require(other.deliveries.count == 2 && [other.document hasSuffix:@"changed"], @"external text was overwritten");

        [controller deactivateServer:other];

        // 15 项选区翻译替换完整性矩阵（全部维持 Unknown，无自动重试与自动学习）。
        ReplayClient *selectionClient = [[ReplayClient alloc] init];
        verifySelectionMatrix(controller, selectionClient, other);

        // 确认 Unknown 提交未在用户目录产生任何自动学习或词库数据文件（仅允许锁文件 .writer.guard）。
        NSArray<NSString *> *userEntries = [[NSFileManager defaultManager] contentsOfDirectoryAtPath:users error:NULL];
        for (NSString *entry in userEntries) {
            require([entry isEqualToString:@".writer.guard"],
                    [NSString stringWithFormat:@"Unknown IMK commits unexpectedly wrote user file: %@", entry]);
        }

        [controller deactivateServer:selectionClient];
        controller = nil;
        cloudleaf_runtime_free(runtime);
        puts("IMK adapter replay passed with controlled clients: production snapshot inheritance, "
             "coordinate matrix (10 cases), selection overwrite, 15-case Unicode selection replacement, "
             "UTF-16 mark and replacement, client isolation, reentrant focus, original and external change");
        return 0;
    }
}

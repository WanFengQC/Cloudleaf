#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <InputMethodKit/InputMethodKit.h>
#include <stdint.h>

#include "cloudleaf_native.h"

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

@interface CloudleafInputController : IMKInputController
@end

@implementation CloudleafInputController {
    CloudleafSession *_session;
    __weak id<IMKTextInput, NSObject> _focusedClient;
    NSPanel *_candidates;
    NSString *_ownedText;
    NSRange _ownedRange;
    BOOL _active;
}

- (instancetype)initWithServer:(IMKServer *)server delegate:(id)delegate client:(id)client {
    self = [super initWithServer:server delegate:delegate client:client];
    if (self) {
        _session = cloudleaf_session_new();
        _ownedRange = NSMakeRange(NSNotFound, 0);
    }
    return self;
}

- (void)dealloc {
    [_candidates orderOut:nil];
    cloudleaf_session_free(_session);
}

- (void)activateServer:(id)sender {
    _active = YES;
    _focusedClient = sender;
    cloudleaf_session_lifecycle(_session, CLOUDLEAF_ACTIVATE);
}

- (BOOL)ownsCurrentMark:(id<IMKTextInput, NSObject>)client {
    if (!_ownedText || _ownedRange.location == NSNotFound || _ownedRange.length != _ownedText.length ||
        !NSEqualRanges(client.markedRange, _ownedRange)) {
        return NO;
    }
    const NSRange selection = client.selectedRange;
    if (selection.location < _ownedRange.location ||
        selection.location - _ownedRange.location > _ownedRange.length ||
        selection.length > _ownedRange.length - (selection.location - _ownedRange.location)) {
        return NO;
    }
    return [[client attributedSubstringFromRange:_ownedRange].string isEqualToString:_ownedText];
}

- (void)finishWithoutDelivery:(id<IMKTextInput, NSObject>)client lifecycle:(uint32_t)event {
    const NSRange old = _ownedRange;
    const BOOL owns = client && [self ownsCurrentMark:client];
    _ownedText = nil;
    _ownedRange = NSMakeRange(NSNotFound, 0);
    cloudleaf_session_lifecycle(_session, event);
    [_candidates orderOut:nil];
    if (owns) {
        [client setMarkedText:@"" selectionRange:NSMakeRange(0, 0) replacementRange:old];
    }
}

- (void)deactivateServer:(id)sender {
    id<IMKTextInput, NSObject> client = _focusedClient;
    _active = NO;
    _focusedClient = nil;
    [self finishWithoutDelivery:(sender == client ? client : nil) lifecycle:CLOUDLEAF_DEACTIVATE];
}

- (NSUInteger)recognizedEvents:(id)sender {
    (void)sender;
    return NSEventMaskKeyDown;
}

- (BOOL)handleEvent:(NSEvent *)event client:(id)sender {
    uint32_t kind = 0;
    uint32_t scalar = 0;
    if (!_active || !_session || sender != _focusedClient || !supportedClient(sender) ||
        IsSecureEventInputEnabled() || !normalize(event, &kind, &scalar)) {
        return NO;
    }
    id<IMKTextInput, NSObject> client = sender;
    if (_ownedText && ![self ownsCurrentMark:client]) {
        [self finishWithoutDelivery:nil lifecycle:CLOUDLEAF_FOCUS_LOST];
        return NO;
    }
    if (!_ownedText) {
        const NSRange selection = client.selectedRange;
        if (selection.location == NSNotFound || selection.length != 0) {
            return NO;
        }
    }
    if (!cloudleaf_session_key(_session, kind, scalar)) {
        return NO;
    }
    [self publishTo:client];
    return YES;
}

- (void)hidePalettes {
    [_candidates orderOut:nil];
}

- (void)cancelComposition {
    [self finishWithoutDelivery:_focusedClient lifecycle:CLOUDLEAF_FOCUS_LOST];
}

- (void)commitComposition:(id)sender {
    // 失焦或应用请求结束组合不合成一次隐式选词。
    if (sender == _focusedClient) {
        [self finishWithoutDelivery:sender lifecycle:CLOUDLEAF_FOCUS_LOST];
    }
}

- (void)publishTo:(id<IMKTextInput, NSObject>)client {
    NSString *result = copyText(cloudleaf_session_take_unknown(_session));
    if (result.length) {
        const NSRange target = _ownedText ? _ownedRange : NSMakeRange(NSNotFound, 0);
        _ownedText = nil;
        _ownedRange = NSMakeRange(NSNotFound, 0);
        // IMK 的 void 调用没有客户端文档回执，Rust 已退休此次源事务。
        [client insertText:result replacementRange:target];
        if (!_ownedText) {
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
    const NSRange target = _ownedText ? _ownedRange : NSMakeRange(NSNotFound, 0);
    [client setMarkedText:composition selectionRange:NSMakeRange(frame.cursor_utf16, 0)
          replacementRange:target];
    if (!_active || client != _focusedClient || cloudleaf_session_frame(_session).revision != frame.revision) {
        return;
    }
    _ownedText = composition;
    _ownedRange = client.markedRange;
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
    NSRect anchor = NSZeroRect;
    if (!frame.candidate_count || _ownedRange.location == NSNotFound ||
        ![client respondsToSelector:@selector(attributesForCharacterIndex:lineHeightRectangle:)]) {
        [_candidates orderOut:nil];
        return;
    }
    [client attributesForCharacterIndex:frame.cursor_utf16 lineHeightRectangle:&anchor];
    if (!_active || client != _focusedClient || cloudleaf_session_frame(_session).revision != frame.revision ||
        NSIsEmptyRect(anchor)) {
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
        NSString *title = [NSString stringWithFormat:@"%lu  %@", (unsigned long)(index - frame.page_start + 1), text];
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
    const CGFloat fullHeight = NSHeight(_candidates.frame);
    NSRect bounds = (_candidates.screen ?: NSScreen.mainScreen).visibleFrame;
    for (NSScreen *screen in NSScreen.screens) {
        if (NSIntersectsRect(screen.frame, anchor)) {
            bounds = screen.visibleFrame;
            break;
        }
    }
    CGFloat y = NSMinY(anchor) - fullHeight;
    if (y < NSMinY(bounds)) {
        y = NSMaxY(anchor);
    }
    [_candidates setFrameOrigin:NSMakePoint(
        MAX(NSMinX(bounds), MIN(NSMinX(anchor), NSMaxX(bounds) - width)),
        MAX(NSMinY(bounds), MIN(y, NSMaxY(bounds) - fullHeight)))];
    [_candidates orderFrontRegardless];
}

@end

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

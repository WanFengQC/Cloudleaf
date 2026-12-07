#define CLOUDLEAF_IMK_REPLAY 1
#import "main.m"
#include <stdio.h>

@interface ReplayClient : NSObject
@property(nonatomic, strong) NSMutableString *document;
@property(nonatomic) NSRange markedRange;
@property(nonatomic) NSRange selectedRange;
@property(nonatomic, strong) NSMutableArray<NSString *> *deliveries;
@property(nonatomic) NSRange lastReplacement;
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
    }
    return self;
}

- (NSAttributedString *)attributedSubstringFromRange:(NSRange)range {
    return [[NSAttributedString alloc] initWithString:[_document substringWithRange:range]];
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

int main(int argc, char *argv[]) {
    @autoreleasepool {
        require(argc == 3, @"expected exact temporary configuration and user paths");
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
            for (NSMenuItem *item in [controller menu].itemArray) {
                activeResource |= [item.title containsString:@"03891e9e7540"];
            }
            if (!activeResource) {
                [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.2]];
            }
        }
        require(activeResource, @"approved CC-CEDICT did not reach IMK");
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
        nihao(controller, first);
        require([first.document isEqualToString:@"😀nihao"] && NSEqualRanges(first.markedRange, NSMakeRange(2, 5)) &&
                NSEqualRanges(first.selectedRange, NSMakeRange(7, 0)), @"UTF-16 marked text or caret differs");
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
        controller = nil;
        cloudleaf_runtime_free(runtime);
        puts("IMK adapter replay passed with controlled clients: UTF-16 mark and replacement, client isolation, reentrant focus, original and external change");
        return 0;
    }
}

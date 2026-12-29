#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <objc/runtime.h>
#include <string.h>

/** Loaded into the debug shell by `app.mjs`: the app never activates or shows a window.
 * Files in `CA_DRIVE` drive the page: `.js` an async body, `.shot` a snapshot path, `.mouse`
 * "x y" in page pixels and how many ms the button stays down, `.key` typed text, `.views` the
 * windows and their native views, `.close`. Each answers in `.out`. */

static void replace(Class type, SEL name, IMP with) {
    Method method = class_getInstanceMethod(type, name);
    if (method) method_setImplementation(method, with);
}

static void quiet(NSWindow *window) {
    window.alphaValue = 0;
    window.ignoresMouseEvents = YES;
    [window orderBack:nil];
}

static void stay(id self, SEL name) {}
static void stayWith(id self, SEL name, BOOL flag) {}
static void behind(id self, SEL name, id sender) { quiet(self); }
static void behindNow(id self, SEL name) { quiet(self); }

static IMP setPolicy;
static BOOL accessory(id self, SEL name, NSInteger wanted) {
    return ((BOOL (*)(id, SEL, NSInteger))setPolicy)(self, name, NSApplicationActivationPolicyProhibited);
}

static WKWebView *webviewIn(NSView *view) {
    if ([view isKindOfClass:WKWebView.class]) return (WKWebView *)view;
    for (NSView *child in view.subviews) {
        WKWebView *found = webviewIn(child);
        if (found) return found;
    }
    return nil;
}

static void answer(NSString *folder, NSString *stem, id value, NSError *error) {
    NSDictionary *body = error
        ? @{@"error": error.userInfo[@"WKJavaScriptExceptionMessage"] ?: error.localizedDescription}
        : @{@"value": value ?: NSNull.null};
    NSData *data = [NSJSONSerialization dataWithJSONObject:body options:NSJSONWritingFragmentsAllowed error:nil];
    NSString *out = [folder stringByAppendingPathComponent:[stem stringByAppendingPathExtension:@"out"]];
    [data writeToFile:out atomically:YES];
}

static void button(WKWebView *web, NSEventType type, NSPoint point) {
    NSEvent *event = [NSEvent mouseEventWithType:type location:point modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:web.window.windowNumber
        context:nil eventNumber:0 clickCount:1 pressure:1];
    if (type == NSEventTypeLeftMouseDown) [web mouseDown:event];
    else [web mouseUp:event];
}

static void mouse(WKWebView *web, NSString *text, void (^done)(void)) {
    NSArray<NSString *> *at = [text componentsSeparatedByString:@" "];
    CGFloat bar = web.safeAreaInsets.top;
    NSPoint point = [web convertPoint:NSMakePoint(at[0].doubleValue, at[1].doubleValue + bar) toView:nil];
    double held = at.count > 2 ? at[2].doubleValue : 0;
    button(web, NSEventTypeLeftMouseDown, point);
    void (^up)(void) = ^{
        button(web, NSEventTypeLeftMouseUp, point);
        done();
    };
    if (held <= 0) up();
    else dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(held * NSEC_PER_MSEC)), dispatch_get_main_queue(), up);
}

static void key(WKWebView *web, NSString *text) {
    [web.window makeFirstResponder:web];
    for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
        NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue location:NSZeroPoint modifierFlags:0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:web.window.windowNumber
            context:nil characters:text charactersIgnoringModifiers:text isARepeat:NO keyCode:0];
        if (event.type == NSEventTypeKeyDown) [web keyDown:event];
        else [web keyUp:event];
    }
}

static void describe(NSView *view, NSMutableArray *into, NSView *root) {
    NSRect box = [view convertRect:view.bounds toView:root];
    CGFloat top = root.isFlipped ? box.origin.y : root.bounds.size.height - NSMaxY(box);
    [into addObject:@{@"class": NSStringFromClass(view.class), @"x": @(box.origin.x), @"y": @(top),
        @"width": @(box.size.width), @"height": @(box.size.height), @"hidden": @(view.isHiddenOrHasHiddenAncestor),
        @"text": [view.accessibilityValue isKindOfClass:NSString.class] ? view.accessibilityValue : @""}];
    if ([view isKindOfClass:WKWebView.class]) return;
    for (NSView *child in view.subviews) describe(child, into, root);
}

static NSArray *windows(void) {
    NSMutableArray *found = [NSMutableArray array];
    for (NSWindow *window in NSApp.windows) {
        NSMutableArray *views = [NSMutableArray array];
        if (window.contentView) describe(window.contentView, views, window.contentView);
        [found addObject:@{@"class": NSStringFromClass(window.class), @"visible": @(window.isVisible),
            @"alpha": @(window.alphaValue), @"views": views}];
    }
    return found;
}

static void run(NSString *folder, NSString *file, WKWebView *web) {
    NSString *path = [folder stringByAppendingPathComponent:file];
    NSString *stem = file.stringByDeletingPathExtension;
    NSString *text = [NSString stringWithContentsOfFile:path encoding:NSUTF8StringEncoding error:nil];
    [NSFileManager.defaultManager removeItemAtPath:path error:nil];
    if ([file.pathExtension isEqualToString:@"js"]) {
        [web callAsyncJavaScript:text arguments:nil inFrame:nil inContentWorld:WKContentWorld.pageWorld
               completionHandler:^(id value, NSError *error) { answer(folder, stem, value, error); }];
    } else if ([file.pathExtension isEqualToString:@"shot"]) {
        [web takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
            NSData *tiff = image.TIFFRepresentation;
            NSData *png = tiff ? [[NSBitmapImageRep imageRepWithData:tiff]
                representationUsingType:NSBitmapImageFileTypePNG properties:@{}] : nil;
            [png writeToFile:text atomically:YES];
            answer(folder, stem, png ? text : nil, error);
        }];
    } else if ([file.pathExtension isEqualToString:@"views"]) {
        answer(folder, stem, windows(), nil);
    } else if ([file.pathExtension isEqualToString:@"size"]) {
        NSArray<NSString *> *size = [text componentsSeparatedByString:@" "];
        [web.window setContentSize:NSMakeSize(size[0].doubleValue, size[1].doubleValue)];
        answer(folder, stem, nil, nil);
    } else if ([file.pathExtension isEqualToString:@"mouse"]) {
        mouse(web, text, ^{ answer(folder, stem, text, nil); });
    } else if ([file.pathExtension isEqualToString:@"key"]) {
        key(web, text);
        answer(folder, stem, text, nil);
    } else {
        [web.window performClose:nil];
        answer(folder, stem, @"closed", nil);
    }
}

/** WebKit counts a window that is never shown as hidden, slows its page's timers and then stops
 * them, unlike those of a window the owner sees. This turns that check off and has WebKit look
 * again, which it does only when told of a change. */
static void see(WKWebView *web) {
    static BOOL done = NO;
    if (done) return;
    done = YES;
    SEL occlusion = NSSelectorFromString(@"_setWindowOcclusionDetectionEnabled:");
    NSCAssert([web respondsToSelector:occlusion], @"WebKit can count a covered window as seen");
    ((void (*)(id, SEL, BOOL))[web methodForSelector:occlusion])(web, occlusion, NO);
    [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidChangeOcclusionStateNotification object:web.window];
}

static void poll(NSString *folder) {
    WKWebView *web = nil;
    for (NSWindow *window in NSApp.windows) web = web ?: webviewIn(window.contentView);
    if (web.window && !web.loading && web.URL) {
        see(web);
        NSString *ready = [folder stringByAppendingPathComponent:@"ready"];
        NSNumber *content = [web valueForKey:@"_webProcessIdentifier"];
        NSNumber *network = [web.configuration.websiteDataStore valueForKey:@"_networkProcessIdentifier"];
        if (content.intValue > 0 && network.intValue > 0 && ![NSFileManager.defaultManager fileExistsAtPath:ready]) {
            NSString *pids = [NSString stringWithFormat:@"%@ %@", content, network];
            [pids writeToFile:ready atomically:YES encoding:NSUTF8StringEncoding error:nil];
        }
        for (NSString *file in [NSFileManager.defaultManager contentsOfDirectoryAtPath:folder error:nil]) {
            if ([@[@"js", @"shot", @"mouse", @"key", @"size", @"views", @"close"] containsObject:file.pathExtension]) run(folder, file, web);
        }
    }
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ poll(folder); });
}

__attribute__((constructor)) static void drive(void) {
    const char *folder = getenv("CA_DRIVE");
    if (!folder || strcmp(getprogname(), "crazyagent-desktop-shell") != 0) return;
    unsetenv("DYLD_INSERT_LIBRARIES");
    replace(NSApplication.class, @selector(activateIgnoringOtherApps:), (IMP)stayWith);
    replace(NSApplication.class, NSSelectorFromString(@"activate"), (IMP)stay);
    setPolicy = method_getImplementation(class_getInstanceMethod(NSApplication.class, @selector(setActivationPolicy:)));
    replace(NSApplication.class, @selector(setActivationPolicy:), (IMP)accessory);
    replace(NSWindow.class, @selector(makeKeyAndOrderFront:), (IMP)behind);
    replace(NSWindow.class, @selector(orderFront:), (IMP)behind);
    replace(NSWindow.class, @selector(orderFrontRegardless), (IMP)behindNow);
    NSString *drop = @(folder);
    dispatch_async(dispatch_get_main_queue(), ^{ poll(drop); });
}

#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <QuartzCore/CATransaction.h>
#import <dlfcn.h>
#import <objc/runtime.h>
#include <string.h>

/** Loaded into the debug shell by `app.mjs`: the app never activates or shows a window.
 * Files in `CA_DRIVE` drive the page: `.js` an async body, `.shot` a snapshot path, `.mouse`
 * "x y" in page pixels, how many ms the button stays down and `other` when another button is down as it is released, `.key` typed text, `.type` keys on the terminal view, `.picture` a path for the window, `.responder` which view has the keys, `.views` the
 * windows and their native views, `.editortype` keys on the editor view when it has them, `.editormouse` a press on it, `.compose` a path for the page with
 * the editor view drawn on it, `.editorjs` a script in the page of the editor the main window shows,
 * `.stroke` one key with a key code, `.menus` the app menu's titles, `.capture` what the editor
 * view says to a page that asks for the camera, `.quit`, `.close`. For the editor's own window,
 * named by its title: `.ownjs` a script in its page, `.owntype` keys, `.ownframe` a new place,
 * `.ownpicture` a path for it, title bar and all. `.back` times how long the editor takes to
 * show in the main window. Each answers in `.out`. The owner's clipboard is never touched: the
 * app gets a pasteboard of its own. */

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

/** The page's web view under a view, never an editor view, which loads over http. */
static WKWebView *webviewIn(NSView *view) {
    if ([view isKindOfClass:WKWebView.class]) return [((WKWebView *)view).URL.scheme isEqualToString:@"http"] ? nil : (WKWebView *)view;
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

static NSUInteger pressed;

/** The mouse buttons WebKit counts as down: the driver's own, never those of the owner's mouse. */
static NSUInteger pressedButtons(id self, SEL name) { return pressed; }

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
    NSUInteger left = at.count > 3 && [at[3] isEqualToString:@"other"] ? 1 << 1 : 0;
    pressed = 1;
    button(web, NSEventTypeLeftMouseDown, point);
    void (^up)(void) = ^{
        pressed = left;
        button(web, NSEventTypeLeftMouseUp, point);
        pressed = 0;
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
    if ([view isKindOfClass:WKWebView.class]) {
        NSMutableDictionary *last = [into.lastObject mutableCopy];
        last[@"http"] = @([((WKWebView *)view).URL.scheme isEqualToString:@"http"]);
        last[@"pid"] = [view valueForKey:@"_webProcessIdentifier"] ?: @0;
        into[into.count - 1] = last;
        return;
    }
    for (NSView *child in view.subviews) describe(child, into, root);
}

static NSArray *windows(void) {
    NSMutableArray *found = [NSMutableArray array];
    for (NSWindow *window in NSApp.windows) {
        NSMutableArray *views = [NSMutableArray array];
        if (window.contentView) describe(window.contentView, views, window.contentView);
        [found addObject:@{@"class": NSStringFromClass(window.class), @"visible": @(window.isVisible),
            @"alpha": @(window.alphaValue), @"title": window.title ?: @"", @"frame": NSStringFromRect(window.frame),
            @"bar": @(window.contentView.frame.size.height - window.contentLayoutRect.size.height), @"views": views}];
    }
    return found;
}

/** The first native terminal view shown under a view, or nothing. */
static NSView *terminalIn(NSView *view) {
    if ([NSStringFromClass(view.class) isEqualToString:@"CrazyAgentNativeTerminalView"] && !view.isHiddenOrHasHiddenAncestor) return view;
    for (NSView *child in view.subviews) {
        NSView *found = terminalIn(child);
        if (found) return found;
    }
    return nil;
}

/** Presses the keys of a text on the terminal view itself, a return by its own key code, and
 * answers whether a view was there. The app is not brought forward. */
static NSNumber *typeKeys(WKWebView *web, NSString *text) {
    NSView *view = terminalIn(web.window.contentView);
    if (!view) return @NO;
    [web.window makeFirstResponder:view];
    for (NSUInteger at = 0; at < text.length; at++) {
        NSString *one = [text substringWithRange:NSMakeRange(at, 1)];
        unsigned short code = [one isEqualToString:@"\r"] ? 36 : 0;
        NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:web.window.windowNumber
            context:nil characters:one charactersIgnoringModifiers:one isARepeat:NO keyCode:code];
        [view keyDown:event];
    }
    return @YES;
}

/** Types keys on the view that has them, when that view is a web view on an http address: the
 * editor's. Answers NO otherwise, so a test cannot give the editor keys it did not have. */
static NSNumber *typeInEditor(NSWindow *window, NSString *text) {
    NSView *keys = [window.firstResponder isKindOfClass:NSView.class] ? (NSView *)window.firstResponder : nil;
    NSView *view = keys;
    while (view && ![view isKindOfClass:WKWebView.class]) view = view.superview;
    if (![((WKWebView *)view).URL.scheme isEqualToString:@"http"]) return @NO;
    for (NSUInteger at = 0; at < text.length; at++) {
        NSString *one = [text substringWithRange:NSMakeRange(at, 1)];
        for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
            NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue location:NSZeroPoint modifierFlags:0
                timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
                context:nil characters:one charactersIgnoringModifiers:one isARepeat:NO keyCode:0];
            if (event.type == NSEventTypeKeyDown) [keys keyDown:event];
            else [keys keyUp:event];
        }
    }
    return @YES;
}

/** Presses one key on the view that has the keys, with Command held or not. Input: the key
 * code, the character and `cmd` or `bare`, spaced. */
static void stroke(NSWindow *window, NSString *text) {
    NSArray<NSString *> *parts = [text componentsSeparatedByString:@" "];
    NSString *one = [parts[1] isEqualToString:@"escape"] ? @"\x1b" : parts[1];
    NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:[parts[2] isEqualToString:@"cmd"] ? NSEventModifierFlagCommand : 0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
        context:nil characters:one charactersIgnoringModifiers:one isARepeat:NO keyCode:(unsigned short)parts[0].intValue];
    if ([window performKeyEquivalent:event]) return;
    [window sendEvent:event];
}

/** The titles of the app menu's items, one list for each of its menus. */
static NSArray *menus(void) {
    NSMutableArray *all = [NSMutableArray array];
    for (NSMenuItem *top in NSApp.mainMenu.itemArray) {
        NSMutableArray *titles = [NSMutableArray array];
        for (NSMenuItem *item in top.submenu.itemArray) if (!item.isSeparatorItem) [titles addObject:item.title];
        [all addObject:titles];
    }
    return all;
}

/** Writes a picture of the app's own window, the native views included, and answers the red,
 * green and blue of the terminal near its lower right corner, or nothing with no terminal. The
 * window stays behind every other one and is all but clear for the one capture, which the
 * picture then undoes, so its colours are coarse. */
static NSString *windowPicture(WKWebView *web, NSString *path) {
    CGImageRef (*capture)(CGRect, uint32_t, uint32_t, uint32_t) = dlsym(RTLD_DEFAULT, "CGWindowListCreateImage");
    NSView *view = terminalIn(web.window.contentView);
    if (!capture || !view) return nil;
    NSWindow *window = web.window;
    window.alphaValue = 0.05;
    [(id)NSClassFromString(@"CATransaction") flush];
    CGImageRef image = capture(CGRectNull, 1 << 3, (uint32_t)window.windowNumber, 1);
    window.alphaValue = 0;
    if (!image) return nil;
    size_t wide = CGImageGetWidth(image), high = CGImageGetHeight(image);
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef draw = CGBitmapContextCreate(NULL, wide, high, 8, wide * 4, space, (uint32_t)kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(space);
    CGContextDrawImage(draw, CGRectMake(0, 0, wide, high), image);
    CGImageRelease(image);
    uint8_t *bytes = CGBitmapContextGetData(draw);
    for (size_t at = 0; at < wide * high * 4; at += 4) {
        unsigned alpha = bytes[at + 3];
        for (int part = 0; part < 3; part++) bytes[at + part] = alpha ? (uint8_t)MIN(255, bytes[at + part] * 255 / alpha) : 0;
        bytes[at + 3] = 255;
    }
    NSRect box = [view convertRect:view.bounds toView:nil];
    CGFloat scale = wide / window.frame.size.width;
    size_t x = (size_t)((NSMaxX(box) - 12) * scale);
    size_t y = (size_t)((window.frame.size.height - NSMinY(box) - 12) * scale);
    uint8_t *point = bytes + (MIN(y, high - 1) * wide + MIN(x, wide - 1)) * 4;
    NSString *colour = [NSString stringWithFormat:@"%d %d %d", point[0], point[1], point[2]];
    CGImageRef clear = CGBitmapContextCreateImage(draw);
    NSBitmapImageRep *shot = [[NSBitmapImageRep alloc] initWithCGImage:clear];
    CGImageRelease(clear);
    CGContextRelease(draw);
    [[shot representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
    return colour;
}

static void save(NSImage *image, NSString *path) {
    NSBitmapImageRep *bits = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
    [[bits representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
}

/** The editor view a window shows, or nothing. */
static WKWebView *editorIn(NSWindow *window) {
    for (NSView *each in window.contentView.subviews) {
        if ([each isKindOfClass:WKWebView.class] && !each.isHidden && [((WKWebView *)each).URL.scheme isEqualToString:@"http"]) return (WKWebView *)each;
    }
    return nil;
}

/** The editor's own window of a title, or nothing. */
static NSWindow *ownWindow(NSString *title) {
    for (NSWindow *window in NSApp.windows) {
        if ([window.title isEqualToString:title] && window.isVisible && editorIn(window) && !webviewIn(window.contentView)) return window;
    }
    return nil;
}

/** Writes a picture of the editor's own window: its bar as the window draws it and the editor
 * as it draws itself, so it needs no unlocked screen. */
static void ownPicture(NSWindow *window, NSString *path, void (^told)(NSError *)) {
    WKWebView *editor = editorIn(window);
    NSView *whole = window.contentView.superview;
    NSBitmapImageRep *bits = [whole bitmapImageRepForCachingDisplayInRect:whole.bounds];
    [whole cacheDisplayInRect:whole.bounds toBitmapImageRep:bits];
    NSImage *picture = [[NSImage alloc] initWithSize:whole.bounds.size];
    [picture addRepresentation:bits];
    [editor takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *inner, NSError *failed) {
        if (inner) {
            NSImage *all = [[NSImage alloc] initWithSize:picture.size];
            [all lockFocus];
            [picture drawInRect:NSMakeRect(0, 0, picture.size.width, picture.size.height)];
            [inner drawInRect:[editor convertRect:editor.bounds toView:nil]];
            [all unlockFocus];
            save(all, path);
        }
        told(failed);
    }];
}

/** Presses the close button of the own window of a title, or runs a script in the page when it
 * starts with "js ", and answers after how many ms the main window shows an editor: nothing when
 * it does not within 5 s. It looks every ms on the main thread. */
static void back(WKWebView *web, NSString *text, void (^told)(NSNumber *)) {
    NSWindow *main = web.window, *own = ownWindow(text);
    NSTimeInterval began = NSProcessInfo.processInfo.systemUptime;
    if ([text hasPrefix:@"js "]) [web evaluateJavaScript:[text substringFromIndex:3] completionHandler:nil];
    else if (own) [own.delegate windowShouldClose:own];
    else { told(nil); return; }
    dispatch_source_t look = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    dispatch_source_set_timer(look, DISPATCH_TIME_NOW, NSEC_PER_MSEC, 0);
    dispatch_source_set_event_handler(look, ^{
        double ms = (NSProcessInfo.processInfo.systemUptime - began) * 1000;
        BOOL shown = editorIn(main) != nil;
        if (!shown && ms < 5000) return;
        dispatch_source_cancel(look);
        told(shown ? @(ms) : nil);
    });
    dispatch_resume(look);
}

/** Splits "title | rest" of a verb for the editor's own window. */
static NSString *part(NSString *text, NSUInteger at) {
    NSArray<NSString *> *parts = [text componentsSeparatedByString:@" | "];
    return at < parts.count ? parts[at] : @"";
}

/** Writes the page with the editor view, when one is shown, drawn where it lies. This asks
 * each web view for itself, so it needs no unlocked screen. */
static void compose(WKWebView *web, NSString *path, void (^done)(NSError *)) {
    WKWebView *editor = nil;
    for (NSView *each in web.window.contentView.subviews) {
        if ([each isKindOfClass:WKWebView.class] && each != web && !each.isHidden) editor = (WKWebView *)each;
    }
    [web takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *page, NSError *error) {
        if (!page || !editor) {
            if (page) save(page, path);
            done(error);
            return;
        }
        [editor takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *inner, NSError *failed) {
            if (inner) {
                NSRect at = [editor convertRect:editor.bounds toView:web];
                if (web.isFlipped) at.origin.y = web.bounds.size.height - NSMaxY(at);
                at.origin.y += web.safeAreaInsets.top;
                [page lockFocus];
                [inner drawInRect:at];
                [page unlockFocus];
                save(page, path);
            }
            done(failed);
        }];
    }];
}

/** What the shown editor view answers when its page asks for the camera, the microphone and
 * both: 0 has macOS ask the owner, 1 grants and 2 denies. Nothing is captured or asked. */
static NSArray *capture(WKWebView *web) {
    NSMutableArray *found = [NSMutableArray array];
    static WKSecurityOrigin *origin;
    static WKFrameInfo *frame;
    origin = origin ?: [WKSecurityOrigin alloc];
    frame = frame ?: [WKFrameInfo alloc];
    for (NSView *each in web.window.contentView.subviews) {
        if (![each isKindOfClass:WKWebView.class] || each == web || each.isHidden) continue;
        WKWebView *editor = (WKWebView *)each;
        for (NSNumber *type in @[@(WKMediaCaptureTypeCamera), @(WKMediaCaptureTypeMicrophone), @(WKMediaCaptureTypeCameraAndMicrophone)]) {
            [editor.UIDelegate webView:editor requestMediaCapturePermissionForOrigin:origin
                initiatedByFrame:frame type:type.integerValue
                decisionHandler:^(WKPermissionDecision decision) { [found addObject:@(decision)]; }];
        }
    }
    return found;
}

/** The pasteboard this app gets in place of the owner's clipboard, by any name. It holds one
 * known text at first. */
static NSPasteboard *private(void) {
    static NSPasteboard *board;
    if (!board) {
        board = [NSPasteboard pasteboardWithUniqueName];
        [board declareTypes:@[NSPasteboardTypeString] owner:nil];
        [board setString:@"private clipboard" forType:NSPasteboardTypeString];
    }
    return board;
}

static NSPasteboard *(*namedBoard)(id, SEL, NSString *);
static NSPasteboard *general(id self, SEL name) { return private(); }
static NSPasteboard *named(id self, SEL name, NSString *board) {
    return [board isEqualToString:NSPasteboardNameGeneral] ? private() : namedBoard(self, name, board);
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
    } else if ([file.pathExtension isEqualToString:@"responder"]) {
        NSResponder *keys = web.window.firstResponder;
        answer(folder, stem, keys == web ? @"page" : NSStringFromClass(keys.class), nil);
    } else if ([file.pathExtension isEqualToString:@"views"]) {
        answer(folder, stem, windows(), nil);
    } else if ([file.pathExtension isEqualToString:@"type"]) {
        answer(folder, stem, typeKeys(web, text), nil);
    } else if ([file.pathExtension isEqualToString:@"compose"]) {
        compose(web, text, ^(NSError *error) { answer(folder, stem, text, error); });
    } else if ([file.pathExtension isEqualToString:@"editortype"]) {
        answer(folder, stem, typeInEditor(web.window, text), nil);
    } else if ([file.pathExtension isEqualToString:@"editormouse"]) {
        mouse(editorIn(web.window), text, ^{ answer(folder, stem, text, nil); });
    } else if ([file.pathExtension isEqualToString:@"owntype"]) {
        answer(folder, stem, typeInEditor(ownWindow(part(text, 0)), part(text, 1)), nil);
    } else if ([file.pathExtension isEqualToString:@"ownjs"]) {
        [editorIn(ownWindow(part(text, 0))) callAsyncJavaScript:part(text, 1) arguments:nil inFrame:nil inContentWorld:WKContentWorld.pageWorld
            completionHandler:^(id value, NSError *error) { answer(folder, stem, value, error); }];
    } else if ([file.pathExtension isEqualToString:@"editorjs"]) {
        [editorIn(web.window) callAsyncJavaScript:text arguments:nil inFrame:nil inContentWorld:WKContentWorld.pageWorld
            completionHandler:^(id value, NSError *error) { answer(folder, stem, value, error); }];
    } else if ([file.pathExtension isEqualToString:@"ownframe"]) {
        [ownWindow(part(text, 0)) setFrame:NSRectFromString(part(text, 1)) display:YES];
        answer(folder, stem, nil, nil);
    } else if ([file.pathExtension isEqualToString:@"ownpicture"]) {
        ownPicture(ownWindow(part(text, 0)), part(text, 1), ^(NSError *error) { answer(folder, stem, part(text, 1), error); });
    } else if ([file.pathExtension isEqualToString:@"back"]) {
        back(web, text, ^(NSNumber *ms) { answer(folder, stem, ms, nil); });
    } else if ([file.pathExtension isEqualToString:@"stroke"]) {
        stroke(web.window, text);
        answer(folder, stem, nil, nil);
    } else if ([file.pathExtension isEqualToString:@"menus"]) {
        answer(folder, stem, menus(), nil);
    } else if ([file.pathExtension isEqualToString:@"capture"]) {
        answer(folder, stem, capture(web), nil);
    } else if ([file.pathExtension isEqualToString:@"quit"]) {
        answer(folder, stem, @"asked", nil);
        dispatch_async(dispatch_get_main_queue(), ^{ [NSApp terminate:nil]; });
    } else if ([file.pathExtension isEqualToString:@"picture"]) {
        answer(folder, stem, windowPicture(web, text), nil);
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
    static NSHashTable *done;
    done = done ?: [NSHashTable weakObjectsHashTable];
    if ([done containsObject:web]) return;
    [done addObject:web];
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
        for (NSWindow *window in NSApp.windows) for (NSView *each in window.contentView.subviews) if ([each isKindOfClass:WKWebView.class]) see((WKWebView *)each);
        NSString *ready = [folder stringByAppendingPathComponent:@"ready"];
        NSNumber *content = [web valueForKey:@"_webProcessIdentifier"];
        NSNumber *network = [web.configuration.websiteDataStore valueForKey:@"_networkProcessIdentifier"];
        if (content.intValue > 0 && network.intValue > 0 && ![NSFileManager.defaultManager fileExistsAtPath:ready]) {
            NSString *pids = [NSString stringWithFormat:@"%@ %@", content, network];
            [pids writeToFile:ready atomically:YES encoding:NSUTF8StringEncoding error:nil];
        }
        for (NSString *file in [NSFileManager.defaultManager contentsOfDirectoryAtPath:folder error:nil]) {
            if ([@[@"js", @"shot", @"mouse", @"key", @"size", @"views", @"type", @"picture", @"close", @"responder", @"editortype", @"editormouse", @"stroke", @"menus", @"compose", @"capture", @"quit", @"owntype", @"ownjs", @"editorjs", @"ownframe", @"ownpicture", @"back"] containsObject:file.pathExtension]) run(folder, file, web);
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
    replace(object_getClass(NSEvent.class), @selector(pressedMouseButtons), (IMP)pressedButtons);
    Class boards = object_getClass(NSPasteboard.class);
    SEL byName = @selector(pasteboardWithName:);
    private();
    namedBoard = (void *)method_getImplementation(class_getInstanceMethod(boards, byName));
    replace(boards, byName, (IMP)named);
    replace(boards, @selector(generalPasteboard), (IMP)general);
    NSString *drop = @(folder);
    dispatch_async(dispatch_get_main_queue(), ^{ poll(drop); });
}

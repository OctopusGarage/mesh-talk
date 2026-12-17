// Only the single, explicitly shared monitor is eligible. No event taps.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>

bool mesh_console_ready(void) {
    @autoreleasepool {
        if (@available(macOS 10.15, *)) {
            if (!CGPreflightPostEventAccess()) return 0;
        } else return 0;
        NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
        if (![session[(__bridge NSString *)kCGSessionOnConsoleKey] boolValue] ||
            ![session[(__bridge NSString *)kCGSessionLoginDoneKey] boolValue] ||
            [session[@"CGSSessionScreenIsLocked"] boolValue] || IsSecureEventInputEnabled()) return 0;
        return true;
    }
}

uint64_t mesh_input_display(void) {
    @autoreleasepool {
        if (!mesh_console_ready()) return 0;
        CGDirectDisplayID screens[2];
        uint32_t count = 0;
        if (CGGetActiveDisplayList(2, screens, &count) != kCGErrorSuccess ||
            count != 1 || screens[0] != CGMainDisplayID() || CGDisplayIsAsleep(screens[0])) return 0;
        CGRect bounds = CGDisplayBounds(screens[0]);
        if (bounds.size.width < 1 || bounds.size.height < 1 ||
            bounds.size.width > UINT16_MAX || bounds.size.height > UINT16_MAX) return 0;
        return ((uint64_t)screens[0] << 32) | ((uint64_t)bounds.size.width << 16) |
               (uint64_t)bounds.size.height;
    }
}

static bool sendEvent(CGEventRef event, CGEventFlags flags) {
    if (!event) return false;
    CGEventSetFlags(event, flags);
    CGEventPost(kCGSessionEventTap, event);
    CFRelease(event);
    return true;
}

bool mesh_input_pointer(int kind, double x, double y, int delta) {
    CGPoint p = CGPointMake(x, y);
    if (kind == 5) {
        CGEventRef wheel = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, -delta);
        if (!wheel) return false;
        CGEventSetLocation(wheel, p);
        return sendEvent(wheel, 0);
    }
    if (kind == 4) {
        CGEventRef down = CGEventCreateMouseEvent(NULL, kCGEventRightMouseDown, p, kCGMouseButtonRight);
        if (!down) return false;
        CGEventRef up = CGEventCreateMouseEvent(NULL, kCGEventRightMouseUp, p, kCGMouseButtonRight);
        if (!up) {
            CFRelease(down);
            return false;
        }
        sendEvent(down, 0);
        return sendEvent(up, 0);
    }
    const CGEventType types[] = { kCGEventMouseMoved, kCGEventLeftMouseDown,
                                  kCGEventLeftMouseDragged, kCGEventLeftMouseUp };
    if (kind < 0 || kind > 3) return false;
    CGEventRef event = CGEventCreateMouseEvent(NULL, types[kind], p, kCGMouseButtonLeft);
    if (!event) return false;
    if (kind == 1 || kind == 3) CGEventSetIntegerValueField(event, kCGMouseEventClickState, 1);
    return sendEvent(event, 0);
}

void mesh_cancel_drag(void) {
    // The local user may have moved the pointer since the last remote event.
    CGEventRef current = CGEventCreate(NULL);
    if (!current) return;
    CGPoint location = CGEventGetLocation(current);
    CFRelease(current);
    mesh_input_pointer(3, location.x, location.y, 0);
}

bool mesh_input_key(uint16_t code, bool command, const UniChar *text, size_t length) {
    CGEventRef down = CGEventCreateKeyboardEvent(NULL, code, true);
    CGEventRef up = CGEventCreateKeyboardEvent(NULL, code, false);
    if (!down || !up) {
        if (down) CFRelease(down);
        if (up) CFRelease(up);
        return false;
    }
    if (length) {
        CGEventKeyboardSetUnicodeString(down, length, text);
        CGEventKeyboardSetUnicodeString(up, length, text);
    }
    CGEventFlags flags = command ? kCGEventFlagMaskCommand : 0;
    sendEvent(down, flags);
    return sendEvent(up, flags);
}

// Register only while a local picker grant exists. The numeric generation
// makes an already queued notification harmless after the next selection.
static uint32_t activeWatch;
static NSMutableArray *observers;
void mesh_unwatch_display(uint32_t generation) {
    @synchronized ([NSWorkspace class]) {
        if (generation != activeWatch) return;
        for (NSArray *entry in observers) [entry[0] removeObserver:entry[1]];
        observers = nil;
        activeWatch = 0;
    }
}

void mesh_watch_display(uint32_t generation, void (*retire)(uint32_t)) {
    @synchronized ([NSWorkspace class]) {
        mesh_unwatch_display(activeWatch);
        observers = [NSMutableArray array];
        activeWatch = generation;
        NSNotificationCenter *workspace = NSWorkspace.sharedWorkspace.notificationCenter;
        NSArray *watches = @[
            @[workspace, NSWorkspaceWillSleepNotification],
            @[workspace, NSWorkspaceScreensDidSleepNotification],
            @[workspace, NSWorkspaceSessionDidResignActiveNotification],
            @[NSNotificationCenter.defaultCenter, NSApplicationDidChangeScreenParametersNotification],
            @[NSDistributedNotificationCenter.defaultCenter, @"com.apple.screenIsLocked"]
        ];
        for (NSArray *entry in watches) {
            NSNotificationCenter *center = entry[0];
            id observer = [center addObserverForName:entry[1] object:nil queue:NSOperationQueue.mainQueue
                                         usingBlock:^(NSNotification *note) {
                (void)note;
                retire(generation);
            }];
            [observers addObject:@[center, observer]];
        }
    }
}

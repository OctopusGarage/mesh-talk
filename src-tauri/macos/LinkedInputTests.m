// Use real CoreGraphics construction and intercept every post at compile time.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <assert.h>
// Keep the real registration in the display test. Route synthetic lock
// notifications exclusively through a private, in-process center.
static NSNotificationCenter *lockCenter;
@interface FixtureLockCenter : NSObject
+ (NSNotificationCenter *)defaultCenter;
@end
@implementation FixtureLockCenter
+ (NSNotificationCenter *)defaultCenter {
    return lockCenter ?: NSDistributedNotificationCenter.defaultCenter;
}
@end

static CGEventRef events[16];
static size_t count;
static void recordEvent(CGEventTapLocation tap, CGEventRef event) {
    assert(tap == kCGSessionEventTap && count < 16);
    events[count++] = CGEventCreateCopy(event);
}
static bool failRightUp;
static CGEventRef mouseEvent(CGEventSourceRef source, CGEventType type, CGPoint p, CGMouseButton button) {
    if (failRightUp && type == kCGEventRightMouseUp) return NULL;
    return CGEventCreateMouseEvent(source, type, p, button);
}
// Exercise the production display gate before any observer callback arrives.
typedef enum {
    Ready, PermissionLost, MissingSession, OffConsole, LoginIncomplete, Locked,
    SecureInput, DisplayQueryFailed, NoDisplay, MultipleDisplays, WrongDisplay,
    DisplayAsleep, EmptyBounds, OversizedBounds
} DisplayState;
static DisplayState displayState;
static CFDictionaryRef copySession(void) {
    if (displayState == MissingSession) return NULL;
    return CFBridgingRetain(@{
        (__bridge NSString *)kCGSessionOnConsoleKey: @(displayState != OffConsole),
        (__bridge NSString *)kCGSessionLoginDoneKey: @(displayState != LoginIncomplete),
        @"CGSSessionScreenIsLocked": @(displayState == Locked)
    });
}
static CGError activeDisplays(uint32_t capacity, CGDirectDisplayID *screens, uint32_t *active) {
    if (displayState == DisplayQueryFailed) return kCGErrorFailure;
    assert(capacity >= 2);
    screens[0] = 42;
    screens[1] = 43;
    *active = displayState == NoDisplay ? 0 : displayState == MultipleDisplays ? 2 : 1;
    return kCGErrorSuccess;
}
#define CGPreflightPostEventAccess() (displayState != PermissionLost)
#define CGSessionCopyCurrentDictionary copySession
#define IsSecureEventInputEnabled() (displayState == SecureInput)
#define CGGetActiveDisplayList activeDisplays
#define CGMainDisplayID() (displayState == WrongDisplay ? 43u : 42u)
#define CGDisplayIsAsleep(id) (displayState == DisplayAsleep)
#define CGDisplayBounds(id) CGRectMake(0, 0, displayState == EmptyBounds ? 0 : 1440, displayState == OversizedBounds ? 65536 : 900)
#define CGEventCreateMouseEvent mouseEvent
#define CGEventCreate(source) CGEventCreateMouseEvent(source, kCGEventMouseMoved, CGPointMake(41, 73), kCGMouseButtonLeft)
#define CGEventPost recordEvent
#define NSDistributedNotificationCenter FixtureLockCenter
#include "LinkedInput.m"
#undef NSDistributedNotificationCenter
#undef CGEventPost
#undef CGEventCreate
#undef CGEventCreateMouseEvent
#undef CGDisplayBounds
#undef CGDisplayIsAsleep
#undef CGMainDisplayID
#undef CGGetActiveDisplayList
#undef IsSecureEventInputEnabled
#undef CGSessionCopyCurrentDictionary
#undef CGPreflightPostEventAccess

static void checkDisplayAdmission(void) {
    const uint64_t expected = ((uint64_t)42 << 32) | (1440u << 16) | 900u;
    assert(mesh_input_display() == expected);
    for (DisplayState state = PermissionLost; state <= OversizedBounds; ++state) {
        displayState = state;
        assert(mesh_input_display() == 0);
        displayState = Ready;
        assert(mesh_input_display() == expected);
    }
    assert(!count);
}

static uint32_t retired;
static void retire(uint32_t generation) {
    assert(!retired);
    retired = generation;
    mesh_unwatch_display(generation);
}

static void checkInterruption(NSNotificationCenter *center, NSNotificationName name) {
    static uint32_t next = 12;
    uint32_t generation = next++;
    mesh_watch_display(generation, retire);
    mesh_unwatch_display(generation - 1);
    assert(activeWatch == generation && observers.count == 5);
    [center postNotificationName:name object:nil];
    assert(retired == generation && activeWatch == 0 && !observers);
    retired = 0;
    [center postNotificationName:name object:nil];
    assert(!retired);
}

int main(void) {
    @autoreleasepool {
        checkDisplayAdmission();
        mesh_watch_display(11, retire);
        mesh_unwatch_display(11);
        assert(!retired && !activeWatch && !observers);
        checkInterruption(NSNotificationCenter.defaultCenter,
                          NSApplicationDidChangeScreenParametersNotification);
        NSNotificationCenter *workspace = NSWorkspace.sharedWorkspace.notificationCenter;
        checkInterruption(workspace, NSWorkspaceWillSleepNotification);
        checkInterruption(workspace, NSWorkspaceScreensDidSleepNotification);
        checkInterruption(workspace, NSWorkspaceSessionDidResignActiveNotification);
        lockCenter = [NSNotificationCenter new];
        checkInterruption(lockCenter, @"com.apple.screenIsLocked");
        lockCenter = nil;
        assert(mesh_input_pointer(1, 100, 200, 0));
        assert(mesh_input_pointer(2, 500, 250, 0));
        assert(mesh_input_pointer(3, 650, 320, 0));
        assert(mesh_input_pointer(4, 500, 250, 0));
        assert(mesh_input_pointer(5, 500, 250, 60));
        assert(!mesh_input_pointer(6, 500, 250, 60));
        assert(count == 6);
        assert(CGEventGetType(events[0]) == kCGEventLeftMouseDown);
        assert(CGEventGetType(events[1]) == kCGEventLeftMouseDragged);
        assert(CGPointEqualToPoint(CGEventGetLocation(events[1]), CGPointMake(500,250)));
        assert(CGEventGetType(events[2]) == kCGEventLeftMouseUp);
        assert(CGPointEqualToPoint(CGEventGetLocation(events[2]), CGPointMake(650,320)));
        assert(CGEventGetType(events[3]) == kCGEventRightMouseDown);
        assert(CGEventGetType(events[4]) == kCGEventRightMouseUp);
        assert(CGEventGetType(events[5]) == kCGEventScrollWheel);
        UniChar text[] = { 0x5b57 };
        assert(mesh_input_key(0, false, text, 1));
        assert(mesh_input_key(8, true, NULL, 0));
        assert(count == 10);
        UniChar result[2];
        UniCharCount length = 0;
        CGEventKeyboardGetUnicodeString(events[6], 2, &length, result);
        assert(length == 1 && result[0] == text[0]);
        assert(CGEventGetType(events[6]) == kCGEventKeyDown);
        assert(CGEventGetType(events[7]) == kCGEventKeyUp);
        assert(CGEventGetFlags(events[8]) & kCGEventFlagMaskCommand);
        assert(CGEventGetIntegerValueField(events[9], kCGKeyboardEventKeycode) == 8);
        failRightUp = true;
        assert(!mesh_input_pointer(4, 500, 250, 0));
        assert(count == 10);
        assert(mesh_input_pointer(1, 100, 200, 0));
        mesh_cancel_drag();
        assert(count == 12 && CGEventGetType(events[11]) == kCGEventLeftMouseUp);
        assert(CGPointEqualToPoint(CGEventGetLocation(events[11]), CGPointMake(41,73)));
        for (size_t i = 0; i < count; ++i) CFRelease(events[i]);
    }
}

// Use real CoreGraphics construction and intercept every post at compile time.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <assert.h>
static CGEventRef events[16];
static size_t count;
static void recordEvent(CGEventTapLocation tap, CGEventRef event) {
    assert(tap == kCGSessionEventTap && count < 16);
    events[count++] = CGEventCreateCopy(event);
}
#define CGEventPost recordEvent
#include "LinkedInput.m"
#undef CGEventPost

static uint32_t retired;
static void retire(uint32_t generation) {
    retired = generation;
    mesh_unwatch_display(generation);
}

int main(void) {
    @autoreleasepool {
        // Post only inside this process. No session, display or power setting changes.
        mesh_watch_display(12, retire);
        mesh_unwatch_display(12);
        mesh_watch_display(13, retire);
        mesh_unwatch_display(12);
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationDidChangeScreenParametersNotification object:nil];
        assert(retired == 13 && activeWatch == 0 && !observers);
        retired = 0;
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationDidChangeScreenParametersNotification object:nil];
        assert(retired == 0);
        assert(mesh_input_pointer(1, 100, 200, 0));
        assert(mesh_input_pointer(2, 500, 250, 0));
        assert(mesh_input_pointer(3, 500, 250, 0));
        assert(mesh_input_pointer(4, 500, 250, 0));
        assert(mesh_input_pointer(5, 500, 250, 60));
        assert(!mesh_input_pointer(6, 500, 250, 60));
        assert(count == 6);
        assert(CGEventGetType(events[0]) == kCGEventLeftMouseDown);
        assert(CGEventGetType(events[1]) == kCGEventLeftMouseDragged);
        assert(CGPointEqualToPoint(CGEventGetLocation(events[1]), CGPointMake(500,250)));
        assert(CGEventGetType(events[2]) == kCGEventLeftMouseUp);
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
        for (size_t i = 0; i < count; ++i) CFRelease(events[i]);
    }
}

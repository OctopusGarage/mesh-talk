#import <ApplicationServices/ApplicationServices.h>
#import <QuartzCore/QuartzCore.h>
#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <Speech/Speech.h>

// Observation only. Never request access or capture media during a refresh.
unsigned mesh_permission_flags(void) {
    @autoreleasepool {
        return (CGPreflightScreenCaptureAccess() ? 1 : 0) |
               (CGPreflightPostEventAccess() ? 2 : 0) |
               ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] == AVAuthorizationStatusAuthorized ? 4 : 0) |
               ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo] == AVAuthorizationStatusAuthorized ? 8 : 0) |
               ([SFSpeechRecognizer authorizationStatus] == SFSpeechRecognizerAuthorizationStatusAuthorized ? 16 : 0);
    }
}


static BOOL reduced(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
}

// Only read geometry for the foreground Settings process. Never use window titles.
static CGRect settingsBounds(pid_t pid) {
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    for (NSDictionary *entry in windows) {
        if ([entry[(id)kCGWindowOwnerPID] intValue] != pid ||
            [entry[(id)kCGWindowLayer] intValue] != 0) continue;
        CGRect rect;
        if (CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)entry[(id)kCGWindowBounds], &rect)
            && rect.size.width >= 500 && rect.size.height >= 320) return rect;
    }
    return CGRectZero;
}

static const CGFloat width = 432, height = 116;
static NSRect dockFrame(NSRect window, NSRect area) {
    CGFloat center = NSIsEmptyRect(window) ? NSMidX(area) : NSMidX(window) + MIN(110, NSWidth(window) * .15);
    CGFloat x = MAX(NSMinX(area)+8, MIN(center-width/2, NSMaxX(area)-width-8));
    CGFloat y = NSIsEmptyRect(window) ? NSMinY(area)+20 : NSMinY(window)-height-6;
    return NSMakeRect(x, MAX(NSMinY(area)+8, MIN(y, NSMaxY(area)-height)), width, height);
}

static BOOL shouldDrag(NSPoint start, NSPoint current) {
    return hypot(current.x-start.x, current.y-start.y) >= 2;
}

@interface MeshDirectionHint : NSView
@end
@implementation MeshDirectionHint
- (void)drawRect:(NSRect)dirty {
    NSBezierPath *arrow = [NSBezierPath bezierPath];
    arrow.lineCapStyle = NSLineCapStyleRound;
    arrow.lineJoinStyle = NSLineJoinStyleRound;
    [arrow moveToPoint:NSMakePoint(12,23)];
    [arrow lineToPoint:NSMakePoint(24,36)];
    [arrow lineToPoint:NSMakePoint(36,23)];
    [arrow moveToPoint:NSMakePoint(24,35)];
    [arrow lineToPoint:NSMakePoint(24,9)];
    arrow.lineWidth = 11;
    [NSColor.whiteColor setStroke];
    [arrow stroke];
    arrow.lineWidth = 6;
    [NSColor.systemBlueColor setStroke];
    [arrow stroke];
}
@end

@interface MeshAppDrag : NSView <NSDraggingSource>
@property BOOL hover, pressed, dragging;
@property NSPoint start;
@property(copy) void (^dragChanged)(BOOL, BOOL);
@end

@implementation MeshAppDrag
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    for (NSTrackingArea *area in self.trackingAreas)
        if (area.owner == self) [self removeTrackingArea:area];
    [self addTrackingArea:[[NSTrackingArea alloc] initWithRect:self.bounds
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil]];
}
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor]; }
- (void)mouseEntered:(NSEvent *)event { self.hover = YES; self.needsDisplay = YES; }
- (void)mouseExited:(NSEvent *)event { self.hover = NO; self.needsDisplay = YES; }
- (void)mouseDown:(NSEvent *)event {
    self.start = event.locationInWindow;
    self.pressed = YES;
    self.needsDisplay = YES;
    [NSCursor.closedHandCursor set];
}
- (void)mouseUp:(NSEvent *)event { [self releasePress]; }
- (void)releasePress {
    self.pressed = NO;
    self.needsDisplay = YES;
    [(self.hover ? NSCursor.openHandCursor : NSCursor.arrowCursor) set];
}
- (void)paint:(NSRect)rect preview:(BOOL)preview {
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(rect,1,1) xRadius:10 yRadius:10];
    [(preview ? NSColor.windowBackgroundColor : [NSColor.labelColor colorWithAlphaComponent:
        self.pressed ? .16 : self.hover ? .105 : .055]) setFill];
    [path fill];
    [NSColor.separatorColor setStroke];
    [path stroke];
    [NSApp.applicationIconImage drawInRect:NSMakeRect(9,5,34,34)];
    [@"Mesh Talk" drawAtPoint:NSMakePoint(51,14) withAttributes:@{
        NSFontAttributeName:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName:NSColor.labelColor}];
    if (preview) return;
    [NSColor.secondaryLabelColor setFill];
    for (int i=0; i<6; i++) {
        NSRect dot = NSMakeRect(NSWidth(rect)-26+(i%2)*5, 15+(i/2)*6, 2.5, 2.5);
        [[NSBezierPath bezierPathWithOvalInRect:dot] fill];
    }
}
- (void)drawRect:(NSRect)dirty { [self paint:self.bounds preview:NO]; }
- (void)mouseDragged:(NSEvent *)event {
    NSPoint p = event.locationInWindow;
    if (!self.pressed || !shouldDrag(self.start, p)) return;
    self.pressed = NO;
    self.dragging = YES;
    self.alphaValue = .45;
    self.needsDisplay = YES;
    self.dragChanged(YES, NO);
    NSImage *preview = [NSImage imageWithSize:NSMakeSize(152,44) flipped:NO drawingHandler:^BOOL(NSRect rect) {
        [self paint:rect preview:YES];
        return YES;
    }];
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:NSBundle.mainBundle.bundleURL];
    p = [self convertPoint:p fromView:nil];
    [item setDraggingFrame:NSMakeRect(p.x-38,p.y-22,152,44) contents:preview];
    NSDraggingSession *session = [self beginDraggingSessionWithItems:@[item] event:event source:self];
    session.animatesToStartingPositionsOnCancelOrFail = !reduced();
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ?
        (NSDragOperationCopy | NSDragOperationLink | NSDragOperationGeneric) : NSDragOperationNone;
}
- (void)draggingSession:(NSDraggingSession *)session endedAtPoint:(NSPoint)point operation:(NSDragOperation)op {
    self.dragging = NO;
    self.alphaValue = 1;
    self.hover = NSPointInRect([self convertPoint:[self.window convertPointFromScreen:point] fromView:nil], self.bounds);
    [self releasePress];
    self.dragChanged(NO, op != NSDragOperationNone);
}
@end

// Main thread owns all transitions. The two workers return observations only.
@interface MeshPermissionPanel : NSPanel
@property(strong) NSTimer *expiry, *track, *check;
@property(strong) MeshAppDrag *row;
@property(strong) NSTextField *hint;
@property(strong) NSPanel *pointer;
@property(strong) MeshDirectionHint *arrow;
@property int kind;
@property BOOL zh, completed, seenMissing, dropped, docked;
@property pid_t pid;
@property NSUInteger visit;
@property NSTimeInterval nextSample;
@property BOOL followingMouse;
@end
static MeshPermissionPanel *guide;

@implementation MeshPermissionPanel
- (void)pause {
    self.visit++;
    self.pid = 0;
    [self.track invalidate];
    [self.check invalidate];
    self.track = self.check = nil;
    if (self.pointer.parentWindow) [self removeChildWindow:self.pointer];
    [self.pointer orderOut:nil];
    [self orderOut:nil];
}
- (void)close {
    [self pause];
    [self.expiry invalidate];
    self.expiry = nil;
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [super close];
    if (guide == self) guide = nil;
}
- (void)stop:(id)sender { [self close]; }
- (void)back:(id)sender {
    [self close];
    [NSApp activateIgnoringOtherApps:YES];
}
- (void)reveal:(id)sender {
    [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[NSBundle.mainBundle.bundleURL]];
}
- (void)instructions {
    if (self.completed) return;
    if (self.dropped)
        self.hint.stringValue = self.zh ? @"打开 Mesh Talk 旁的开关。如系统提示，请退出并重新打开应用。" :
            @"Turn on Mesh Talk. Quit and reopen the app if prompted.";
    else
        self.hint.stringValue = self.zh ? @"将下方卡片拖入列表。已有 Mesh Talk？直接打开开关。" :
            @"Drag the card into the list. Already listed? Turn on Mesh Talk.";
}
- (NSButton *)button:(NSString *)label x:(CGFloat)x width:(CGFloat)w action:(SEL)action {
    NSButton *button = [NSButton buttonWithTitle:label target:self action:action];
    button.frame = NSMakeRect(x,82,w,28);
    button.bordered = NO;
    button.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
    [self.contentView addSubview:button];
    return button;
}
- (void)build {
    self.releasedWhenClosed = NO;
    self.opaque = NO;
    self.backgroundColor = NSColor.clearColor;
    self.hasShadow = YES;
    self.hidesOnDeactivate = NO;
    self.level = NSFloatingWindowLevel;
    self.collectionBehavior = NSWindowCollectionBehaviorMoveToActiveSpace | NSWindowCollectionBehaviorFullScreenAuxiliary;
    NSVisualEffectView *surface = [[NSVisualEffectView alloc] initWithFrame:self.contentView.bounds];
    surface.material = NSVisualEffectMaterialPopover;
    surface.state = NSVisualEffectStateActive;
    surface.wantsLayer = YES;
    surface.layer.cornerRadius = 16;
    surface.layer.masksToBounds = YES;
    surface.layer.borderColor = [NSColor.whiteColor colorWithAlphaComponent:.2].CGColor;
    surface.layer.borderWidth = 1;
    self.contentView = surface;
    [self button:@"‹" x:7 width:30 action:@selector(back:)].toolTip = self.zh ? @"返回 Mesh Talk" : @"Back to Mesh Talk";
    [self button:@"Finder ↗" x:316 width:72 action:@selector(reveal:)];
    [self button:@"×" x:393 width:30 action:@selector(stop:)].toolTip = self.zh ? @"关闭" : @"Close";
    NSString *name = self.kind == 1 ? (self.zh ? @"屏幕录制" : @"Screen Recording") :
        (self.zh ? @"辅助功能" : @"Accessibility");
    NSTextField *heading = [NSTextField labelWithString:name];
    heading.font = [NSFont boldSystemFontOfSize:14];
    heading.frame = NSMakeRect(42,86,245,20);
    [surface addSubview:heading];
    self.hint = [NSTextField labelWithString:@""];
    self.hint.frame = NSMakeRect(16,60,402,20);
    self.hint.font = [NSFont systemFontOfSize:12];
    self.hint.textColor = NSColor.secondaryLabelColor;
    [self instructions];
    [surface addSubview:self.hint];
    self.row = [[MeshAppDrag alloc] initWithFrame:NSMakeRect(14,11,404,44)];
    [self.row setAccessibilityElement:YES];
    [self.row setAccessibilityRole:NSAccessibilityImageRole];
    self.row.accessibilityLabel = self.zh ? @"将 Mesh Talk 拖入权限列表" : @"Drag Mesh Talk to the permission list";
    [surface addSubview:self.row];
    self.pointer = [[NSPanel alloc] initWithContentRect:NSMakeRect(0,0,48,52)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    self.pointer.backgroundColor = NSColor.clearColor;
    self.pointer.opaque = NO;
    self.pointer.ignoresMouseEvents = YES;
    self.pointer.hidesOnDeactivate = NO;
    self.pointer.level = self.level;
    self.pointer.hasShadow = YES;
    self.arrow = [[MeshDirectionHint alloc] initWithFrame:NSMakeRect(0,0,48,46)];
    self.arrow.wantsLayer = YES;
    [self.pointer.contentView addSubview:self.arrow];
    __weak MeshPermissionPanel *weak = self;
    self.row.dragChanged = ^(BOOL active, BOOL accepted) {
        MeshPermissionPanel *panel = weak;
        if (!panel || panel != guide) return;
        panel.arrow.hidden = active || accepted || !panel.docked;
        if (!active) {
            panel.dropped = accepted;
            [panel instructions];
            [panel.check fire];
            [panel.track fire];
        }
    };
}
- (void)place:(CGRect)bounds {
    NSArray *screens = NSScreen.screens;
    if (!screens.count) return;
    NSRect window = NSZeroRect;
    NSScreen *target = NSScreen.mainScreen ?: screens.firstObject;
    CGFloat largest = 0;
    if (!CGRectIsEmpty(bounds)) {
        bounds.origin.y = NSMaxY([screens.firstObject frame]) - CGRectGetMaxY(bounds);
        for (NSScreen *screen in screens) {
            NSRect overlap = NSIntersectionRect(screen.frame,bounds);
            CGFloat size = NSWidth(overlap)*NSHeight(overlap);
            if (size > largest) { largest = size; target = screen; window = bounds; }
        }
    }
    NSRect frame = dockFrame(window,target.visibleFrame);
    BOOL docked = !NSIsEmptyRect(window);
    if (self.visible && NSEqualRects(frame,self.frame) && self.docked == docked) return;
    self.docked = docked;
    self.arrow.hidden = !docked || self.dropped;
    [self setFrameOrigin:frame.origin];
    [self.pointer setFrameOrigin:NSMakePoint(NSMinX(frame)+16,NSMaxY(frame)-7)];
    if (self.visible) return;
    self.alphaValue = reduced() ? 1 : 0;
    [self orderFrontRegardless];
    [self addChildWindow:self.pointer ordered:NSWindowAbove];
    if (reduced()) return;
    [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx) {
        ctx.duration = .18;
        self.animator.alphaValue = 1;
    } completionHandler:nil];
    CABasicAnimation *lift = [CABasicAnimation animationWithKeyPath:@"transform.translation.y"];
    lift.fromValue = @0;
    lift.toValue = @4;
    lift.duration = .42;
    lift.autoreverses = YES;
    lift.repeatCount = 3;
    [self.arrow.layer addAnimation:lift forKey:@"direction"];
}
- (void)scheduleFollow:(BOOL)pressed {
    [self.track invalidate];
    self.followingMouse = pressed;
    __weak MeshPermissionPanel *weak = self;
    self.track = [NSTimer scheduledTimerWithTimeInterval:pressed ? 1.0/30 : .1
        repeats:YES block:^(__unused NSTimer *timer) { [weak follow]; }];
}
- (void)follow {
    static BOOL locating;
    if (locating || self.row.dragging || self.completed || !self.pid) return;
    // Follow a moving window at interactive speed, then back off while stationary.
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    BOOL pressed = (NSEvent.pressedMouseButtons & 1) != 0;
    if (pressed != self.followingMouse) {
        [self scheduleFollow:pressed];
        self.nextSample = 0;
    }
    if (!pressed && now < self.nextSample) return;
    self.nextSample = now + .4;
    locating = YES;
    pid_t pid = self.pid;
    NSUInteger visit = self.visit;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        CGRect bounds = settingsBounds(pid);
        dispatch_async(dispatch_get_main_queue(), ^{
            locating = NO;
            if (guide == self && visit == self.visit && !self.row.dragging && !self.completed)
                [self place:bounds];
        });
    });
}
- (void)probe {
    static BOOL checking;
    if (checking || self.completed || self.row.dragging || !self.pid) return;
    checking = YES;
    int kind = self.kind;
    NSUInteger visit = self.visit;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        BOOL allowed = kind == 1 ? CGPreflightScreenCaptureAccess() :
            kind == 3 ? AXIsProcessTrusted() : CGPreflightPostEventAccess();
        dispatch_async(dispatch_get_main_queue(), ^{
            checking = NO;
            if (guide != self || visit != self.visit || self.row.dragging) return;
            if (!allowed) {
                self.seenMissing = YES;
                return;
            }
            if (!self.seenMissing) { [self close]; return; }
            self.completed = YES;
            [self.track invalidate];
            [self.check invalidate];
            self.arrow.hidden = self.row.hidden = YES;
            self.hint.textColor = NSColor.systemGreenColor;
            self.hint.font = [NSFont boldSystemFontOfSize:14];
            self.hint.frame = NSMakeRect(18,30,394,28);
            self.hint.stringValue = self.zh ? @"✓ 已允许，可以返回 Mesh Talk" : @"✓ Access enabled. Return to Mesh Talk.";
            NSAccessibilityPostNotification(self.hint, NSAccessibilityValueChangedNotification);
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1300*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                if (guide == self) [self close];
            });
        });
    });
}
- (void)changed:(NSNotification *)note {
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (![front.bundleIdentifier isEqualToString:@"com.apple.systempreferences"]) {
        if (self.pid) {
            if (front.processIdentifier == NSProcessInfo.processInfo.processIdentifier) [self close];
            else [self pause];
        }
        return;
    }
    if (self.pid == front.processIdentifier || self.completed) return;
    [self pause];
    self.pid = front.processIdentifier;
    self.nextSample = 0;
    __weak MeshPermissionPanel *weak = self;
    [self scheduleFollow:NO];
    self.check = [NSTimer scheduledTimerWithTimeInterval:1.5 repeats:YES block:^(__unused NSTimer *t) { [weak probe]; }];
    [self follow];
    [self probe];
}
@end

void mesh_permission_guide(int kind, bool zh) {
    [guide close];
    if (!kind || ![NSBundle.mainBundle.bundleURL.pathExtension isEqualToString:@"app"]) return;
    guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    guide.kind = kind;
    guide.zh = zh;
    [guide build];
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    [center addObserver:guide selector:@selector(changed:) name:NSWorkspaceDidActivateApplicationNotification object:nil];
    for (NSString *name in @[NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification])
        [center addObserver:guide selector:@selector(stop:) name:name object:nil];
    guide.expiry = [NSTimer scheduledTimerWithTimeInterval:90 repeats:NO block:^(NSTimer *timer) {
        if (guide.expiry == timer) [guide close];
    }];
    [guide changed:nil];
}

void mesh_prepare_permission_guide(int kind) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSString *lang = NSLocale.preferredLanguages.firstObject;
        mesh_permission_guide(kind, [lang hasPrefix:@"zh"] || [lang hasPrefix:@"yue"]);
    });
}

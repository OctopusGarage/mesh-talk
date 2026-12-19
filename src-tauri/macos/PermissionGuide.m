#import <ApplicationServices/ApplicationServices.h>
#import <QuartzCore/QuartzCore.h>
#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <Speech/Speech.h>

#import <Photos/Photos.h>

// Stable scalar values shared with permissions.rs. Queries never open a device.
enum { Unknown, Allowed, Prompt, Denied, Restricted, Limited, Unconfirmed };
static void (*changedHandler)(void);
static unsigned (*notificationStatus)(void);
void mesh_set_permission_handler(void (*handler)(void), unsigned (*notification)(void)) {
    changedHandler = handler;
    notificationStatus = notification;
}

static unsigned statusFor(int kind) {
    if (@available(macOS 10.15, *)) {
        switch (kind) {
            case 1: return CGPreflightScreenCaptureAccess() ? Allowed : Unconfirmed;
            case 2: return CGPreflightPostEventAccess() ? Allowed : Unconfirmed;
            case 3: return AXIsProcessTrusted() ? Allowed : Unconfirmed;
            case 4:
            case 5:
                switch ([AVCaptureDevice authorizationStatusForMediaType:
                        kind == 4 ? AVMediaTypeAudio : AVMediaTypeVideo]) {
                    case AVAuthorizationStatusAuthorized: return Allowed;
                    case AVAuthorizationStatusDenied: return Denied;
                    case AVAuthorizationStatusNotDetermined: return Prompt;
                    case AVAuthorizationStatusRestricted: return Restricted;
                }
                break;
            case 6:
                switch (SFSpeechRecognizer.authorizationStatus) {
                    case SFSpeechRecognizerAuthorizationStatusAuthorized: return Allowed;
                    case SFSpeechRecognizerAuthorizationStatusDenied: return Denied;
                    case SFSpeechRecognizerAuthorizationStatusNotDetermined: return Prompt;
                    case SFSpeechRecognizerAuthorizationStatusRestricted: return Restricted;
                }
                break;
            case 8: return notificationStatus ? notificationStatus() : Unknown;
            case 7:
                if (@available(macOS 11, *)) {
                    switch ([PHPhotoLibrary authorizationStatusForAccessLevel:PHAccessLevelReadWrite]) {
                        case PHAuthorizationStatusAuthorized: return Allowed;
                        case PHAuthorizationStatusLimited: return Limited;
                        case PHAuthorizationStatusDenied: return Denied;
                        case PHAuthorizationStatusNotDetermined: return Prompt;
                        case PHAuthorizationStatusRestricted: return Restricted;
                    }
                }
        }
    }
    return Unknown;
}

unsigned mesh_permission_status(int kind) {
    @autoreleasepool { return statusFor(kind); }
}

// Only a user action on a promptable row can reach these system dialogs.
bool mesh_request_permission(int kind) {
    static BOOL requesting;
    if (requesting || statusFor(kind) != Prompt) return false;
    requesting = YES;
    void (^done)(void) = ^{
        dispatch_async(dispatch_get_main_queue(), ^{
            requesting = NO;
            if (changedHandler) changedHandler();
        });
    };
    if (@available(macOS 10.15, *)) {
        if (kind == 4 || kind == 5) {
            [AVCaptureDevice requestAccessForMediaType:kind == 4 ? AVMediaTypeAudio : AVMediaTypeVideo
                completionHandler:^(__unused BOOL granted) { done(); }];
            return true;
        }
        if (kind == 6) {
            [SFSpeechRecognizer requestAuthorization:^(__unused SFSpeechRecognizerAuthorizationStatus status) { done(); }];
            return true;
        }
        if (@available(macOS 11, *)) {
            if (kind == 7) {
                [PHPhotoLibrary requestAuthorizationForAccessLevel:PHAccessLevelReadWrite
                    handler:^(__unused PHAuthorizationStatus status) { done(); }];
                return true;
            }
        }
    }
    requesting = NO;
    return false;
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

static const CGFloat width = 468, height = 104;
static NSRect dockFrame(NSRect window, NSRect area) {
    BOOL fallback = NSIsEmptyRect(window);
    CGFloat sidebar = MIN(220, NSWidth(window)*.30);
    CGFloat w = MIN(NSWidth(area)-16, fallback ? width : MIN(540,NSWidth(window)-sidebar-32));
    CGFloat center = fallback ? NSMidX(area) : NSMidX(window)+sidebar/2;
    CGFloat x = MAX(NSMinX(area)+8, MIN(center-w/2, NSMaxX(area)-w-8));
    CGFloat y = fallback ? NSMinY(area)+20 : NSMinY(window)+14;
    return NSMakeRect(round(x), MAX(NSMinY(area)+8, MIN(y, NSMaxY(area)-height)), round(w), height);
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
@property BOOL hover, pressed, dragging, zh, switchOnly;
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
- (void)resetCursorRects { if (!self.switchOnly) [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor]; }
- (void)mouseEntered:(NSEvent *)event { self.hover = YES; self.needsDisplay = YES; }
- (void)mouseExited:(NSEvent *)event { self.hover = NO; self.needsDisplay = YES; }
- (void)mouseDown:(NSEvent *)event {
    if (self.switchOnly) return;
    self.start = event.locationInWindow;
    self.pressed = YES;
    self.needsDisplay = YES;
    [NSCursor.closedHandCursor set];
}
- (void)mouseUp:(NSEvent *)event { if (!self.switchOnly) [self releasePress]; }
- (void)releasePress {
    self.pressed = NO;
    self.needsDisplay = YES;
    [(self.hover ? NSCursor.openHandCursor : NSCursor.arrowCursor) set];
}
- (void)paint:(NSRect)rect preview:(BOOL)preview {
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(rect,1,1) xRadius:10 yRadius:10];
    BOOL highlight = !self.switchOnly && (self.hover || self.pressed || preview);
    NSColor *blue = [NSColor colorWithRed:.32 green:.68 blue:1 alpha:1];
    if (self.dragging && !preview) {
        CGFloat dash[] = {4,3};
        [path setLineDash:dash count:2 phase:0];
        [[NSColor.whiteColor colorWithAlphaComponent:.32] setStroke];
        [path stroke];
        NSString *label = self.zh ? @"松手放入上方权限列表" : @"Drop into the permission list above";
        NSDictionary *attrs = @{NSFontAttributeName:[NSFont systemFontOfSize:12],
            NSForegroundColorAttributeName:NSColor.lightGrayColor};
        [label drawAtPoint:NSMakePoint((NSWidth(rect)-[label sizeWithAttributes:attrs].width)/2,15) withAttributes:attrs];
        return;
    }
    [(preview ? [NSColor colorWithWhite:.18 alpha:.96] :
        [NSColor.whiteColor colorWithAlphaComponent:self.pressed ? .20 : highlight ? .14 : .08]) setFill];
    [path fill];
    [(highlight ? blue : [NSColor.whiteColor colorWithAlphaComponent:.14]) setStroke];
    [path stroke];
    [NSApp.applicationIconImage drawInRect:NSMakeRect(9,5,34,34)];
    [@"Mesh Talk" drawAtPoint:NSMakePoint(51,14) withAttributes:@{
        NSFontAttributeName:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName:NSColor.whiteColor}];
    if (preview) return;
    NSString *action = self.switchOnly ? (self.zh ? @"在设置中开启" : @"Enable in Settings") :
        (self.zh ? @"向上拖动 ↑" : @"Drag up ↑");
    NSDictionary *attrs = @{NSFontAttributeName:[NSFont systemFontOfSize:12 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName:highlight ? blue : NSColor.lightGrayColor};
    [action drawAtPoint:NSMakePoint(NSWidth(rect)-[action sizeWithAttributes:attrs].width-14,15) withAttributes:attrs];
}
- (void)drawRect:(NSRect)dirty { [self paint:self.bounds preview:NO]; }
- (void)mouseDragged:(NSEvent *)event {
    NSPoint p = event.locationInWindow;
    if (!self.pressed || !shouldDrag(self.start, p)) return;
    self.pressed = NO;
    self.dragging = YES;
    self.hover = NO;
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
    NSString *name = [self permissionName];
    if (self.kind > 3)
        self.hint.stringValue = self.zh ? [@"请在系统设置中允许" stringByAppendingString:name] :
            [@"Allow access in " stringByAppendingString:name];
    else if (self.dropped)
        self.hint.stringValue = self.zh ? @"打开开关，如有提示请重启应用" : @"Turn on Mesh Talk. Restart if prompted.";
    else
        self.hint.stringValue = self.zh ? [NSString stringWithFormat:@"拖入上方列表开启%@，已有则打开开关", name] :
            [NSString stringWithFormat:@"Drag up for %@ or turn on Mesh Talk",name];
    self.hint.toolTip = self.hint.stringValue;
}
- (NSString *)permissionName {
    NSArray *names = self.zh ? @[@"",@"屏幕录制",@"辅助功能",@"辅助功能",@"麦克风",@"摄像头",@"语音识别",@"照片",@"通知",@"本地网络"] :
        @[@"",@"Screen Recording",@"Accessibility",@"Accessibility",@"Microphone",@"Camera",@"Speech Recognition",@"Photos",@"Notifications",@"Local Network"];
    return names[self.kind];
}
- (NSButton *)button:(NSString *)label x:(CGFloat)x width:(CGFloat)w action:(SEL)action {
    NSButton *button = [NSButton buttonWithTitle:label target:self action:action];
    button.frame = NSMakeRect(x,65,w,28);
    if (x>100) button.autoresizingMask = NSViewMinXMargin;
    button.bordered = NO;
    button.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
    [self.contentView addSubview:button];
    return button;
}
- (void)build {
    self.releasedWhenClosed = NO;
    if (@available(macOS 10.14, *)) self.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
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
    [self button:@"×" x:width-37 width:30 action:@selector(stop:)].toolTip = self.zh ? @"关闭" : @"Close";
    self.hint = [NSTextField labelWithString:@""];
    self.hint.frame = NSMakeRect(40,68,width-80,20);
    self.hint.autoresizingMask = NSViewWidthSizable;
    self.hint.lineBreakMode = NSLineBreakByTruncatingTail;
    self.hint.alignment = NSTextAlignmentCenter;
    self.hint.font = [NSFont systemFontOfSize:12];
    self.hint.textColor = NSColor.whiteColor;
    [self instructions];
    [surface addSubview:self.hint];
    self.row = [[MeshAppDrag alloc] initWithFrame:NSMakeRect(14,12,width-28,44)];
    self.row.autoresizingMask = NSViewWidthSizable;
    self.row.zh = self.zh;
    self.row.switchOnly = self.kind > 3;
    if (!self.row.switchOnly) {
        NSMenu *menu = [[NSMenu alloc] init];
        [menu addItemWithTitle:self.zh ? @"在 Finder 中显示" : @"Show in Finder"
            action:@selector(reveal:) keyEquivalent:@""].target = self;
        self.row.menu = menu;
    }
    [self.row setAccessibilityElement:YES];
    [self.row setAccessibilityRole:NSAccessibilityImageRole];
    self.row.accessibilityLabel = self.row.switchOnly ? @"Mesh Talk" : self.zh ? @"将 Mesh Talk 拖入权限列表" : @"Drag Mesh Talk to the permission list";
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
    self.arrow.hidden = !docked || self.dropped || self.row.switchOnly;
    [self setFrame:frame display:YES];
    if (!self.dropped && !self.row.switchOnly) {
        [self instructions];
        if (self.hint.intrinsicContentSize.width > self.hint.frame.size.width)
            self.hint.stringValue = self.zh ? @"拖入上方列表，已有则开启" : @"Drag up or turn on Mesh Talk";
    }
    [self.pointer setFrameOrigin:NSMakePoint(NSMinX(frame)+16,NSMaxY(frame)-7)];
    if (self.visible) return;
    self.alphaValue = reduced() ? 1 : 0;
    [self orderFrontRegardless];
    if (!self.row.switchOnly) [self addChildWindow:self.pointer ordered:NSWindowAbove];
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
- (void)showSuccess:(BOOL)limited {
    if (self.pointer.parentWindow) [self removeChildWindow:self.pointer];
    [self.pointer orderOut:nil];
    for (NSView *view in self.contentView.subviews.copy)
        if (view != self.hint) [view removeFromSuperview];
    NSString *format = limited ? (self.zh ? @"✓  %@ · 有限访问" : @"✓  %@ · Limited access") :
        (self.zh ? @"✓  已允许%@" : @"✓  %@ enabled");
    self.hint.stringValue = [NSString stringWithFormat:format,[self permissionName]];
    self.hint.toolTip = nil;
    self.hint.textColor = NSColor.systemGreenColor;
    self.hint.font = [NSFont boldSystemFontOfSize:13];
    self.hint.alignment = NSTextAlignmentCenter;
    CGFloat w = self.hint.intrinsicContentSize.width+36;
    NSRect frame = NSMakeRect(NSMidX(self.frame)-w/2,MAX(NSMinY(self.screen.visibleFrame)+8,NSMinY(self.frame)-66),w,40);
    [self setFrame:frame display:YES];
    self.hint.frame = NSMakeRect(8,10,w-16,20);
    self.ignoresMouseEvents = YES;
    NSAccessibilityPostNotification(self.hint, NSAccessibilityValueChangedNotification);
}
- (void)probe {
    static BOOL checking;
    if (checking || self.completed || self.row.dragging || !self.pid) return;
    checking = YES;
    int kind = self.kind;
    NSUInteger visit = self.visit;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        unsigned status = statusFor(kind);
        BOOL allowed = status == Allowed || status == Limited;
        dispatch_async(dispatch_get_main_queue(), ^{
            checking = NO;
            if (guide != self || visit != self.visit || self.row.dragging) return;
            if (status == Unknown) return;
            if (!allowed) {
                self.seenMissing = YES;
                return;
            }
            if (!self.seenMissing) { [self close]; return; }
            self.completed = YES;
            [self.track invalidate];
            [self.check invalidate];
            if (changedHandler) changedHandler();
            [self showSuccess:status == Limited];
            if (!reduced()) {
                self.alphaValue = 0;
                [NSAnimationContext runAnimationGroup:^(NSAnimationContext *context) {
                    context.duration = .18;
                    self.animator.alphaValue = 1;
                } completionHandler:nil];
            }
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2400*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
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
    [self follow];
    // Local Network has no read-only grant query. Never infer it from discovery.
    if (self.kind != 9) {
        self.check = [NSTimer scheduledTimerWithTimeInterval:1.5 repeats:YES block:^(__unused NSTimer *t) { [weak probe]; }];
        [self probe];
    }
}
@end

void mesh_permission_guide(int kind, bool zh) {
    [guide close];
    if (kind < 1 || kind > 9 || ![NSBundle.mainBundle.bundleURL.pathExtension isEqualToString:@"app"]) return;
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

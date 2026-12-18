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

@interface MeshAppDrag : NSImageView <NSDraggingSource>
@end

@implementation MeshAppDrag
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)resetCursorRects {
    [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor];
}
- (void)mouseDown:(NSEvent *)event {
    NSURL *bundle = NSBundle.mainBundle.bundleURL;
    if (![bundle.pathExtension isEqualToString:@"app"]) return;
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:bundle];
    [item setDraggingFrame:self.bounds contents:self.image];
    [self beginDraggingSessionWithItems:@[item] event:event source:self];
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ? (NSDragOperationCopy | NSDragOperationLink | NSDragOperationGeneric) : NSDragOperationNone;
}
@end

// AppKit owns the guide on the main thread. Retire it on app switch, timeout,
// session change or replacement. A completed drag is never proof of access.
@interface MeshPermissionPanel : NSPanel
@property(nonatomic, strong) NSTimer *expiry;
@property(nonatomic, strong) NSTimer *check;
@end

static MeshPermissionPanel *guide;

@implementation MeshPermissionPanel
- (void)close {
    [self.check invalidate];
    self.check = nil;
    [self.expiry invalidate];
    self.expiry = nil;
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [super close];
    if (guide == self) guide = nil;
}
- (void)changed:(NSNotification *)note {
    NSRunningApplication *app = note.userInfo[NSWorkspaceApplicationKey];
    if (![app.bundleIdentifier isEqualToString:@"com.apple.systempreferences"]) [self close];
}
- (void)reveal:(id)sender {
    [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[NSBundle.mainBundle.bundleURL]];
    [self close];
}
@end

void mesh_permission_guide(int kind, bool zh) {
    [guide close];
    if (!kind || ![NSBundle.mainBundle.bundleURL.pathExtension isEqualToString:@"app"]) return;
    NSRect area = (NSScreen.mainScreen ?: NSScreen.screens.firstObject).visibleFrame;
    NSRect frame = NSMakeRect(NSMidX(area)-211, NSMinY(area)+22, 422, 94);
    guide = [[MeshPermissionPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                  NSWindowStyleMaskNonactivatingPanel | NSWindowStyleMaskFullSizeContentView
        backing:NSBackingStoreBuffered defer:NO];
    guide.releasedWhenClosed = NO;
    guide.titleVisibility = NSWindowTitleHidden;
    guide.titlebarAppearsTransparent = YES;
    guide.hidesOnDeactivate = NO;
    guide.level = NSFloatingWindowLevel;
    guide.collectionBehavior = NSWindowCollectionBehaviorMoveToActiveSpace;
    NSVisualEffectView *surface = [[NSVisualEffectView alloc] initWithFrame:guide.contentView.bounds];
    surface.material = NSVisualEffectMaterialPopover;
    surface.state = NSVisualEffectStateActive;
    guide.contentView = surface;
    MeshAppDrag *icon = [[MeshAppDrag alloc] initWithFrame:NSMakeRect(24,15,62,62)];
    icon.image = NSApp.applicationIconImage;
    icon.imageScaling = NSImageScaleProportionallyUpOrDown;
    icon.accessibilityLabel = @"Mesh Talk";
    [surface addSubview:icon];
    NSString *title = kind == 1 ? (zh ? @"屏幕录制" : @"Screen Recording") :
                                  (zh ? @"辅助功能" : @"Accessibility");
    NSTextField *heading = [NSTextField labelWithString:title];
    heading.font = [NSFont boldSystemFontOfSize:14];
    [heading sizeToFit];
    [heading setFrameOrigin:NSMakePoint(98,57)];
    [surface addSubview:heading];
    NSTextField *hint = [NSTextField wrappingLabelWithString:zh ?
        @"打开 Mesh Talk 旁的开关。列表中没有？将左侧图标拖入列表，或点 ＋ 添加应用。" :
        @"Turn on Mesh Talk. Missing from the list? Drag the icon into the list or use + to add the app."];
    hint.frame = NSMakeRect(98,9,310,42);
    hint.textColor = NSColor.secondaryLabelColor;
    [surface addSubview:hint];
    NSButton *finder = [NSButton buttonWithTitle:@"Finder ↗" target:guide action:@selector(reveal:)];
    finder.frame = NSMakeRect(314,51,92,30);
    [surface addSubview:finder];
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    for (NSString *name in @[NSWorkspaceDidActivateApplicationNotification,
                              NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification])
        [center addObserver:guide selector:@selector(changed:) name:name object:nil];
    guide.expiry = [NSTimer scheduledTimerWithTimeInterval:90 repeats:NO block:^(NSTimer *timer) {
        if (guide.expiry == timer) [guide close];
    }];
    // TCC has no change event here. Only observe the selected capability while
    // guiding. Never queue more checks behind an outstanding system call.
    static BOOL checking = NO;
    __block BOOL sawMissing = NO;
    guide.check = [NSTimer scheduledTimerWithTimeInterval:1.5 repeats:YES block:^(NSTimer *timer) {
        if (checking || guide.check != timer) return;
        checking = YES;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            BOOL granted = kind == 1 ? CGPreflightScreenCaptureAccess() : CGPreflightPostEventAccess();
            dispatch_async(dispatch_get_main_queue(), ^{
                checking = NO;
                if (guide.check != timer) return;
                if (!granted) { sawMissing = YES; return; }
                [timer invalidate];
                guide.check = nil;
                // Already granted on entry: user may be here to revoke access.
                if (!sawMissing) { [guide close]; return; }
                hint.stringValue = zh ? @"✓ 已允许，可以返回 Mesh Talk。" : @"✓ Access enabled. Return to Mesh Talk.";
                [guide.expiry invalidate];
                guide.expiry = [NSTimer scheduledTimerWithTimeInterval:1.3 repeats:NO block:^(NSTimer *end) {
                    if (guide.expiry == end) [guide close];
                }];
            });
        });
    }];
    [guide.check fire];
    [guide orderFrontRegardless];
}

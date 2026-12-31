import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test(
  "Mac permission guide geometry, hit targets and cleanup without desktop activation",
  {
    skip: process.platform !== "darwin",
  },
  () => {
    const dir = mkdtempSync(join(tmpdir(), "mesh-guide-"));
    try {
      const bin = join(dir, "fixture");
      execFileSync(
        "clang",
        [
          "-fobjc-arc",
          "-fblocks",
          "-x",
          "objective-c",
          "-",
          "-o",
          bin,
          ...[
            "AppKit",
            "AVFoundation",
            "Speech",
            "Photos",
            "ApplicationServices",
            "QuartzCore",
          ].flatMap((name) => ["-framework", name]),
        ],
        {
          input: `
#import <ApplicationServices/ApplicationServices.h>
#import <AppKit/AppKit.h>
static dispatch_semaphore_t requested;
static int requestedKind;
static void recordRequest(int kind) {
    requestedKind = kind;
    dispatch_semaphore_signal(requested);
}
#define CGRequestScreenCaptureAccess() recordRequest(1)
#define CGRequestPostEventAccess() _Static_assert(0, "do not reopen Accessibility")
#define AXIsProcessTrustedWithOptions(...) _Static_assert(0, "do not reopen Accessibility")
#define CGPreflightScreenCaptureAccess() false
#define CGPreflightPostEventAccess() false
static bool trusted;
#define AXIsProcessTrusted() trusted
static bool scoped;
@implementation NSProcessInfo (FixtureVersion)
- (BOOL)meshGuideVersion:(NSOperatingSystemVersion)version {
    return scoped && version.majorVersion == 27 && version.minorVersion == 3;
}
@end
#define isOperatingSystemAtLeastVersion meshGuideVersion
#import "src-tauri/macos/PermissionGuide.m"
#include <assert.h>
static int repairs, drags;
@interface FixturePanel : MeshPermissionPanel
@end
@implementation FixturePanel
- (void)repairAccess:(id)sender {
    repairs++;
    self.repairDrag = self.repair.motion != nil;
    self.row.repairing = YES;
    [self instructions];
}
@end
@interface FixtureRow : MeshAppDrag
@end
@implementation FixtureRow
- (void)startBundleDrag:(NSEvent *)event {
    assert(event.locationInWindow.y == 80);
    drags++;
}
@end
static NSEvent *mouse(NSEventType type, CGFloat x, CGFloat y) {
    return [NSEvent mouseEventWithType:type location:NSMakePoint(x,y) modifierFlags:0
        timestamp:0 windowNumber:guide.windowNumber context:nil eventNumber:1 clickCount:1 pressure:1];
}
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc == 2) {
            for (int k=0;k<=10;k++)
                assert(mesh_can_drag_permission(k) == (k>=1 && k<=3));
            return 0;
        }
        NSRect left = NSMakeRect(-1600, -200, 1600, 1000);
        NSRect settings = NSMakeRect(-1400, 110, 800, 650);
        NSRect card = dockFrame(settings, left);
        assert(NSContainsRect(left, card));
        assert(NSContainsRect(left, shiftedFrame(card,left,NSMakePoint(5000,-5000))));
        assert(!repairArguments(9,@"com.mesh-talk.desktop"));
        assert(!repairArguments(3,@"com.other.app"));
        assert(!repairArguments(0,nil));
        assert([repairArguments(1,@"com.mesh-talk.desktop")[1] isEqual:@"ScreenCapture"]);
        for(int k=2;k<=3;k++) {
            NSArray *args=repairArguments(k,@"com.mesh-talk.desktop");
            assert(args.count==3 && [args.firstObject isEqual:@"reset"] && [args[1] isEqual:@"Accessibility"] && [args.lastObject isEqual:@"com.mesh-talk.desktop"]);
        }
        assert(languageIndex(@"zh-TW")==6 && languageIndex(@"pt-BR")==2 && languageIndex(@"yue")==7);
        for (int lang=0;lang<8;lang++) {
            for (int key=0;key<=GuideScope;key++) assert(guideText(lang,key).length);
            for (int k=1;k<=9;k++) assert(permissionName(lang,k).length);
        }
        assert(NSMinY(card) == NSMinY(settings)+14);
        assert(NSContainsRect(settings,card));
        assert(NSWidth(dockFrame(NSMakeRect(-1400,0,650,550),left)) < NSWidth(card));
        assert(NSMidX(card) > NSMidX(settings));
        assert(NSContainsRect(left, dockFrame(NSMakeRect(-350,-200,600,500),left)));
        assert(NSMidX(dockFrame(NSZeroRect,left)) == NSMidX(left));
        assert(!shouldDrag(NSZeroPoint,NSMakePoint(1,1)));
        assert(shouldDrag(NSZeroPoint,NSMakePoint(0,2)));
        for (int kind=0;kind<=10;kind++) {
            assert(dragTarget(kind) == (kind>=1 && kind<=3));
            assert(!mesh_can_drag_permission(kind)); // Standalone fixture, no .app.
        }
        trusted = true;
        assert(!dragTarget(2) && statusFor(2) == Unconfirmed);
        assert(dragTarget(1) && dragTarget(3));
        trusted = false;
        NSRect row = NSMakeRect(0,0,380,44);
        for (int x=0;x<=380;x+=20) for (int y=0;y<=44;y+=4) {
            NSRect chip = previewFrame(NSMakePoint(x,y),NSMakePoint(100,120),row);
            assert(fabs(NSMinX(chip) + x*152./380 - 100) < .001);
            assert(NSMinY(chip) + y == 120);
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        guide.kind = 1;
        [guide build];
        guide.arrow.hidden = NO;
        for (int x=18; x<417; x+=8)
            assert([guide.contentView hitTest:NSMakePoint(x,32)] == guide.row);
        for (int lang=0; lang<8; lang++) for (int drop=0; drop<2; drop++) {
            guide.language = lang;
            guide.dropped = drop;
            [guide instructions];
            assert(guide.hint.intrinsicContentSize.width <= NSWidth(guide.hint.frame));
        }
        assert(!guide.visible);
        guide.dropped=NO;
        guide.placementDeadline=11.5;
        assert(![guide canPlace:CGRectZero at:10]);
        assert(![guide canPlace:CGRectZero at:10.6]);
        assert(![guide canPlace:settings at:10.7]);
        NSRect moved=NSOffsetRect(settings,30,15);
        assert(![guide canPlace:moved at:10.8]);
        assert([guide canPlace:moved at:10.9]);
        guide.docked=YES;
        assert(![guide canPlace:CGRectZero at:12]);
        assert([guide canPlace:settings at:12]);
        [guide pause];
        assert(!guide.docked && CGRectIsEmpty(guide.candidateBounds));
        assert([guide canPlace:CGRectZero at:12]);
        guide.seenMissing=YES;
        [guide instructions];
        assert(!guide.dropped && !guide.repair.hidden && !repairTask);
        assert(![guide.hint.stringValue isEqual:guideText(guide.language,GuideDragRepair)]);
        assert([guide.contentView hitTest:NSMakePoint(50,32)]==guide.row);
        assert([guide.contentView hitTest:NSMakePoint(width-80,32)]==guide.repair);
        guide.row.destination=NSMakeRect(0,0,800,650);
        [guide.row finishDrag:NSMakePoint(300,300) operation:NSDragOperationNone];
        assert(guide.dropped && !guide.repair.hidden && !guide.completed && !repairTask);
        assert([guide.hint.stringValue isEqual:guideText(guide.language,GuideDragRepair)]);
        [guide.row finishDrag:NSMakePoint(-200,300) operation:NSDragOperationCopy];
        assert(!guide.dropped && !repairTask);
        [guide.row finishDrag:NSMakePoint(-20,10) operation:NSDragOperationNone];
        assert(!guide.dropped && !guide.repair.hidden && !guide.completed && !repairTask);
        assert(guide.row.menu.numberOfItems==2);
        guide.dropped=YES;
        [guide instructions];
        assert(!guide.repair.hidden && !repairTask);
        assert([guide.repair.title hasPrefix:guideText(guide.language,GuideRepair)]);
        assert(guide.repair.action==@selector(repairAccess:));
        guide.pid=0;
        [guide finishRepair:NO];
        assert(guide.manual && !guide.dropped && guide.repair.hidden && !guide.completed);
        [guide finishRepair:YES];
        assert(guide.resetDone && !guide.dropped && !guide.completed);
        requested = dispatch_semaphore_create(0);
        guide.pid=1;
        for (int k=1;k<=3;k++) {
            guide.kind=k;
            [guide finishRepair:YES];
            if (k==1) {
                assert(dispatch_semaphore_wait(requested,dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC))==0);
                assert(requestedKind==1);
            } else {
                assert(guide.resetDone && guide.repair.hidden && !guide.row.switchOnly);
                [guide.row finishDrag:NSMakePoint(-20,10) operation:NSDragOperationNone];
                assert(guide.resetDone && guide.repair.hidden);
                [guide.row finishDrag:NSMakePoint(300,300) operation:NSDragOperationCopy];
                assert(guide.dropped && guide.repair.hidden && !repairTask);
            }
            assert(!guide.completed);
        }
        assert(requestedKind==1);
        [guide checkSoon];
        NSTimer *retry=guide.retry;
        [guide checkSoon];
        assert(guide.retry==retry && retry.valid);
        guide.pid=0;
        assert(guide.pointer.ignoresMouseEvents);
        assert(!guide.pointer.visible);
        [guide scheduleFollow:NO];
        NSTimer *idle=guide.track;
        [guide scheduleFollow:YES];
        assert(!idle.valid);
        NSTimer *follow=guide.track;
        assert(follow.valid && follow.timeInterval < 0.017);
        [guide pause];
        assert(!follow.valid && !retry.valid && !guide.track && !guide.check);
        [guide showSuccess:NO];
        assert(guide.ignoresMouseEvents && NSHeight(guide.frame)==40);
        [guide close];
        assert(!guide);
        guide = [[FixturePanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        guide.kind=3;
        [guide build];
        guide.pid=42;
        guide.seenMissing=YES;
        FixtureRow *fixtureRow = [[FixtureRow alloc] initWithFrame:guide.row.frame];
        [guide.contentView replaceSubview:guide.row with:fixtureRow];
        guide.row = fixtureRow;
        CGFloat x=width-80;
        [guide instructions];
        [guide.repair mouseDown:mouse(NSEventTypeLeftMouseDown,x,32)];
        [guide.repair mouseDragged:mouse(NSEventTypeLeftMouseDragged,x-20,33)];
        [guide.repair mouseUp:mouse(NSEventTypeLeftMouseUp,x-20,33)];
        assert(!repairs && !guide.repair.press);
        for (int mode=0;mode<5;mode++) {
            guide.manual=guide.resetDone=NO;
            [guide instructions];
            [guide.repair mouseDown:mouse(NSEventTypeLeftMouseDown,x,32)];
            [guide.repair mouseDragged:mouse(NSEventTypeLeftMouseDragged,x,35)];
            assert(repairs==mode);
            [guide.repair mouseDragged:mouse(NSEventTypeLeftMouseDragged,x,48)];
            [guide.repair mouseDragged:mouse(NSEventTypeLeftMouseDragged,x,80)];
            assert(repairs==mode+1);
            assert([guide.hint.stringValue isEqual:guideText(guide.language,GuideHold)]);
            if (mode==1) [guide.repair mouseUp:mouse(NSEventTypeLeftMouseUp,x,80)];
            [guide finishRepair:mode!=2 buttons:mode==3?0:1 foreground:mode==4?43:42];
            assert(drags==1 && !guide.repair.press && !guide.repair.motion);
            if (mode==1) assert([guide.hint.stringValue isEqual:guideText(guide.language,GuideContinue)]);
        }
        guide.resetDone=NO;
        [guide instructions];
        [guide.repair mouseDown:mouse(NSEventTypeLeftMouseDown,x,32)];
        [guide.repair mouseUp:mouse(NSEventTypeLeftMouseUp,x,32)];
        assert(repairs==6 && !guide.repairDrag && drags==1);
        [guide close];
        scoped=true;
        assert(dragTarget(1) && !dragTarget(2) && !dragTarget(3));
        for (int kind=2;kind<=3;kind++) {
            assert(!repairArguments(kind,@"com.mesh-talk.desktop"));
            guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
                styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                backing:NSBackingStoreBuffered defer:NO];
            guide.kind=kind;
            [guide build];
            assert(guide.row.switchOnly && !guide.repair && !guide.row.menu);
            assert([guide.hint.stringValue isEqual:guideText(guide.language,GuideScope)]);
            [guide close];
        }
        scoped=false;
        trusted = true;
        for (int kind=2; kind<=9; kind++) {
            if (kind == 3) continue;
            guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
                styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                backing:NSBackingStoreBuffered defer:NO];
            guide.kind = kind;
            [guide build];
            assert(guide.row.switchOnly && !guide.row.menu && !guide.repair);
            assert(guide.row.inputRetry == (kind == 2));
            if (kind == 2) {
                guide.seenMissing = YES;
                [guide instructions];
                assert([guide.hint.stringValue isEqual:guideText(guide.language,GuideInputRetry)]);
            }
            [guide close];
        }
    }
}
`,
        },
      );
      execFileSync(bin);
      // Repeat the capability probe inside a real bundle without starting AppKit.
      const contents = join(dir, "Fixture.app", "Contents");
      mkdirSync(join(contents, "MacOS"), { recursive: true });
      writeFileSync(
        join(contents, "Info.plist"),
        `<plist version="1.0"><dict>
          <key>CFBundleExecutable</key><string>fixture</string>
          <key>CFBundlePackageType</key><string>APPL</string>
          <key>CFBundleIdentifier</key><string>org.example.permission-fixture</string>
        </dict></plist>`,
      );
      const bundled = join(contents, "MacOS", "fixture");
      renameSync(bin, bundled);
      execFileSync(bundled, ["--probe"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);

test(
  "Missing Accessibility on an external selection opens the guide without opening translation",
  { skip: process.platform !== "darwin" },
  () => {
    const dir = mkdtempSync(join(tmpdir(), "mesh-selection-guide-"));
    try {
      const bin = join(dir, "fixture");
      execFileSync("clang", [
        "-fobjc-arc",
        "-fblocks",
        "src-tauri/macos/SelectionOverlayTests.m",
        "-framework",
        "AppKit",
        "-framework",
        "ApplicationServices",
        "-framework",
        "QuartzCore",
        "-o",
        bin,
      ]);
      execFileSync(bin);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);

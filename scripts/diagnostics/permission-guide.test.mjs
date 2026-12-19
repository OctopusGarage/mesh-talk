import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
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
#import "src-tauri/macos/PermissionGuide.m"
#include <assert.h>
int main(void) {
    @autoreleasepool {
        NSRect left = NSMakeRect(-1600, -200, 1600, 1000);
        NSRect settings = NSMakeRect(-1400, 110, 800, 650);
        NSRect card = dockFrame(settings, left);
        assert(NSContainsRect(left, card));
        assert(NSMinY(card) == NSMinY(settings)+14);
        assert(NSContainsRect(settings,card));
        assert(NSWidth(dockFrame(NSMakeRect(-1400,0,650,550),left)) < NSWidth(card));
        assert(NSMidX(card) > NSMidX(settings));
        assert(NSContainsRect(left, dockFrame(NSMakeRect(-350,-200,600,500),left)));
        assert(NSMidX(dockFrame(NSZeroRect,left)) == NSMidX(left));
        assert(!shouldDrag(NSZeroPoint,NSMakePoint(1,1)));
        assert(shouldDrag(NSZeroPoint,NSMakePoint(0,2)));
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
        for (int lang=0; lang<2; lang++) for (int drop=0; drop<2; drop++) {
            guide.zh = lang;
            guide.dropped = drop;
            [guide instructions];
            assert(guide.hint.intrinsicContentSize.width <= NSWidth(guide.hint.frame));
        }
        assert(!guide.visible);
        assert(guide.pointer.ignoresMouseEvents);
        assert(!guide.pointer.visible);
        [guide scheduleFollow:NO];
        NSTimer *idle=guide.track;
        [guide scheduleFollow:YES];
        assert(!idle.valid);
        NSTimer *follow=guide.track;
        assert(follow.valid && follow.timeInterval < 0.034);
        [guide pause];
        assert(!follow.valid && !guide.track && !guide.check);
        [guide showSuccess:NO];
        assert(guide.ignoresMouseEvents && NSHeight(guide.frame)==40);
        [guide close];
        assert(!guide);
        for (int kind=4; kind<=9; kind++) {
            guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
                styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                backing:NSBackingStoreBuffered defer:NO];
            guide.kind = kind;
            [guide build];
            assert(guide.row.switchOnly && !guide.row.menu);
            [guide close];
        }
    }
}
`,
        },
      );
      execFileSync(bin);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);

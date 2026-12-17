#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

extern bool mesh_console_ready(void);
typedef struct { uint32_t id; int32_t x,y; uint32_t w,h; uint8_t identity[16]; } Panel;

int mesh_panels(Panel *out) {
    @autoreleasepool {
        if (@available(macOS 14.0,*)) {
            if (!mesh_console_ready() || !CGPreflightScreenCaptureAccess()) return 0;
            CGDirectDisplayID ids[9]; uint32_t count = 0;
            if (CGGetActiveDisplayList(9,ids,&count) || count > 8) return 0;
            for (uint32_t i=0;i<count;i++) {
                CGRect b=CGDisplayBounds(ids[i]);
                if (CGDisplayIsAsleep(ids[i]) || CGDisplayIsInMirrorSet(ids[i])) return 0;
                CFUUIDRef uuid=CGDisplayCreateUUIDFromDisplayID(ids[i]);
                if (!uuid) return 0;
                CFUUIDBytes identity=CFUUIDGetUUIDBytes(uuid);
                CFRelease(uuid);
                out[i]=(Panel){ids[i],b.origin.x,b.origin.y,b.size.width,b.size.height,{0}};
                memcpy(out[i].identity,&identity,16);
            }
            return count;
        }
        return 0;
    }
}

// Run only on a blocking worker. The callback owns its data until the copy.
size_t mesh_panel_jpeg(uint32_t display, uint8_t *out, size_t capacity) {
    @autoreleasepool {
        if (@available(macOS 14.0,*)) {
            if (!mesh_console_ready() || !CGPreflightScreenCaptureAccess()) return 0;
            dispatch_semaphore_t done=dispatch_semaphore_create(0);
            __block NSData *data=nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
                completionHandler:^(SCShareableContent *content, NSError *error) {
                if (error) { dispatch_semaphore_signal(done); return; }
                for (SCDisplay *panel in content.displays) {
                    if (panel.displayID != display) continue;
                    SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:panel excludingWindows:@[]];
                    SCStreamConfiguration *config=[SCStreamConfiguration new];
                    double scale=MIN(1.0,1920.0/MAX(panel.width,panel.height));
                    config.width=round(panel.width*scale);
                    config.height=round(panel.height*scale);
                    config.showsCursor=YES;
                    [SCScreenshotManager captureImageWithFilter:filter configuration:config
                      completionHandler:^(CGImageRef image, NSError *failure) {
                        if (image && !failure) {
                            NSBitmapImageRep *rep=[[NSBitmapImageRep alloc] initWithCGImage:image];
                            data=[rep representationUsingType:NSBitmapImageFileTypeJPEG properties:@{NSImageCompressionFactor:@0.82}];
                        }
                        dispatch_semaphore_signal(done);
                    }];
                    return;
                }
                dispatch_semaphore_signal(done);
            }];
            if (dispatch_semaphore_wait(done,dispatch_time(DISPATCH_TIME_NOW, 3*NSEC_PER_SEC)) ||
                !data.length || data.length>capacity) return 0;
            memcpy(out,data.bytes,data.length);
            return data.length;
        }
        return 0;
    }
}

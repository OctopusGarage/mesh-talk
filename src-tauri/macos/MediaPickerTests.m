// Build separately from the app. The fixture never opens a window or asks
// for Photos access. Only repository images are used for optional snapshots.
#import "MediaPicker.m"
@interface MTMockAsset : NSObject
@property(nonatomic) NSDate *creationDate;
@property(nonatomic) PHAssetMediaType mediaType;
@property(nonatomic) NSTimeInterval duration;
@end
@implementation MTMockAsset
@end
@interface MTFixturePicker : MTMediaPicker
@end
@implementation MTFixturePicker
- (void)reload:(id)sender {
}
@end

static void unexpectedSubmit(void *context, const char *value) {
  NSCAssert(NO, @"device result must await Send");
}
API_AVAILABLE(macos(13))
@interface MTFixtureCapture : MTContinuityCapture
@end
@implementation MTFixtureCapture
- (void)authorizeCamera {
} // A layout test must never prompt or operate a camera.
@end

API_AVAILABLE(macos(13))
static void checkCapture(NSDictionary *locale, MTMediaPicker *picker,
                         NSImage *original) {
  MTFixtureCapture *capture = [MTFixtureCapture new];
  capture.parent = picker.parent;
  capture.sheet = picker.sheet;
  capture.imagesOnly = picker.imagesOnly;
  capture.reply = unexpectedSubmit;
  NSMutableDictionary *labels = [locale[@"cameraCapture"] mutableCopy];
  labels[@"shutter"] = labels[@"title"];
  labels[@"mic"] = labels[@"phone"][@"chooseMic"];
  labels[@"cancel"] = locale[@"common"][@"cancel"];
  labels[@"send"] = locale[@"composer"][@"send"];
  capture.labels = labels;
  [capture showRecents];
  NSCAssert(!capture.shutter.enabled && !capture.record.enabled,
            @"No acquisition before permission");
  NSCAssert(capture.imagesOnly == (capture.record == nil) &&
                capture.imagesOnly == (capture.microphones == nil),
            @"Protected capture is still only");
  NSCAssert(
      !NSIntersectsRect(capture.cancelButton.frame, capture.shutter.frame),
      @"Capture controls overlap");
  NSURL *url = [NSFileManager.defaultManager.temporaryDirectory
      URLByAppendingPathComponent:[NSUUID.UUID.UUIDString
                                      stringByAppendingPathExtension:@"jpg"]];
  NSCAssert([original.TIFFRepresentation writeToURL:url atomically:YES],
            @"test image");
  [capture review:url];
  NSCAssert(capture.send.action == @selector(confirm:) &&
                capture.shutter.hidden,
            @"Explicit review");
  [capture retake:nil];
  NSCAssert(!capture.result &&
                ![NSFileManager.defaultManager fileExistsAtPath:url.path],
            @"Retake must discard");
  capture.retired = YES;
  [capture review:url];
  NSCAssert(!capture.result, @"Late capture cannot reopen review");
}

static void check(NSString *language, BOOL narrow, BOOL dark, BOOL protected) {
  NSData *json =
      [NSData dataWithContentsOfFile:
                  [NSString stringWithFormat:@"frontend/src/locales/%@.json",
                                             language]];
  NSDictionary *locale = [NSJSONSerialization JSONObjectWithData:json
                                                         options:0
                                                           error:nil];
  NSMutableDictionary *labels =
      [locale[@"cameraCapture"][@"picker"] mutableCopy];
  if (protected) {
    labels[@"options"] = labels[@"photoFormat"];
    labels[@"compatible"] = labels[@"convertPhoto"];
  }
  labels[@"phone"] = locale[@"cameraCapture"][@"phone"][@"library"];
  labels[@"mirrorHint"] = locale[@"cameraCapture"][@"phone"][@"hint"];
  labels[@"camera"] = locale[@"cameraCapture"][@"open"];
  labels[@"cancel"] = locale[@"common"][@"cancel"];
  labels[@"send"] = locale[@"composer"][@"send"];
  MTFixturePicker *picker = [MTFixturePicker new];
  labels[@"accent"] = dark ? @"163 42% 61%" : @"163 43% 30%";
  labels[@"ink"] = dark ? @"175 28% 10%" : @"0 0% 100%";
  labels[@"surface"] = dark ? @"174 12% 14%" : @"44 28% 99%";
  labels[@"remove"] = locale[@"common"][@"remove"];
  picker.labels = labels;
  picker.imagesOnly = protected;
  picker.parent = [[NSWindow alloc]
      initWithContentRect:NSMakeRect(0, 0, narrow ? 520 : 900, 700)
                styleMask:0
                  backing:NSBackingStoreBuffered
                    defer:NO];
  picker.sheet = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 500, 400)
                                            styleMask:NSWindowStyleMaskTitled
                                              backing:NSBackingStoreBuffered
                                                defer:NO];
  picker.sheet.appearance = [NSAppearance
      appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
  [picker showRecents];
  NSCAssert(!picker.send.enabled && picker.localButton.enabled &&
                (protected == (picker.filter == nil)),
            @"wrong initial state");
  NSCAssert(
      picker.phoneButton && !picker.phoneButton.hidden &&
          !NSIntersectsRect(picker.send.frame, picker.phoneButton.frame) &&
          [picker.phoneButton.toolTip isEqual:labels[@"mirrorHint"]],
      @"phone library available without a local selection");
  NSCAssert(picker.service &&
                [picker.service
                    validRequestorForSendType:nil
                                   returnType:NSPasteboardTypePNG] ==
                    picker.service,
            @"image service");
  NSPasteboard *empty = [NSPasteboard pasteboardWithUniqueName];
  NSCAssert(![picker.service readSelectionFromPasteboard:empty],
            @"reject empty service result");
  [empty releaseGlobally];
  // A nil operation queue prevents any system thumbnail request.
  NSMutableArray *assets = [NSMutableArray array];
  for (int i = 0; i < 48; ++i) {
    MTMockAsset *asset = [MTMockAsset new];
    asset.creationDate = [NSDate dateWithTimeIntervalSince1970:i];
    asset.mediaType = !protected && i % 4 == 0 ? PHAssetMediaTypeVideo
                                               : PHAssetMediaTypeImage;
    asset.duration = i + 7;
    [assets addObject:asset];
  }
  PHFetchOptions *options = recentOptions(protected, 0);
  NSCAssert(options.fetchLimit == 48, @"bounded recent results");
  [assets sortUsingDescriptors:options.sortDescriptors];
  NSCAssert([[(MTMockAsset *)assets.firstObject creationDate]
                timeIntervalSince1970] == 47,
            @"newest first");
  NSCAssert([[assets filteredArrayUsingPredicate:recentOptions(NO, 2).predicate]
                count] == (protected ? 0 : 12),
            @"video filter");
  [picker render:assets];
  NSArray<MTPhotoTile *> *tiles = [picker.scroll.documentView subviews];
  NSCAssert(tiles.count == 48 && tiles.firstObject.frame.origin.y == 0,
            @"first row");
  NSArray *samples = @[ @"Cesc-Fabregas", @"Lionel Messi", @"Neymar" ];
  for (MTPhotoTile *tile in tiles) {
    tile.enabled = YES;
    tile.image = [[NSImage alloc]
        initWithContentsOfFile:
            [NSString
                stringWithFormat:@"frontend/e2e/fixtures/site-capture/%@.webp",
                                 samples[(tile.tag * 7 + tile.tag / 6) % 3]]];
  }
  if (getenv("MT_PICKER_SNAPSHOTS")) {
    NSView *grid = picker.sheet.contentView;
    [grid layoutSubtreeIfNeeded];
    NSBitmapImageRep *rep =
        [grid bitmapImageRepForCachingDisplayInRect:grid.bounds];
    [grid cacheDisplayInRect:grid.bounds toBitmapImageRep:rep];
    NSString *path =
        [NSString stringWithFormat:@"tmp/phone-picker-%@-%d-%d-%d.png",
                                   language, narrow, dark, protected];
    [[rep representationUsingType:NSBitmapImageFileTypePNG
                       properties:@{}] writeToFile:path atomically:YES];
  }
  NSCAssert(!picker.compatible.state && !picker.motion.state, @"opt in");
  [picker toggle:picker.compatible];
  NSCAssert(picker.compatible.state, @"conversion enabled");
  [picker toggle:picker.compatible];
  MTPhotoTile *first = tiles.firstObject;
  NSImage *original = first.image;
  [picker applyThumbnail:nil tile:first generation:picker.generation + 1];
  NSCAssert(first.image == original && first.enabled, @"stale generation");
  [picker applyThumbnail:nil tile:first generation:picker.generation];
  NSCAssert(!first.enabled, @"missing local thumbnail");
  [picker applyThumbnail:original tile:first generation:picker.generation];
  NSCAssert(first.enabled && first.image == original, @"local thumbnail");
  [picker selectTile:tiles[3]];
  [picker selectTile:tiles[1]];
  NSCAssert(tiles[1].ordinal == (protected ? 1 : 2) && picker.send.enabled &&
                picker.localButton.hidden && picker.phoneButton.hidden,
            @"selection order");
  NSCAssert(!NSIntersectsRect(picker.send.frame, picker.libraryButton.frame),
            @"button collision");
  NSCAssert(!NSIntersectsRect(picker.status.frame, picker.filter.frame),
            @"header collision");
  MTPhotoTile *selected = [picker.strip.documentView subviews].firstObject;
  NSCAssert(selected.removable && selected.video == !protected,
            @"strip affordances");
  NSEvent * (^hoverEvent)(NSEventType) = ^NSEvent *(NSEventType type) {
    return [NSEvent enterExitEventWithType:type
                                  location:NSZeroPoint
                             modifierFlags:0
                                 timestamp:0
                              windowNumber:0
                                   context:nil
                               eventNumber:0
                            trackingNumber:0
                                  userData:NULL];
  };
  [selected mouseEntered:hoverEvent(NSEventTypeMouseEntered)];
  NSCAssert(selected.hovering, @"strip removal hover");
  [selected mouseExited:hoverEvent(NSEventTypeMouseExited)];
  NSCAssert(!selected.hovering, @"strip hover retired");
  NSView *view = picker.sheet.contentView;
  for (NSView *control in view.subviews) {
    if ([control isKindOfClass:NSPopUpButton.class]) {
      NSCAssert([control.toolTip isEqual:labels[@"options"]] &&
                    !NSIntersectsRect(control.frame, picker.filter.frame),
                @"options label and layout");
    }
  }
  if (protected) {
    NSCAssert(
        [[view.subviews
            filteredArrayUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(
                                                         NSView *v,
                                                         NSDictionary
                                                             *bindings) {
              return [v isKindOfClass:NSTextField.class] &&
                     [[(NSTextField *)v stringValue] isEqual:labels[@"single"]];
            }]] count] == 1,
        @"single photo hint");
  }
  [view layoutSubtreeIfNeeded];
  if (getenv("MT_PICKER_SNAPSHOTS")) {
    NSBitmapImageRep *rep =
        [view bitmapImageRepForCachingDisplayInRect:view.bounds];
    [view cacheDisplayInRect:view.bounds toBitmapImageRep:rep];
    NSString *path =
        [NSString stringWithFormat:@"tmp/picker-%@-%d-%d-%d.png", language,
                                   narrow, dark, protected];
    [[rep representationUsingType:NSBitmapImageFileTypePNG
                       properties:@{}] writeToFile:path atomically:YES];
  }
  // Replacing the grid must retain the selected strip without making old
  // tiles actionable. A stale click cannot mutate the current selection.
  NSUInteger oldGeneration = picker.generation;
  [picker resetGrid];
  [picker resetGrid];
  [picker render:@[ assets[1] ]];
  MTPhotoTile *remaining = [picker.scroll.documentView subviews].firstObject;
  [picker applyThumbnail:original tile:remaining generation:oldGeneration];
  NSCAssert(!remaining.enabled, @"late filtered result");
  [picker selectTile:tiles[2]];
  NSCAssert(picker.selection.count == (protected ? 1 : 2), @"stale click");
  MTPhotoTile *remove = [picker.strip.documentView subviews].firstObject;
  [remove sendAction:remove.action to:remove.target];
  if (!protected) {
    NSCAssert(picker.selection.firstObject == assets[1] &&
                  remaining.ordinal == 1,
              @"ordered removal");
    [picker removeSelected:picker.strip.documentView.subviews.firstObject];
    [picker toggle:picker.motion];
    NSCAssert(picker.limit == 12, @"paired limit");
    [picker toggle:picker.motion];
    NSCAssert(picker.limit == 24, @"regular limit");
    if (narrow && [language isEqual:@"zh-Hans"]) {
      [picker render:assets];
      NSArray<MTPhotoTile *> *batch = [picker.scroll.documentView subviews];
      for (NSUInteger limit = 12; limit <= 24; limit += 12) {
        [picker toggle:picker.motion];
        for (NSUInteger i = 0; i < limit; i++) {
          [picker applyThumbnail:original
                            tile:batch[i]
                      generation:picker.generation];
          [picker selectTile:batch[i]];
        }
        NSView *row = picker.strip.documentView;
        NSCAssert(row.subviews.count == limit &&
                      batch[limit - 1].ordinal == (NSInteger)limit,
                  @"full strip");
        NSCAssert(
            NSMinX(row.visibleRect) > 0 &&
                NSContainsRect(row.visibleRect, row.subviews.lastObject.frame),
            @"newest visible");
        [row scrollRectToVisible:row.subviews.firstObject.frame];
        NSCAssert(
            NSContainsRect(row.visibleRect, row.subviews.firstObject.frame),
            @"first reachable");
        [picker removeSelected:row.subviews.firstObject];
        NSCAssert(batch[1].ordinal == 1 &&
                      batch[limit - 1].ordinal == (NSInteger)limit - 1,
                  @"batch renumbering");
        while (picker.selection.count)
          [picker removeSelected:picker.strip.documentView.subviews.lastObject];
      }
    }
  } else {
    NSCAssert(!picker.motion && picker.limit == 1, @"image only");
  }
  NSCAssert(!picker.send.enabled && !picker.localButton.hidden &&
                picker.strip.hidden,
            @"deselect");
  MTPhotoServiceButton *service = picker.service;
  NSPasteboard *board = [NSPasteboard pasteboardWithUniqueName];
  [board setData:original.TIFFRepresentation forType:NSPasteboardTypeTIFF];
  picker.reply = unexpectedSubmit;
  NSCAssert([service readSelectionFromPasteboard:board] && picker.devicePhoto &&
                picker.send.action == @selector(confirmDevicePhoto:),
            @"review imported image before send");
  NSCAssert(![service readSelectionFromPasteboard:board],
            @"retired service cannot replace the review");
  [board releaseGlobally];
  [picker retireGrid];
  NSCAssert(!picker.assets && !picker.scroll && !picker.selection,
            @"retired grid");
  if (@available(macOS 13, *))
    checkCapture(locale, picker, original);
}
@interface MTMockDevice : NSObject
@property(nonatomic) BOOL isContinuityCamera;
@property(nonatomic, getter=isConnected) BOOL connected;
@property(nonatomic) NSString *deviceType;
@end
@implementation MTMockDevice
- (BOOL)hasMediaType:(NSString *)kind {
  return [kind isEqual:AVMediaTypeVideo];
}
@end

API_AVAILABLE(macos(13))
static void checkSource(void) {
  MTMockDevice *local = [MTMockDevice new], *phone = [MTMockDevice new],
               *desk = [MTMockDevice new];
  local.connected = phone.connected = desk.connected = YES;
  desk.isContinuityCamera = phone.isContinuityCamera = YES;
  desk.deviceType = AVCaptureDeviceTypeDeskViewCamera;
  NSCAssert(!phoneCamera(@[ (id)local, (id)desk ]),
            @"Never use a Mac or desk camera");
  NSCAssert(phoneCamera(@[ (id)local, (id)phone ]) == (id)phone,
            @"Ignore device names");
  phone.connected = NO;
  NSCAssert(!phoneCamera(@[ (id)phone, (id)local ]), @"No silent fallback");
}
static void checkMirror(void) {
  NSFileManager *fm = NSFileManager.defaultManager;
  NSURL *root =
      [fm.temporaryDirectory URLByAppendingPathComponent:NSUUID.UUID.UUIDString
                                             isDirectory:YES];
  NSCAssert([fm createDirectoryAtURL:root
                withIntermediateDirectories:NO
                                 attributes:nil
                                      error:nil],
            @"fixture root");
  NSURL *a = [root URLByAppendingPathComponent:@"child.heic"],
        *b = [root URLByAppendingPathComponent:@"movie.mov"];
  [@"A" writeToURL:a atomically:YES encoding:NSUTF8StringEncoding error:nil];
  [@"B" writeToURL:b atomically:YES encoding:NSUTF8StringEncoding error:nil];
  NSPasteboard *board = [NSPasteboard pasteboardWithUniqueName];
  [board writeObjects:@[ b, a ]];
  MTMirrorDrop *drop =
      [[MTMirrorDrop alloc] initWithFrame:NSMakeRect(0, 0, 458, 190)];
  drop.loading = @"Loading";
  drop.root = root;
  __block NSArray *result = nil;
  drop.received = ^(NSArray *names) {
    result = names;
  };
  drop.imagesOnly = YES;
  NSCAssert(![drop receive:board], @"Protected mode rejects a mixed batch");
  drop.imagesOnly = NO;
  NSCAssert([drop receive:board] && ![drop receive:board], @"Single drop");
  NSDate *limit = [NSDate dateWithTimeIntervalSinceNow:3];
  while (!result && limit.timeIntervalSinceNow > 0)
    [NSRunLoop.currentRunLoop
        runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
  NSCAssert(result.count == 2 && [result[0] hasSuffix:@".mov"] &&
                [result[1] hasSuffix:@".heic"],
            @"Ordered copies");
  NSCAssert(![result[0] isEqual:b.lastPathComponent] &&
                ![result[1] isEqual:a.lastPathComponent],
            @"Isolated names");
  // Exercise the asynchronous promise callback, including provider failure.
  for (NSUInteger mode = 0; mode < 3; mode++) {
    MTMirrorDrop *promise = [[MTMirrorDrop alloc] initWithFrame:drop.frame];
    promise.root = root;
    promise.remaining = 1;
    promise.names = [NSMutableArray arrayWithObject:NSNull.null];
    promise.titles = [promise.names mutableCopy];
    __block BOOL called = NO;
    promise.received = ^(NSArray *names) {
      called = YES;
      NSCAssert(mode == 0 ? [names isEqual:@[ a.lastPathComponent ]] : !names,
                @"Promised file validation");
    };
    [promise stage:mode == 1 ? nil : a index:0 promised:YES];
    if (mode == 2)
      promise.received = nil;
    [NSRunLoop.currentRunLoop
        runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.03]];
    NSCAssert(called == (mode != 2), @"Cancellation retires callbacks");
  }
  [board releaseGlobally];
  [fm removeItemAtURL:root error:nil];
}

int main(void) {
  @autoreleasepool {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    if (@available(macOS 13, *))
      checkSource();
    checkMirror();
    for (NSString *lang in @[
           @"en", @"zh-Hans", @"zh-Hant", @"yue", @"es", @"pt-BR", @"ja", @"ko"
         ]) {
      for (int variant = 0; variant < 3; variant++)
        @autoreleasepool {
          check(lang, variant != 0, variant == 1, variant == 2);
        }
    }
    puts("24 hidden picker scenarios passed");
  }
}

// One conversation owns the sheet and its temporary selected copies.
#import <AVFoundation/AVFoundation.h>
#import <Cocoa/Cocoa.h>
#import <ImageIO/ImageIO.h>
#import <Photos/Photos.h>
#import <PhotosUI/PhotosUI.h>

typedef void (*Reply)(void *, const char *);
static BOOL openMirror(void) {
  if (@available(macOS 15, *)) {
    NSURL *app =
        [NSURL fileURLWithPath:@"/System/Applications/iPhone Mirroring.app"];
    return [NSWorkspace.sharedWorkspace openURL:app];
  }
  return NO;
}
static const unsigned long long budget = 2ULL << 30;

static BOOL movie(NSString *name) {
  return [@[ @"mov", @"mp4", @"m4v" ]
      containsObject:name.pathExtension.lowercaseString];
}
static BOOL photo(NSString *name) {
  return
      [@[ @"jpeg", @"jpg", @"png", @"heic", @"heif", @"gif", @"webp", @"avif" ]
          containsObject:name.pathExtension.lowercaseString];
}
static unsigned long long sizeOf(NSURL *url) {
  return [[NSFileManager.defaultManager attributesOfItemAtPath:url.path
                                                         error:nil] fileSize];
}
#import "MirrorImport.h"

static NSURL *jpeg(NSURL *source) {
  CGImageSourceRef input =
      CGImageSourceCreateWithURL((__bridge CFURLRef)source, NULL);
  if (!input)
    return nil;
  NSDictionary *opts = @{
    (id)kCGImageSourceCreateThumbnailFromImageAlways : @YES,
    (id)kCGImageSourceCreateThumbnailWithTransform : @YES,
    (id)kCGImageSourceThumbnailMaxPixelSize : @8192
  };
  CGImageRef image = CGImageSourceCreateThumbnailAtIndex(
      input, 0, (__bridge CFDictionaryRef)opts);
  CFRelease(input);
  if (!image)
    return nil;
  NSURL *url =
      [source.URLByDeletingPathExtension URLByAppendingPathExtension:@"jpg"];
  CGImageDestinationRef output = CGImageDestinationCreateWithURL(
      (__bridge CFURLRef)url, CFSTR("public.jpeg"), 1, NULL);
  BOOL ok = NO;
  if (output) {
    CGImageDestinationAddImage(output, image, NULL);
    ok = CGImageDestinationFinalize(output);
    CFRelease(output);
  }
  CGImageRelease(image);
  return ok ? url : nil;
}

static PHFetchOptions *recentOptions(BOOL photos, NSInteger segment) {
  PHFetchOptions *options = [PHFetchOptions new];
  options.fetchLimit = 48;
  options.sortDescriptors =
      @[ [NSSortDescriptor sortDescriptorWithKey:@"creationDate"
                                       ascending:NO] ];
  options.predicate =
      photos || segment == 2
          ? [NSPredicate predicateWithFormat:@"mediaType == %d",
                                             photos ? PHAssetMediaTypeImage
                                                    : PHAssetMediaTypeVideo]
          : [NSPredicate
                predicateWithFormat:@"mediaType == %d OR mediaType == %d",
                                    PHAssetMediaTypeImage,
                                    PHAssetMediaTypeVideo];
  return options;
}

// Resolve the chat theme once per opening. AppKit takes HSV, the web theme uses
// HSL.
static NSColor *themeColor(NSString *value, NSColor *fallback) {
  double h, s, l;
  if (!value || sscanf(value.UTF8String, "%lf %lf%% %lf%%", &h, &s, &l) != 3 ||
      !(h >= 0 && h <= 360 && s >= 0 && s <= 100 && l >= 0 && l <= 100))
    return fallback;
  l /= 100;
  double brightness = l + s / 100 * MIN(l, 1 - l);
  return [NSColor colorWithHue:h / 360
                    saturation:brightness ? 2 * (1 - l / brightness) : 0
                    brightness:brightness
                         alpha:1];
}
// AppKit routes Continuity Camera service results back to this exact sheet.
@interface MTPhotoServiceButton : NSButton <NSServicesMenuRequestor>
@property(nonatomic, copy) BOOL (^receive)(NSData *);
@end
@implementation MTPhotoServiceButton
- (BOOL)acceptsFirstResponder {
  return YES;
}
- (id)validRequestorForSendType:(NSPasteboardType)sendType
                     returnType:(NSPasteboardType)returnType {
  if (!sendType && returnType && self.receive && !self.hidden &&
      [NSImage.imageTypes containsObject:returnType])
    return self;
  return [super validRequestorForSendType:sendType returnType:returnType];
}
- (BOOL)readSelectionFromPasteboard:(NSPasteboard *)board {
  if (!self.receive || self.hidden)
    return NO;
  NSPasteboardType type = [board availableTypeFromArray:@[
    @"public.jpeg", NSPasteboardTypePNG, @"public.heic", NSPasteboardTypeTIFF
  ]];
  NSData *data = type ? [board dataForType:type] : nil;
  return data.length && data.length <= 64ULL * 1024 * 1024 &&
         self.receive(data);
}
- (void)showService:(id)sender {
  if (!self.window || !NSApp.currentEvent)
    return;
  [self.window makeFirstResponder:self];
  NSMenu *menu = [NSMenu new];
  NSMenuItem *item = [menu addItemWithTitle:self.toolTip
                                     action:nil
                              keyEquivalent:@""];
  item.identifier = NSMenuItemImportFromDeviceIdentifier;
  [NSMenu popUpContextMenu:menu withEvent:NSApp.currentEvent forView:self];
}
@end
@interface MTPickerSurface : NSView
@property(nonatomic) NSColor *fill;
@end
@implementation MTPickerSurface
- (void)drawRect:(NSRect)dirty {
  [self.fill setFill];
  NSRectFill(dirty);
}
@end

// A flipped grid keeps index zero at the top left, even for a partial row.
@interface MTRecentGrid : NSView
@end
@implementation MTRecentGrid
- (BOOL)isFlipped {
  return YES;
}
@end

// Keep native button actions, accessibility and keyboard focus. Draw the
// enabled action in the conversation accent even on an inactive sheet.
@interface MTSendButton : NSButton
@property(nonatomic) NSColor *ink;
@end
@implementation MTSendButton
- (void)drawRect:(NSRect)dirty {
  if (!self.enabled ||
      NSWorkspace.sharedWorkspace.accessibilityDisplayShouldIncreaseContrast) {
    [super drawRect:dirty];
    return;
  }
  NSRect rect = NSInsetRect(self.bounds, 4, 2);
  [[self.bezelColor colorWithAlphaComponent:self.highlighted ? .76 : 1]
      setFill];
  [[NSBezierPath bezierPathWithRoundedRect:rect xRadius:8 yRadius:8] fill];
  NSDictionary *style = @{
    NSFontAttributeName : self.font,
    NSForegroundColorAttributeName : self.ink
  };
  NSSize size = [self.title sizeWithAttributes:style];
  [self.title drawAtPoint:NSMakePoint(NSMidX(rect) - size.width / 2,
                                      NSMidY(rect) - size.height / 2)
           withAttributes:style];
}
@end

@interface MTPhotoTile : NSButton
@property(nonatomic) NSInteger ordinal;
@property(nonatomic) BOOL removable, video, hovering;
@property(nonatomic) NSColor *accent, *ink;
@property(nonatomic) NSString *duration;
@end
@implementation MTPhotoTile
- (void)mouseEntered:(NSEvent *)event {
  self.hovering = YES;
  self.needsDisplay = YES;
}
- (void)mouseExited:(NSEvent *)event {
  self.hovering = NO;
  self.needsDisplay = YES;
}
- (void)drawRect:(NSRect)dirty {
  NSRect rect = NSInsetRect(self.bounds, 2, 2);
  NSBezierPath *shape = [NSBezierPath bezierPathWithRoundedRect:rect
                                                        xRadius:9
                                                        yRadius:9];
  [NSGraphicsContext saveGraphicsState];
  [shape addClip];
  [NSColor.quaternaryLabelColor setFill];
  [shape fill];
  NSSize size = self.image.size;
  if (!self.enabled && self.image) {
    [self.image
        drawInRect:NSMakeRect(NSMidX(rect) - 12, NSMidY(rect) - 10, 24, 20)];
  } else if (size.width > 0 && size.height > 0) {
    CGFloat edge = MIN(size.width, size.height);
    [self.image drawInRect:rect
                  fromRect:NSMakeRect((size.width - edge) / 2,
                                      (size.height - edge) / 2, edge, edge)
                 operation:NSCompositingOperationSourceOver
                  fraction:self.highlighted ? .68 : 1
            respectFlipped:YES
                     hints:nil];
  }
  if (self.duration) {
    NSDictionary *style = @{
      NSFontAttributeName :
          [NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightMedium],
      NSForegroundColorAttributeName : NSColor.whiteColor
    };
    CGFloat width = [self.duration sizeWithAttributes:style].width;
    NSRect chip = NSMakeRect(NSMaxX(rect) - width - 16, NSMaxY(rect) - 24,
                             width + 10, 18);
    [[NSColor.blackColor colorWithAlphaComponent:.64] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:chip xRadius:5 yRadius:5] fill];
    [self.duration drawAtPoint:NSMakePoint(chip.origin.x + 5, chip.origin.y + 2)
                withAttributes:style];
  }
  [NSGraphicsContext restoreGraphicsState];
  if (self.removable) {
    if (self.hovering || self.window.firstResponder == self) {
      [[NSColor.blackColor colorWithAlphaComponent:.35] setFill];
      [shape fill];
      [NSColor.keyboardFocusIndicatorColor setStroke];
      shape.lineWidth = 2;
      [shape stroke];
    }
    [[NSColor.blackColor colorWithAlphaComponent:.78] setFill];
    CGFloat x = NSMaxX(rect) - 6;
    [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x - 8, 0, 16, 16)] fill];
    NSBezierPath *cross = [NSBezierPath bezierPath];
    [cross moveToPoint:NSMakePoint(x - 3, 5)];
    [cross lineToPoint:NSMakePoint(x + 3, 11)];
    [cross moveToPoint:NSMakePoint(x + 3, 5)];
    [cross lineToPoint:NSMakePoint(x - 3, 11)];
    cross.lineWidth = 1.6;
    cross.lineCapStyle = NSLineCapStyleRound;
    [NSColor.whiteColor setStroke];
    [cross stroke];
    if (self.video) {
      [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(3, 20, 15, 15)] fill];
      NSBezierPath *play = [NSBezierPath bezierPath];
      [play moveToPoint:NSMakePoint(9, 24)];
      [play lineToPoint:NSMakePoint(15, 27.5)];
      [play lineToPoint:NSMakePoint(9, 31)];
      [play closePath];
      [NSColor.whiteColor setFill];
      [play fill];
    }
  }
  if (self.ordinal) {
    [self.accent setStroke];
    shape.lineWidth = 3;
    [shape stroke];
    NSRect badge = NSMakeRect(NSMaxX(rect) - 28, NSMinY(rect) + 6, 22, 22);
    NSBezierPath *circle = [NSBezierPath bezierPathWithOvalInRect:badge];
    [self.accent setFill];
    [circle fill];
    [NSColor.whiteColor setStroke];
    circle.lineWidth = 1.5;
    [circle stroke];
    NSString *number = @(self.ordinal).stringValue;
    NSDictionary *style = @{
      NSFontAttributeName : [NSFont systemFontOfSize:12
                                              weight:NSFontWeightSemibold],
      NSForegroundColorAttributeName : self.ink
    };
    NSSize text = [number sizeWithAttributes:style];
    [number drawAtPoint:NSMakePoint(NSMidX(badge) - text.width / 2,
                                    NSMidY(badge) - text.height / 2)
         withAttributes:style];
  }
}
- (void)drawFocusRingMask {
  [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, 2, 2)
                                   xRadius:9
                                   yRadius:9] fill];
}
- (NSRect)focusRingMaskBounds {
  return self.bounds;
}
@end

API_AVAILABLE(macos(10.15))
@interface MTMediaPicker
    : NSObject <NSWindowDelegate, PHPickerViewControllerDelegate>
@property(nonatomic) NSWindow *parent;
@property(nonatomic) NSPanel *sheet;
@property(nonatomic) NSDictionary *labels;
@property(nonatomic) NSString *identifier;
@property(nonatomic) NSURL *root;
@property(nonatomic) BOOL imagesOnly;
@property(nonatomic) NSMenuItem *compatible, *motion;
@property(nonatomic) NSButton *send, *cancelButton, *localButton,
    *libraryButton, *phoneButton;
@property(nonatomic) MTPhotoServiceButton *service;
@property(nonatomic) NSData *devicePhoto;
@property(nonatomic) MTMirrorDrop *drop;
@property(nonatomic) BOOL mirror;
@property(nonatomic) NSTextField *status;
@property(nonatomic) NSSegmentedControl *filter;
@property(nonatomic) NSScrollView *scroll, *strip;
@property(nonatomic) NSMutableArray<NSImage *> *selectedImages;
@property(nonatomic) NSOperationQueue *loader;
@property(nonatomic) NSMutableArray<PHAsset *> *selection;
@property(nonatomic) NSArray<PHAsset *> *assets;
@property(nonatomic) NSUInteger generation;
@property(nonatomic) NSMutableArray *queue;
@property(nonatomic) NSMutableArray *files;
@property(nonatomic) NSProgress *progress;
@property(nonatomic) PHAssetResourceDataRequestID resourceRequest;
@property(nonatomic) AVAssetExportSession *exporter;
@property(nonatomic) unsigned long long bytes;
@property(nonatomic) Reply reply;
@property(nonatomic) void *context;
@end

static MTMediaPicker *active API_AVAILABLE(macos(10.15));
@implementation MTMediaPicker
- (void)retireGrid {
  self.service.receive = nil;
  self.service = nil;
  self.generation++;
  [self.loader cancelAllOperations];
  self.assets = nil;
  self.selection = nil;
  self.selectedImages = nil;
  self.strip = nil;
  self.scroll.documentView = nil;
  self.scroll = nil;
}
- (void)finish:(NSString *)result {
  if (!self.reply)
    return;
  Reply callback = self.reply;
  self.reply = NULL;
  if (self.resourceRequest != PHInvalidAssetResourceDataRequestID) {
    [PHAssetResourceManager.defaultManager
        cancelDataRequest:self.resourceRequest];
    self.resourceRequest = PHInvalidAssetResourceDataRequestID;
  }
  self.drop.received = nil;
  [self.drop.worker cancelAllOperations];
  [self.progress cancel];
  self.progress = nil;
  [self.exporter cancelExport];
  self.exporter = nil;
  self.queue = nil;
  [self retireGrid];
  [NSNotificationCenter.defaultCenter removeObserver:self];
  [self.parent endSheet:self.sheet];
  [self.sheet orderOut:nil];
  void *context = self.context;
  active = nil;
  callback(context, result.UTF8String);
}
- (void)cancel:(id)sender {
  [self finish:@"[]"];
}
- (void)fail {
  [self finish:@"error"];
}
- (BOOL)windowShouldClose:(NSWindow *)sender {
  [self cancel:nil];
  return NO;
}
- (void)phone:(id)sender {
  if (!self.reply || self.selection.count || self.drop)
    return;
  [self retireGrid];
  [self page:490 height:300];
  self.sheet.title = self.labels[@"phone"];
  self.status.stringValue = self.labels[@"mirrorHint"];
  self.drop = [[MTMirrorDrop alloc] initWithFrame:NSMakeRect(16, 56, 458, 190)];
  self.drop.root = self.root;
  self.drop.imagesOnly = self.imagesOnly;
  self.drop.caption.stringValue =
      self.imagesOnly ? self.labels[@"single"] : self.labels[@"title"];
  self.drop.loading = self.labels[@"importing"];
  [self.sheet.contentView addSubview:self.drop];
  self.send = [self button:@"send" action:@selector(sendMirror:)];
  self.send.enabled = NO;
  [self.send setFrameOrigin:NSMakePoint(476 - self.send.frame.size.width, 12)];
  __weak MTMediaPicker *weak = self;
  self.drop.received = ^(NSArray *names) {
    MTMediaPicker *owner = weak;
    if (!owner.reply)
      return;
    if (!names.count) {
      [owner fail];
      return;
    }
    [owner.files addObjectsFromArray:names];
    owner.send.enabled = YES;
    owner.status.stringValue = owner.labels[@"phone"];
  };
  if (!openMirror())
    [self fail];
}
- (void)sendMirror:(id)sender {
  if (self.reply && self.drop && self.files.count && self.send.enabled)
    [self next];
}
- (void)local:(id)sender {
  [self finish:@"null"];
}

- (NSButton *)button:(NSString *)key action:(SEL)action {
  BOOL primary = [key isEqual:@"send"];
  Class buttonClass = primary ? MTSendButton.class : NSButton.class;
  NSButton *button = [buttonClass buttonWithTitle:self.labels[key]
                                           target:self
                                           action:action];
  if (primary) {
    ((MTSendButton *)button).ink =
        themeColor(self.labels[@"ink"], NSColor.whiteColor);
    button.font = [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold];
  }
  [button sizeToFit];
  [self.sheet.contentView addSubview:button];
  return button;
}
- (void)page:(CGFloat)width height:(CGFloat)height {
  self.sheet.contentViewController = nil;
  MTPickerSurface *surface =
      [[MTPickerSurface alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
  surface.fill =
      themeColor(self.labels[@"surface"], NSColor.windowBackgroundColor);
  self.sheet.contentView = surface;
  [self.sheet setContentSize:NSMakeSize(width, height)];
  NSButton *cancel = [self button:@"cancel" action:@selector(cancel:)];
  self.cancelButton = cancel;
  cancel.keyEquivalent = @"\e";
  [cancel setFrameOrigin:NSMakePoint(14, 12)];
  self.status = [NSTextField labelWithString:@""];
  self.status.alignment = NSTextAlignmentCenter;
  self.status.textColor = NSColor.secondaryLabelColor;
  self.status.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
  self.status.frame = NSMakeRect(12, height - 46, width - 24, 22);
  [self.sheet.contentView addSubview:self.status];
}
- (void)show {
  self.sheet = [[NSPanel alloc]
      initWithContentRect:NSMakeRect(0, 0, 460, 130)
                styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
                  backing:NSBackingStoreBuffered
                    defer:NO];
  self.sheet.delegate = self;
  self.sheet.appearance =
      [NSAppearance appearanceNamed:[self.labels[@"appearance"] isEqual:@"dark"]
                                        ? NSAppearanceNameDarkAqua
                                        : NSAppearanceNameAqua];
  self.sheet.title = self.labels[@"title"];
  self.files = [NSMutableArray array];
  self.loader = [NSOperationQueue new];
  self.loader.maxConcurrentOperationCount = 4;
  self.loader.qualityOfService = NSQualityOfServiceUserInitiated;
  [NSNotificationCenter.defaultCenter addObserver:self
                                         selector:@selector(cancel:)
                                             name:NSWindowWillCloseNotification
                                           object:self.parent];
  if (!self.mirror)
    [self showRecents];
  [self.parent beginSheet:self.sheet completionHandler:nil];
  if (self.mirror)
    [self phone:nil];
}
- (void)showRecents {
  CGFloat width = MIN(696, MAX(490, self.parent.frame.size.width - 32));
  CGFloat height = MIN(536, MAX(330, self.parent.frame.size.height - 90));
  [self page:width height:height];
  self.selection = [NSMutableArray array];
  self.selectedImages = [NSMutableArray array];
  self.strip = [NSScrollView new];
  self.strip.drawsBackground = NO;
  self.strip.horizontalScrollElasticity = NSScrollElasticityAllowed;
  [self.sheet.contentView addSubview:self.strip];
  self.status.stringValue = self.labels[@"recent"];
  self.status.textColor = NSColor.labelColor;
  self.status.font = [NSFont systemFontOfSize:16 weight:NSFontWeightSemibold];
  self.status.alignment = NSTextAlignmentLeft;
  self.status.frame = NSMakeRect(20, height - 40, width - 40, 23);
  if (!self.imagesOnly) {
    self.filter = [NSSegmentedControl
        segmentedControlWithLabels:@[
          self.labels[@"all"], self.labels[@"photos"], self.labels[@"videos"]
        ]
                      trackingMode:NSSegmentSwitchTrackingSelectOne
                            target:self
                            action:@selector(reload:)];
    self.filter.selectedSegment = 0;
    [self.filter sizeToFit];
    [self.filter
        setFrameOrigin:NSMakePoint((width - self.filter.frame.size.width) / 2,
                                   height - 42)];
    [self.sheet.contentView addSubview:self.filter];
    self.status.frame = NSMakeRect(20, height - 40,
                                   MAX(0, self.filter.frame.origin.x - 28), 23);
    self.status.lineBreakMode = NSLineBreakByTruncatingTail;
  }
  NSPopUpButton *menu = [[NSPopUpButton alloc]
      initWithFrame:NSMakeRect(width - 60, height - 44, 44, 30)
          pullsDown:YES];
  NSString *options = self.labels[@"options"];
  menu.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
  [(NSPopUpButtonCell *)menu.cell setArrowPosition:NSPopUpArrowAtBottom];
  CGFloat headerEnd = NSMaxX(self.filter.frame);
  if (self.imagesOnly) {
    NSTextField *hint = [NSTextField labelWithString:self.labels[@"single"]];
    hint.textColor = NSColor.secondaryLabelColor;
    hint.font = [NSFont systemFontOfSize:12];
    [hint sizeToFit];
    CGFloat left = (width - hint.frame.size.width) / 2;
    [hint setFrameOrigin:NSMakePoint(left, height - 36)];
    self.status.frame = NSMakeRect(20, height - 40, left - 28, 23);
    [self.sheet.contentView addSubview:hint];
    headerEnd = NSMaxX(hint.frame);
  }
  CGFloat available = width - 24 - headerEnd;
  CGFloat labelWidth =
      ceil([options sizeWithAttributes:@{NSFontAttributeName : menu.font}]
               .width) +
      55;
  BOOL compact = labelWidth > available;
  [menu addItemWithTitle:compact ? @"" : options];
  if (@available(macOS 11, *)) {
    menu.itemArray.firstObject.image =
        [NSImage imageWithSystemSymbolName:@"slider.horizontal.3"
                  accessibilityDescription:options];
  }
  CGFloat menuWidth = compact ? 48 : labelWidth;
  menu.frame = NSMakeRect(width - 14 - menuWidth, height - 44, menuWidth, 30);
  [menu setAccessibilityLabel:self.labels[@"options"]];
  menu.toolTip = self.labels[@"options"];
  menu.bordered = NO;

  self.compatible = [menu.menu addItemWithTitle:self.labels[@"compatible"]
                                         action:@selector(toggle:)
                                  keyEquivalent:@""];
  self.compatible.target = self;
  if (!self.imagesOnly) {
    self.motion = [menu.menu addItemWithTitle:self.labels[@"motion"]
                                       action:@selector(toggle:)
                                keyEquivalent:@""];
    self.motion.target = self;
  }
  [self.sheet.contentView addSubview:menu];
  self.scroll = [[NSScrollView alloc]
      initWithFrame:NSMakeRect(14, 58, width - 28, height - 116)];
  self.scroll.drawsBackground = NO;
  self.scroll.hasVerticalScroller = YES;
  [self.sheet.contentView addSubview:self.scroll];
  self.send = [self button:@"send" action:@selector(sendSelection:)];
  self.send.bezelColor =
      themeColor(self.labels[@"accent"], NSColor.controlAccentColor);
  self.send.keyEquivalent = @"\r";
  self.localButton = [self button:@"local" action:@selector(local:)];
  self.localButton.bordered = NO;
  [self.localButton sizeToFit];
  NSButton *cancel = self.cancelButton;
  [self.localButton setFrameOrigin:NSMakePoint(NSMaxX(cancel.frame) + 8, 17)];
  if (@available(macOS 13, *)) {
    self.libraryButton = [self button:@"library" action:@selector(library:)];
    self.libraryButton.bordered = NO;
    [self.libraryButton sizeToFit];
    [self.libraryButton
        setFrameOrigin:NSMakePoint(NSMaxX(self.localButton.frame) + 14, 17)];
  }
  if (@available(macOS 11, *)) {
    NSButton *phone = [self button:@"phone" action:@selector(phone:)];
    self.phoneButton = phone;
    phone.bordered = NO;
    phone.contentTintColor =
        themeColor(self.labels[@"accent"], NSColor.controlAccentColor);
    phone.font = [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold];
    phone.toolTip = self.labels[@"mirrorHint"];
    phone.image =
        [NSImage imageWithSystemSymbolName:@"iphone.radiowaves.left.and.right"
                  accessibilityDescription:self.labels[@"phone"]]
            ?: [NSImage imageWithSystemSymbolName:@"iphone"
                         accessibilityDescription:self.labels[@"phone"]];
    phone.imagePosition = NSImageLeading;
    [phone sizeToFit];
    [phone
        setFrameOrigin:NSMakePoint(
                           NSMaxX(
                               (self.libraryButton ?: self.localButton).frame) +
                               12,
                           17)];
    if (NSMaxX(phone.frame) + 130 > width) {
      phone.imagePosition = NSImageOnly;
      [phone setFrameSize:NSMakeSize(32, 24)];
    }
    MTPhotoServiceButton *button = [[MTPhotoServiceButton alloc]
        initWithFrame:NSMakeRect(NSMaxX(phone.frame) + 8, 13, 32, 32)];
    button.image = [NSImage imageWithSystemSymbolName:@"camera"
                             accessibilityDescription:self.labels[@"camera"]];
    button.imagePosition = NSImageOnly;
    button.bordered = NO;
    button.toolTip = self.labels[@"camera"];
    button.target = button;
    button.action = @selector(showService:);
    self.service = button;
    __weak MTMediaPicker *weak = self;
    button.receive = ^BOOL(NSData *data) {
      MTMediaPicker *owner = weak;
      if (!owner.reply || !owner.scroll || owner.selection.count)
        return NO;
      NSImage *image = [[NSImage alloc] initWithData:data];
      if (!image)
        return NO;
      owner.devicePhoto = data;
      [owner retireGrid];
      [owner page:440 height:360];
      NSImageView *preview =
          [[NSImageView alloc] initWithFrame:NSMakeRect(18, 62, 404, 280)];
      preview.imageScaling = NSImageScaleProportionallyDown;
      preview.image = image;
      [owner.sheet.contentView addSubview:preview];
      owner.send = [owner button:@"send" action:@selector(confirmDevicePhoto:)];
      [owner.send
          setFrameOrigin:NSMakePoint(422 - owner.send.frame.size.width, 12)];
      owner.send.bezelColor =
          themeColor(owner.labels[@"accent"], NSColor.controlAccentColor);
      return YES;
    };
    [self.sheet.contentView addSubview:button];
  }
  [self updateSelection];
  [self reload:nil];
}
- (void)confirmDevicePhoto:(id)sender {
  if (!self.reply || !self.devicePhoto)
    return;
  NSData *data = self.devicePhoto;
  self.devicePhoto = nil;
  NSURL *url = [self destination:@"capture"];
  [self page:420 height:126];
  self.status.stringValue = self.labels[@"importing"];
  dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
    NSURL *converted = [data writeToURL:url
                                options:NSDataWritingWithoutOverwriting
                                  error:nil]
                           ? jpeg(url)
                           : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
      [self accept:converted original:url];
    });
  });
}
- (NSUInteger)limit {
  return self.imagesOnly ? 1 : (self.motion.state ? 12 : 24);
}
- (void)toggle:(NSMenuItem *)item {
  if (item == self.motion && !item.state && self.selection.count > 12) {
    NSBeep();
    return;
  }
  item.state = item.state ? NSControlStateValueOff : NSControlStateValueOn;
}
- (void)updateSelection {
  NSUInteger count = self.selection.count;
  self.send.title =
      count ? [NSString stringWithFormat:@"%@ (%lu)", self.labels[@"send"],
                                         (unsigned long)count]
            : self.labels[@"send"];
  [self.send sizeToFit];
  [self.send
      setFrameOrigin:NSMakePoint(self.sheet.contentView.bounds.size.width -
                                     self.send.frame.size.width - 14,
                                 12)];
  self.send.enabled = count > 0;
  self.localButton.hidden = self.libraryButton.hidden = count > 0;
  if (@available(macOS 15, *))
    self.phoneButton.hidden = count > 0;
  else
    self.phoneButton.hidden = YES;
  self.service.hidden =
      count > 0 || NSMaxX(self.service.frame) + 4 > NSMinX(self.send.frame);
  self.strip.hidden = !count;
  if (count) {
    CGFloat left = NSMaxX(self.cancelButton.frame) + 10;
    self.strip.frame =
        NSMakeRect(left, 10, NSMinX(self.send.frame) - left - 10, 38);
    MTRecentGrid *row =
        [[MTRecentGrid alloc] initWithFrame:NSMakeRect(0, 0, count * 40, 38)];
    self.strip.documentView = row;
    for (NSUInteger i = 0; i < count; i++) {
      MTPhotoTile *item =
          [[MTPhotoTile alloc] initWithFrame:NSMakeRect(i * 40, 0, 38, 38)];
      item.bordered = NO;
      item.tag = i;
      item.removable = YES;
      [item addTrackingArea:[[NSTrackingArea alloc]
                                initWithRect:NSZeroRect
                                     options:NSTrackingMouseEnteredAndExited |
                                             NSTrackingActiveInKeyWindow |
                                             NSTrackingInVisibleRect
                                       owner:item
                                    userInfo:nil]];
      item.video = self.selection[i].mediaType == PHAssetMediaTypeVideo;
      item.target = self;
      item.action = @selector(removeSelected:);
      item.image = self.selectedImages[i];
      item.toolTip = [NSString
          stringWithFormat:@"%@ · %@ · %lu", self.labels[@"remove"],
                           self.labels[item.video ? @"videos" : @"photos"],
                           (unsigned long)i + 1];
      [item setAccessibilityLabel:item.toolTip];
      item.toolTip = [item.toolTip
          stringByAppendingFormat:@"\n%@", self.labels[@"clearHint"]];
      [item setAccessibilityHelp:self.labels[@"clearHint"]];
      [row addSubview:item];
    }
    [row scrollRectToVisible:row.subviews.lastObject.frame];
  }
  for (MTPhotoTile *tile in [self.scroll.documentView subviews]) {
    if (![tile isKindOfClass:MTPhotoTile.class])
      continue;
    NSUInteger index = [self.selection indexOfObject:self.assets[tile.tag]];
    tile.ordinal = index == NSNotFound ? 0 : index + 1;
    [tile setAccessibilityValue:@(tile.ordinal)];
    tile.needsDisplay = YES;
  }
}
- (void)removeAtIndex:(NSUInteger)index {
  [self.selection removeObjectAtIndex:index];
  [self.selectedImages removeObjectAtIndex:index];
  [self updateSelection];
}
- (void)removeSelected:(MTPhotoTile *)tile {
  if (tile.superview == self.strip.documentView &&
      (NSUInteger)tile.tag < self.selection.count) {
    BOOL focused = self.sheet.firstResponder == tile;
    [self removeAtIndex:tile.tag];
    if (focused) {
      NSView *next =
          self.selection.count
              ? [self.strip.documentView subviews]
                    [MIN((NSUInteger)tile.tag, self.selection.count - 1)]
              : self.localButton;
      [next scrollRectToVisible:next.bounds];
      [self.sheet makeFirstResponder:next];
    }
  }
}
- (void)selectTile:(MTPhotoTile *)tile {
  if (tile.superview != self.scroll.documentView || !tile.enabled ||
      !tile.image)
    return;
  PHAsset *asset = self.assets[tile.tag];
  NSUInteger index = [self.selection indexOfObject:asset];
  if (index != NSNotFound) {
    [self removeAtIndex:index];
    return;
  }
  if (self.imagesOnly) {
    [self.selection removeAllObjects];
    [self.selectedImages removeAllObjects];
  }
  if (self.selection.count >= self.limit) {
    NSBeep();
    return;
  }
  [self.selection addObject:asset];
  [self.selectedImages addObject:tile.image];
  [self updateSelection];
}
- (void)message:(NSString *)key {
  NSTextField *label = [NSTextField wrappingLabelWithString:self.labels[key]];
  label.textColor = NSColor.secondaryLabelColor;
  label.alignment = NSTextAlignmentCenter;
  NSSize size = self.scroll.contentSize;
  label.frame = NSMakeRect(20, size.height / 2 - 24, size.width - 40, 48);
  [self.scroll.documentView addSubview:label];
}
- (NSUInteger)resetGrid {
  NSUInteger generation = ++self.generation;
  [self.loader cancelAllOperations];
  self.scroll.documentView = [[MTRecentGrid alloc]
      initWithFrame:(NSRect){NSZeroPoint, self.scroll.contentSize}];
  return generation;
}
- (void)reload:(id)sender {
  NSUInteger generation = [self resetGrid];
  NSInteger segment = self.filter.selectedSegment;
  BOOL photos = self.imagesOnly || segment == 1;
  __weak MTMediaPicker *weak = self;
  void (^load)(PHAuthorizationStatus) = ^(PHAuthorizationStatus status) {
    MTMediaPicker *owner = weak;
    if (!owner.reply || generation != owner.generation)
      return;
    if (status != PHAuthorizationStatusAuthorized &&
        status != PHAuthorizationStatusLimited) {
      owner.filter.enabled = NO;
      [owner message:@"restricted"];
      return;
    }
    [owner message:@"loading"];
    [owner.loader addOperationWithBlock:^{
      PHFetchOptions *options = recentOptions(photos, segment);
      PHFetchResult *result = [PHAsset fetchAssetsWithOptions:options];
      NSArray *assets = [result
          objectsAtIndexes:[NSIndexSet
                               indexSetWithIndexesInRange:NSMakeRange(
                                                              0,
                                                              result.count)]];
      dispatch_async(dispatch_get_main_queue(), ^{
        MTMediaPicker *picker = weak;
        if (picker.reply && generation == picker.generation)
          [picker render:assets];
      });
    }];
  };
  if (@available(macOS 11, *)) {
    PHAuthorizationStatus status = [PHPhotoLibrary
        authorizationStatusForAccessLevel:PHAccessLevelReadWrite];
    if (status == PHAuthorizationStatusNotDetermined) {
      [self message:@"loading"];
      self.filter.enabled = NO;
      [PHPhotoLibrary
          requestAuthorizationForAccessLevel:PHAccessLevelReadWrite
                                     handler:^(PHAuthorizationStatus granted) {
                                       dispatch_async(
                                           dispatch_get_main_queue(), ^{
                                             if (generation != weak.generation)
                                               return;
                                             weak.filter.enabled = YES;
                                             [weak.scroll.documentView
                                                 setSubviews:@[]];
                                             load(granted);
                                           });
                                     }];
    } else
      load(status);
  }
}
- (void)applyThumbnail:(NSImage *)image
                  tile:(MTPhotoTile *)target
            generation:(NSUInteger)generation {
  if (!target || generation != self.generation ||
      target.superview != self.scroll.documentView)
    return;
  if (image) {
    target.image = image;
    target.enabled = YES;
    if (target.window.isVisible &&
        NSIntersectsRect(target.visibleRect, target.bounds) &&
        !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
      target.alphaValue = 0.6;
      [NSAnimationContext
          runAnimationGroup:^(NSAnimationContext *context) {
            context.duration = 0.14;
            target.animator.alphaValue = 1;
          }
          completionHandler:nil];
    }
  } else {
    target.enabled = NO;
    target.toolTip = self.labels[@"cloud"];
    if (@available(macOS 11, *))
      target.image = [NSImage imageWithSystemSymbolName:@"icloud.and.arrow.down"
                               accessibilityDescription:target.toolTip];
  }
  target.needsDisplay = YES;
}
- (void)render:(NSArray<PHAsset *> *)assets {
  self.assets = assets;
  CGFloat width = self.scroll.contentSize.width;
  NSInteger columns = width >= 620 ? 6 : 5;
  CGFloat step = floor(width / columns);
  NSInteger rows = (assets.count + columns - 1) / columns;
  MTRecentGrid *grid = [[MTRecentGrid alloc]
      initWithFrame:NSMakeRect(
                        0, 0, width,
                        MAX(rows * step, self.scroll.contentSize.height))];
  self.scroll.documentView = grid;
  [grid scrollPoint:NSZeroPoint];
  if (!assets.count) {
    [self message:@"empty"];
    return;
  }
  NSUInteger generation = self.generation;
  [assets enumerateObjectsUsingBlock:^(PHAsset *asset, NSUInteger index,
                                       BOOL *stop) {
    (void)stop;
    MTPhotoTile *tile = [[MTPhotoTile alloc]
        initWithFrame:NSMakeRect(index % columns * step, index / columns * step,
                                 step, step)];
    tile.tag = index;
    tile.accent =
        themeColor(self.labels[@"accent"], NSColor.controlAccentColor);
    tile.ink = themeColor(self.labels[@"ink"], NSColor.whiteColor);
    tile.bordered = NO;
    tile.enabled = NO;
    tile.title = @"";
    tile.target = self;
    tile.action = @selector(selectTile:);
    BOOL video = asset.mediaType == PHAssetMediaTypeVideo;
    NSString *date =
        asset.creationDate
            ? [NSDateFormatter
                  localizedStringFromDate:asset.creationDate
                                dateStyle:NSDateFormatterMediumStyle
                                timeStyle:NSDateFormatterShortStyle]
            : @"";
    tile.toolTip = date;
    [tile setAccessibilityLabel:
              [NSString
                  stringWithFormat:@"%@ %@",
                                   self.labels[video ? @"videos" : @"photos"],
                                   date]];
    if (video) {
      NSInteger seconds = lround(asset.duration);
      tile.duration =
          [NSString stringWithFormat:@"▶ %ld:%02ld", (long)(seconds / 60),
                                     (long)(seconds % 60)];
    }
    [grid addSubview:tile];
    __weak MTPhotoTile *weakTile = tile;
    __weak MTMediaPicker *weak = self;
    [self.loader addOperationWithBlock:^{
      PHImageRequestOptions *options = [PHImageRequestOptions new];
      options.synchronous = YES;
      options.networkAccessAllowed = NO;
      options.resizeMode = PHImageRequestOptionsResizeModeExact;
      [PHImageManager.defaultManager
          requestImageForAsset:asset
                    targetSize:CGSizeMake(256, 256)
                   contentMode:PHImageContentModeAspectFill
                       options:options
                 resultHandler:^(NSImage *image, NSDictionary *info) {
                   (void)info;
                   dispatch_async(dispatch_get_main_queue(), ^{
                     [weak applyThumbnail:image
                                     tile:weakTile
                               generation:generation];
                   });
                 }];
    }];
  }];
  [self updateSelection];
}
- (void)sendSelection:(id)sender {
  if (!self.selection.count || !self.reply)
    return;
  self.queue = [NSMutableArray array];
  for (PHAsset *asset in self.selection) {
    BOOL video = asset.mediaType == PHAssetMediaTypeVideo;
    PHAssetResource *still = nil, *clip = nil;
    for (PHAssetResource *r in [PHAssetResource assetResourcesForAsset:asset]) {
      if (r.type == (video ? PHAssetResourceTypeFullSizeVideo
                           : PHAssetResourceTypeFullSizePhoto) ||
          (!still && r.type == (video ? PHAssetResourceTypeVideo
                                      : PHAssetResourceTypePhoto)))
        still = r;
      if (r.type == PHAssetResourceTypeFullSizePairedVideo ||
          (!clip && r.type == PHAssetResourceTypePairedVideo))
        clip = r;
    }
    if (!still) {
      [self fail];
      return;
    }
    [self.queue addObject:still];
    if (self.motion.state && clip)
      [self.queue addObject:clip];
  }
  [self beginImport];
}
- (void)library:(id)sender {
  if (@available(macOS 13, *)) {
    [self retireGrid];
    PHPickerConfiguration *config = [PHPickerConfiguration new];
    config.filter =
        self.imagesOnly
            ? PHPickerFilter.imagesFilter
            : [PHPickerFilter anyFilterMatchingSubfilters:@[
                PHPickerFilter.imagesFilter, PHPickerFilter.videosFilter
              ]];
    config.selectionLimit = self.imagesOnly ? 1 : (self.motion.state ? 12 : 24);
    config.selection = PHPickerConfigurationSelectionOrdered;
    config.preferredAssetRepresentationMode =
        self.compatible.state
            ? PHPickerConfigurationAssetRepresentationModeCompatible
            : PHPickerConfigurationAssetRepresentationModeCurrent;
    PHPickerViewController *picker =
        [[PHPickerViewController alloc] initWithConfiguration:config];
    picker.delegate = self;
    self.sheet.contentViewController = picker;
    [self.sheet setContentSize:NSMakeSize(680, 480)];
  }
}
- (void)picker:(PHPickerViewController *)picker
    didFinishPicking:(NSArray<PHPickerResult *> *)results
    API_AVAILABLE(macos(13)) {
  if (!self.reply)
    return;
  picker.delegate = nil;
  if (!results.count) {
    [self cancel:nil];
    return;
  }
  self.queue = [NSMutableArray array];
  for (PHPickerResult *result in results)
    [self.queue addObject:result.itemProvider];
  // The Photos picker labels its action Add. Confirm the send explicitly.
  [self page:460 height:140];
  self.status.stringValue =
      [NSString stringWithFormat:@"%@   ·   %lu", self.labels[@"library"],
                                 (unsigned long)self.queue.count];
  self.send = [self button:@"send" action:@selector(confirmLibrary:)];
  [self.send setFrameOrigin:NSMakePoint(444 - self.send.frame.size.width, 12)];
  self.send.bezelColor =
      themeColor(self.labels[@"accent"], NSColor.controlAccentColor);
  self.send.keyEquivalent = @"\r";
}
- (void)confirmLibrary:(id)sender {
  [self beginImport];
}
- (void)beginImport {
  if (!self.reply)
    return;
  if (self.queue.count > 24) {
    [self fail];
    return;
  }
  [self page:460 height:140];
  self.status.stringValue = self.labels[@"importing"];
  [self retireGrid];
  NSProgressIndicator *spinner =
      [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(220, 62, 20, 20)];
  spinner.style = NSProgressIndicatorStyleSpinning;
  spinner.controlSize = NSControlSizeSmall;
  [self.sheet.contentView addSubview:spinner];
  [spinner startAnimation:nil];
  [self next];
}
- (NSURL *)destination:(NSString *)ext {
  return [self.root
      URLByAppendingPathComponent:[NSString
                                      stringWithFormat:@"IMG_%@.%@",
                                                       NSUUID.UUID.UUIDString,
                                                       ext]];
}
- (void)next {
  if (!self.reply)
    return;
  if (!self.queue.count) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:self.files
                                                   options:0
                                                     error:nil];
    [self finish:[[NSString alloc] initWithData:data
                                       encoding:NSUTF8StringEncoding]];
    return;
  }
  self.status.stringValue = [NSString
      stringWithFormat:@"%@  %lu / %lu", self.labels[@"importing"],
                       (unsigned long)self.files.count + 1,
                       (unsigned long)(self.files.count + self.queue.count)];
  id item = self.queue.firstObject;
  [self.queue removeObjectAtIndex:0];
  if ([item isKindOfClass:PHAssetResource.class]) {
    PHAssetResource *resource = item;
    NSURL *url = [self
        destination:resource.originalFilename.pathExtension.lowercaseString];
    PHAssetResourceRequestOptions *options =
        [PHAssetResourceRequestOptions new];
    options.networkAccessAllowed = YES;
    if (!photo(url.lastPathComponent) &&
        (self.imagesOnly || !movie(url.lastPathComponent))) {
      [self fail];
      return;
    }
    // PhotoKit serializes the data and completion callbacks. Never enqueue a
    // whole movie on the main queue or let an over-budget cloud item fill disk.
    __block unsigned long long remaining = budget - self.bytes;
    __block BOOL failed = NO;
    NSOutputStream *stream = [NSOutputStream outputStreamWithURL:url append:NO];
    self.resourceRequest = [PHAssetResourceManager.defaultManager
        requestDataForAssetResource:resource
        options:options
        dataReceivedHandler:^(NSData *data) {
          if (failed)
            return;
          if (stream.streamStatus == NSStreamStatusNotOpen)
            [stream open];
          NSUInteger offset = 0;
          while (offset < data.length) {
            NSUInteger length = data.length - offset;
            NSInteger written =
                length > remaining
                    ? -1
                    : [stream write:(const uint8_t *)data.bytes + offset
                          maxLength:length];
            if (written <= 0) {
              failed = YES;
              dispatch_async(dispatch_get_main_queue(), ^{
                [self fail];
              });
              return;
            }
            remaining -= written;
            offset += written;
          }
        }
        completionHandler:^(NSError *error) {
          [stream close];
          dispatch_async(dispatch_get_main_queue(), ^{
            self.resourceRequest = PHInvalidAssetResourceDataRequestID;
            [self imported:error || failed ? nil : url];
          });
        }];
    return;
  }
  NSItemProvider *provider = item;
  if (self.motion.state && [provider canLoadObjectOfClass:PHLivePhoto.class]) {
    self.progress = [provider
        loadObjectOfClass:PHLivePhoto.class
        completionHandler:^(id<NSItemProviderReading> object, NSError *error) {
          dispatch_async(dispatch_get_main_queue(), ^{
            if (!self.reply)
              return;
            if (error || !object) {
              [self fail];
              return;
            }
            PHAssetResource *still = nil, *video = nil;
            for (PHAssetResource *r in [PHAssetResource
                     assetResourcesForLivePhoto:(PHLivePhoto *)object]) {
              if (r.type == PHAssetResourceTypePhoto)
                still = r;
              if (r.type == PHAssetResourceTypePairedVideo)
                video = r;
            }
            if (!still || !video) {
              [self fail];
              return;
            }
            [self.queue insertObject:video atIndex:0];
            [self.queue insertObject:still atIndex:0];
            [self next];
          });
        }];
    return;
  }
  NSString *type = [provider hasItemConformingToTypeIdentifier:@"public.image"]
                       ? @"public.image"
                       : @"public.movie";
  unsigned long long remaining = budget - self.bytes;
  self.progress = [provider
      loadFileRepresentationForTypeIdentifier:type
                            completionHandler:^(NSURL *url, NSError *error) {
                              NSURL *dest = nil;
                              if (url && !error &&
                                  (photo(url.lastPathComponent) ||
                                   movie(url.lastPathComponent)) &&
                                  sizeOf(url) <= remaining) {
                                dest = [self destination:url.pathExtension
                                                             .lowercaseString];
                                if (![NSFileManager.defaultManager
                                        copyItemAtURL:url
                                                toURL:dest
                                                error:nil])
                                  dest = nil;
                              }
                              dispatch_async(dispatch_get_main_queue(), ^{
                                [self imported:dest];
                              });
                            }];
}
- (void)imported:(NSURL *)url {
  if (!self.reply)
    return;
  self.progress = nil;
  if (!url || !sizeOf(url) || sizeOf(url) > budget - self.bytes) {
    [self fail];
    return;
  }
  if (self.compatible.state &&
      [@[ @"heif", @"heic" ]
          containsObject:url.pathExtension.lowercaseString]) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
      NSURL *converted = jpeg(url);
      dispatch_async(dispatch_get_main_queue(), ^{
        [self accept:converted original:url];
      });
    });
  } else if (self.compatible.state && movie(url.lastPathComponent)) {
    NSURL *output = [self destination:@"mp4"];
    AVAssetExportSession *exporter = [[AVAssetExportSession alloc]
        initWithAsset:[AVURLAsset URLAssetWithURL:url options:nil]
           presetName:AVAssetExportPresetHighestQuality];
    if (!exporter) {
      [self fail];
      return;
    }
    self.exporter = exporter;
    exporter.outputURL = output;
    exporter.outputFileType = AVFileTypeMPEG4;
    exporter.fileLengthLimit = budget - self.bytes;
    [exporter exportAsynchronouslyWithCompletionHandler:^{
      dispatch_async(dispatch_get_main_queue(), ^{
        self.exporter = nil;
        [self accept:exporter.status == AVAssetExportSessionStatusCompleted
                         ? output
                         : nil
            original:url];
      });
    }];
  } else
    [self accept:url original:url];
}
- (void)accept:(NSURL *)url original:(NSURL *)original {
  if (!self.reply)
    return;
  if (!url || !sizeOf(url) || sizeOf(url) > budget - self.bytes) {
    [self fail];
    return;
  }
  if (url != original && ![NSFileManager.defaultManager removeItemAtURL:original
                                                                  error:nil]) {
    [self fail];
    return;
  }
  self.bytes += sizeOf(url);
  [self.files addObject:url.lastPathComponent];
  [self next];
}

@end

#import "ContinuityCapture.h"

void mesh_pick_media(void *window, const char *options, void *context,
                     Reply reply) {
  if (@available(macOS 11, *)) {
    NSWindow *parent = (__bridge NSWindow *)window;
    if (active || !parent || parent.attachedSheet) {
      reply(context, "error");
      return;
    }
    NSDictionary *config = [NSJSONSerialization
        JSONObjectWithData:[@(options) dataUsingEncoding:NSUTF8StringEncoding]
                   options:0
                     error:nil];
    NSString *source = config[@"source"];
    NSDictionary *labels = config[@"labels"];
    BOOL capture = [source isEqual:@"iphone"];
    NSArray *keys = capture ? @[@"shutter",@"retake",@"record",@"stop",@"starting",@"preparing",@"mic",@"micDenied",@"missing",@"denied",@"videoHint",@"tooLarge",@"captureFailed",@"recordFailed",@"title",@"cancel",@"send"] : @[
           @"mirrorHint",
           @"phone",      @"camera",     @"clearHint", @"single",  @"remove",  @"title",
           @"compatible", @"motion",    @"recent",  @"options", @"loading",
           @"restricted", @"empty",     @"cloud",   @"all",     @"photos",
           @"videos",     @"importing", @"library", @"local",   @"cancel",
           @"send"
         ];
    for (NSString *key in keys)
      if (!labels[key]) {
        active = nil;
        reply(context, "error");
        return;
      }
    if (capture) {
      if (@available(macOS 13, *))
        active = [MTContinuityCapture new];
      else {
        reply(context, "error");
        return;
      }
    } else
      active = [MTMediaPicker new];
    active.mirror = [source isEqual:@"mirror"];
    active.labels = labels;
    active.imagesOnly = [config[@"imagesOnly"] boolValue];
    active.identifier = config[@"id"];
    active.root = [NSURL fileURLWithPath:config[@"root"] isDirectory:YES];
    active.parent = parent;
    active.context = context;
    active.reply = reply;
    [active show];
  } else
    reply(context, "null");
}
void mesh_cancel_media(const char *identifier) {
  if (@available(macOS 10.15, *)) {
    if ([active.identifier isEqual:@(identifier)])
      [active cancel:nil];
  }
}

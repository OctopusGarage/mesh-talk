// AppKit owns one user-initiated sheet. No device browser exists outside the
// USB choice.
#import <AVFoundation/AVFoundation.h>
#import <Cocoa/Cocoa.h>
#import <ImageCaptureCore/ImageCaptureCore.h>
#import <ImageIO/ImageIO.h>
#import <Photos/Photos.h>
#import <PhotosUI/PhotosUI.h>

typedef void (*Reply)(void *, const char *);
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

API_AVAILABLE(macos(10.15))
@interface MTMediaPicker
    : NSObject <ICDeviceBrowserDelegate, ICCameraDeviceDelegate,
                NSTableViewDataSource, NSTableViewDelegate, NSWindowDelegate,
                PHPickerViewControllerDelegate>
@property(nonatomic) NSWindow *parent;
@property(nonatomic) NSPanel *sheet;
@property(nonatomic) NSDictionary *labels;
@property(nonatomic) NSString *identifier;
@property(nonatomic) NSURL *root;
@property(nonatomic) BOOL imagesOnly, catalogReady;
@property(nonatomic) NSButton *compatible, *motion, *send;
@property(nonatomic) NSTextField *status;
@property(nonatomic) ICDeviceBrowser *browser;
@property(nonatomic) ICCameraDevice *phone;
@property(nonatomic) NSTableView *table;
@property(nonatomic) NSSegmentedControl *filter;
@property(nonatomic) NSImageView *preview;
@property(nonatomic) NSArray<ICCameraFile *> *items;
@property(nonatomic) NSCache *thumbs;
@property(nonatomic) NSMutableSet *pending;
@property(nonatomic) NSMutableArray *queue;
@property(nonatomic) NSMutableArray *files;
@property(nonatomic) NSProgress *progress;
@property(nonatomic) AVAssetExportSession *exporter;
@property(nonatomic) unsigned long long bytes;
@property(nonatomic) Reply reply;
@property(nonatomic) void *context;
@end

static MTMediaPicker *active API_AVAILABLE(macos(10.15));

@implementation MTMediaPicker
- (NSButton *)button:(NSString *)key action:(SEL)action frame:(NSRect)frame {
  NSButton *b = [NSButton buttonWithTitle:self.labels[key] ?: key
                                   target:self
                                   action:action];
  b.frame = frame;
  [self.sheet.contentView addSubview:b];
  return b;
}
- (void)finish:(NSString *)result {
  if (!self.reply)
    return;
  Reply callback = self.reply;
  self.reply = NULL;
  [self.progress cancel];
  self.progress = nil;
  [self.exporter cancelExport];
  self.exporter = nil;
  self.queue = nil;
  self.items = nil;
  [self.thumbs removeAllObjects];
  [NSNotificationCenter.defaultCenter removeObserver:self];
  self.browser.delegate = nil;
  self.phone.delegate = nil;
  [self.phone requestCloseSession];
  [self.browser stop];
  self.table.delegate = nil;
  self.table.dataSource = nil;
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
- (void)local:(id)sender {
  [self finish:@"null"];
}
- (void)page:(CGFloat)width height:(CGFloat)height {
  self.sheet.contentViewController = nil;
  self.sheet.contentView =
      [[NSView alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
  [self.sheet setContentSize:NSMakeSize(width, height)];
  NSButton *cancel = [self button:@"cancel"
                           action:@selector(cancel:)
                            frame:NSMakeRect(12, 12, 125, 34)];
  cancel.keyEquivalent = @"\e";
  self.status = [NSTextField wrappingLabelWithString:@""];
  self.status.frame = NSMakeRect(20, height - 62, width - 40, 48);
  [self.sheet.contentView addSubview:self.status];
}
- (void)show {
  self.sheet = [[NSPanel alloc]
      initWithContentRect:NSMakeRect(0, 0, 460, 300)
                styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
                  backing:NSBackingStoreBuffered
                    defer:NO];
  self.sheet.delegate = self;
  self.sheet.title = self.labels[@"title"];
  self.files = [NSMutableArray array];
  [self page:460 height:300];
  [self button:@"library"
        action:@selector(library:)
         frame:NSMakeRect(30, 240, 400, 38)]
      .enabled = [self hasLibrary];
  [self button:@"phone"
        action:@selector(usb:)
         frame:NSMakeRect(30, 195, 400, 38)];
  [self button:@"local"
        action:@selector(local:)
         frame:NSMakeRect(30, 150, 400, 38)];
  self.compatible = [NSButton checkboxWithTitle:self.labels[@"compatible"]
                                         target:nil
                                         action:nil];
  self.compatible.frame = NSMakeRect(40, 105, 395, 30);
  [self.sheet.contentView addSubview:self.compatible];
  self.motion = [NSButton checkboxWithTitle:self.labels[@"motion"]
                                     target:nil
                                     action:nil];
  self.motion.frame = NSMakeRect(40, 72, 395, 30);
  if (!self.imagesOnly)
    [self.sheet.contentView addSubview:self.motion];
  [NSNotificationCenter.defaultCenter addObserver:self
                                         selector:@selector(cancel:)
                                             name:NSWindowWillCloseNotification
                                           object:self.parent];
  [self.parent beginSheet:self.sheet completionHandler:nil];
}
- (BOOL)hasLibrary {
  if (@available(macOS 13, *))
    return YES;
  return NO;
}
- (void)library:(id)sender {
  if (@available(macOS 13, *)) {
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
  [self button:@"send"
        action:@selector(confirmLibrary:)
         frame:NSMakeRect(295, 12, 150, 34)];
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
  [self.thumbs removeAllObjects];
  self.items = nil;
  self.preview.image = nil;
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
  id item = self.queue.firstObject;
  [self.queue removeObjectAtIndex:0];
  if ([item isKindOfClass:ICCameraFile.class]) {
    ICCameraFile *file = item;
    if (file.fileSize <= 0 ||
        (unsigned long long)file.fileSize > budget - self.bytes) {
      [self fail];
      return;
    }
    NSURL *url = [self destination:file.name.pathExtension.lowercaseString];
    self.progress =
        [file requestDownloadWithOptions:@{
          ICDownloadsDirectoryURL : self.root,
          ICSaveAsFilename : url.lastPathComponent,
          ICDeleteAfterSuccessfulDownload : @NO,
          ICOverwrite : @NO,
          ICDownloadSidecarFiles : @NO
        }
                              completion:^(NSString *name, NSError *error) {
                                (void)name;
                                dispatch_async(dispatch_get_main_queue(), ^{
                                  [self imported:error ? nil : url];
                                });
                              }];
    return;
  }
  if ([item isKindOfClass:PHAssetResource.class]) {
    PHAssetResource *resource = item;
    NSURL *url = [self
        destination:resource.originalFilename.pathExtension.lowercaseString];
    PHAssetResourceRequestOptions *options =
        [PHAssetResourceRequestOptions new];
    options.networkAccessAllowed = YES;
    [PHAssetResourceManager.defaultManager
        writeDataForAssetResource:resource
                           toFile:url
                          options:options
                completionHandler:^(NSError *error) {
                  dispatch_async(dispatch_get_main_queue(), ^{
                    [self imported:error ? nil : url];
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

// Only the visible rows and the current preview request thumbnails.
- (void)usb:(id)sender {
  [self page:680 height:460];
  self.status.stringValue = self.labels[@"connect"];
  self.filter = [NSSegmentedControl
      segmentedControlWithLabels:@[
        self.labels[@"all"], self.labels[@"photos"], self.labels[@"videos"]
      ]
                    trackingMode:NSSegmentSwitchTrackingSelectOne
                          target:self
                          action:@selector(reload:)];
  self.filter.frame = NSMakeRect(16, 360, 360, 32);
  self.filter.selectedSegment = self.imagesOnly ? 1 : 0;
  self.filter.enabled = !self.imagesOnly;
  [self.sheet.contentView addSubview:self.filter];
  NSScrollView *scroll =
      [[NSScrollView alloc] initWithFrame:NSMakeRect(20, 60, 364, 294)];
  scroll.hasVerticalScroller = YES;
  self.table = [[NSTableView alloc] initWithFrame:scroll.bounds];
  NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"file"];
  column.width = 340;
  [self.table addTableColumn:column];
  self.table.headerView = nil;
  self.table.allowsMultipleSelection = !self.imagesOnly;
  self.table.rowHeight = 58;
  self.table.dataSource = self;
  self.table.delegate = self;
  scroll.documentView = self.table;
  [self.sheet.contentView addSubview:scroll];
  self.preview =
      [[NSImageView alloc] initWithFrame:NSMakeRect(395, 60, 265, 294)];
  self.preview.imageScaling = NSImageScaleProportionallyUpOrDown;
  [self.sheet.contentView addSubview:self.preview];
  self.send = [self button:@"send"
                    action:@selector(sendSelection:)
                     frame:NSMakeRect(515, 12, 150, 34)];
  self.send.enabled = NO;
  self.thumbs = [NSCache new];
  self.thumbs.countLimit = 48;
  self.pending = [NSMutableSet set];
  self.browser = [ICDeviceBrowser new];
  self.browser.delegate = self;
  self.browser.browsedDeviceTypeMask =
      (ICDeviceTypeMask)(ICDeviceTypeMaskCamera |
                         (NSUInteger)ICDeviceLocationTypeMaskLocal);
  [self.browser start];
}
- (void)deviceBrowser:(ICDeviceBrowser *)browser
         didAddDevice:(ICDevice *)device
           moreComing:(BOOL)more {
  if (!self.reply || self.phone ||
      ![device isKindOfClass:ICCameraDevice.class] ||
      ![device.productKind isEqual:@"iPhone"] ||
      ![device.transportType isEqual:ICTransportTypeUSB])
    return;
  self.phone = (ICCameraDevice *)device;
  self.phone.delegate = self;
  [self.phone requestOpenSession];
}
- (void)deviceBrowser:(ICDeviceBrowser *)browser
      didRemoveDevice:(ICDevice *)device
            moreGoing:(BOOL)more {
  [self didRemoveDevice:device];
}
- (void)didRemoveDevice:(ICDevice *)device {
  if (device == self.phone)
    [self fail];
}
- (void)device:(ICDevice *)device didOpenSessionWithError:(NSError *)error {
  if (error)
    [self fail];
}
- (void)device:(ICDevice *)device didCloseSessionWithError:(NSError *)error {
  if (device == self.phone)
    [self fail];
}
- (void)deviceDidBecomeReadyWithCompleteContentCatalog:
    (ICCameraDevice *)device {
  self.catalogReady = YES;
  [self reload:nil];
}
- (void)cameraDeviceDidRemoveAccessRestriction:(ICDevice *)device {
  [self reload:nil];
}
- (void)cameraDeviceDidEnableAccessRestriction:(ICDevice *)device {
  if (self.queue || self.items.count)
    [self fail];
  else
    self.status.stringValue = self.labels[@"connect"];
}
- (void)cameraDevice:(ICCameraDevice *)camera didAddItems:(NSArray *)items {
  if (self.items)
    [self reload:nil];
}
- (void)cameraDevice:(ICCameraDevice *)camera didRemoveItems:(NSArray *)items {
  if (self.items)
    [self reload:nil];
}
- (void)cameraDevice:(ICCameraDevice *)camera didRenameItems:(NSArray *)items {
  [self reload:nil];
}
- (void)cameraDeviceDidChangeCapability:(ICCameraDevice *)camera {
}
- (void)cameraDevice:(ICCameraDevice *)camera
    didReceivePTPEvent:(NSData *)event {
}
- (void)cameraDevice:(ICCameraDevice *)camera
    didReceiveThumbnail:(CGImageRef)thumb
                forItem:(ICCameraItem *)item
                  error:(NSError *)error {
}
- (void)cameraDevice:(ICCameraDevice *)camera
    didReceiveMetadata:(NSDictionary *)data
               forItem:(ICCameraItem *)item
                 error:(NSError *)error {
}

- (void)reload:(id)sender {
  if (!self.reply || self.queue || !self.phone)
    return;
  [self.thumbs removeAllObjects];
  if (!self.catalogReady || self.phone.accessRestrictedAppleDevice) {
    self.status.stringValue = self.labels[@"connect"];
    return;
  }
  NSInteger filter = self.filter.selectedSegment;
  NSMutableArray *files = [NSMutableArray array];
  for (ICCameraItem *file in self.phone.mediaFiles) {
    if (![file isKindOfClass:ICCameraFile.class])
      continue;
    if ((filter != 2 && photo(file.name)) ||
        (!self.imagesOnly && filter != 1 && movie(file.name)))
      [files addObject:file];
  }
  [files sortUsingDescriptors:@[ [NSSortDescriptor
                                  sortDescriptorWithKey:@"creationDate"
                                              ascending:NO] ]];
  [self.table deselectAll:nil];
  self.items = files;
  self.status.stringValue =
      [NSString stringWithFormat:@"%@   ·   %lu", self.phone.name ?: @"iPhone",
                                 (unsigned long)files.count];
  [self.table reloadData];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)table {
  return self.items.count;
}
- (void)thumbnail:(ICCameraFile *)file view:(NSImageView *)view {
  NSValue *key = [NSValue valueWithNonretainedObject:file];
  NSImage *cached = [self.thumbs objectForKey:key];
  view.image = cached;
  if (cached || [self.pending containsObject:key] || self.pending.count >= 6)
    return;
  [self.pending addObject:key];
  __weak MTMediaPicker *weakSelf = self;
  [file
      requestThumbnailDataWithOptions:@{
        ICImageSourceThumbnailMaxPixelSize : @512
      }
                           completion:^(NSData *data, NSError *error) {
                             dispatch_async(dispatch_get_main_queue(), ^{
                               MTMediaPicker *picker = weakSelf;
                               if (!picker.reply || picker.queue)
                                 return;
                               [picker.pending removeObject:key];
                               NSImage *image =
                                   !error && data.length &&
                                           data.length <= 2 * 1024 * 1024
                                       ? [[NSImage alloc] initWithData:data]
                                       : nil;
                               [picker.thumbs
                                   setObject:
                                       image
                                           ?: [NSImage
                                                  imageNamed:NSImageNameCaution]
                                      forKey:key];
                               NSRange rows = [picker.table
                                   rowsInRect:picker.table.visibleRect];
                               for (NSUInteger i = rows.location;
                                    i < NSMaxRange(rows) &&
                                    i < picker.items.count;
                                    i++) {
                                 NSTableCellView *cell =
                                     [picker.table viewAtColumn:0
                                                            row:i
                                                makeIfNecessary:NO];
                                 if (cell)
                                   [picker thumbnail:picker.items[i]
                                                view:cell.imageView];
                               }
                               [picker updateSelection];
                             });
                           }];
}
- (NSView *)tableView:(NSTableView *)table
    viewForTableColumn:(NSTableColumn *)column
                   row:(NSInteger)row {
  ICCameraFile *file = self.items[row];
  NSTableCellView *cell =
      [[NSTableCellView alloc] initWithFrame:NSMakeRect(0, 0, 340, 58)];
  NSImageView *image =
      [[NSImageView alloc] initWithFrame:NSMakeRect(3, 3, 65, 52)];
  [cell addSubview:image];
  cell.imageView = image;
  [self thumbnail:file view:image];
  NSString *duration =
      movie(file.name) ? [NSString stringWithFormat:@"   %ld:%02ld",
                                                    (long)file.duration / 60,
                                                    (long)file.duration % 60]
                       : @"";
  NSTextField *name = [NSTextField
      labelWithString:[file.name stringByAppendingString:duration]];
  name.frame = NSMakeRect(74, 18, 258, 22);
  [cell addSubview:name];
  return cell;
}
- (void)tableViewSelectionDidChange:(NSNotification *)note {
  [self updateSelection];
}
- (void)updateSelection {
  NSInteger row = self.table.selectedRow;
  self.send.enabled = row >= 0 && self.table.numberOfSelectedRows <= 24;
  if (row >= 0 && row < (NSInteger)self.items.count)
    [self thumbnail:self.items[row] view:self.preview];
  else
    self.preview.image = nil;
}
- (void)sendSelection:(id)sender {
  self.queue = [NSMutableArray array];
  [self.table.selectedRowIndexes
      enumerateIndexesUsingBlock:^(NSUInteger row, BOOL *stop) {
        if (!self.reply)
          return;
        if (self.queue.count > 24) {
          *stop = YES;
          return;
        }
        ICCameraFile *file = self.items[row];
        if (![self.queue containsObject:file])
          [self.queue addObject:file];
        if (!self.motion.state || !photo(file.name))
          return;
        for (ICCameraItem *extra in file.sidecarFiles)
          if ([extra isKindOfClass:ICCameraFile.class] && movie(extra.name) &&
              ![self.queue containsObject:extra])
            [self.queue addObject:extra];
      }];
  [self beginImport];
}
@end

void mesh_pick_media(void *window, const char *options, void *context,
                     Reply reply) {
  if (@available(macOS 10.15, *)) {
    NSWindow *parent = (__bridge NSWindow *)window;
    if (active || !parent || parent.attachedSheet) {
      reply(context, "error");
      return;
    }
    NSDictionary *config = [NSJSONSerialization
        JSONObjectWithData:[@(options) dataUsingEncoding:NSUTF8StringEncoding]
                   options:0
                     error:nil];
    active = [MTMediaPicker new];
    NSDictionary *labels = config[@"labels"];
    for (NSString *key in @[
           @"title", @"compatible", @"motion", @"connect", @"all", @"photos",
           @"videos", @"importing", @"library", @"local", @"phone", @"cancel",
           @"send"
         ])
      if (!labels[key]) {
        active = nil;
        reply(context, "error");
        return;
      }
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

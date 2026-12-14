// Mirroring can vend file promises instead of paths. Resolve only an explicit
// drop, inside this sheet's private directory. Keep order across callbacks.
@interface MTMirrorDrop : NSView <NSDraggingDestination>
@property(nonatomic) BOOL imagesOnly;
@property(nonatomic) NSURL *root;
@property(nonatomic) NSOperationQueue *worker;
@property(nonatomic, copy) void (^received)(NSArray<NSString *> *);
@property(nonatomic) NSMutableArray *names, *titles;
@property(nonatomic) unsigned long long bytes;
@property(nonatomic) NSUInteger remaining;
@property(nonatomic) NSTextField *caption;
@property(nonatomic) NSString *loading;
@end
@implementation MTMirrorDrop
- (instancetype)initWithFrame:(NSRect)frame {
  if ((self = [super initWithFrame:frame])) {
    self.wantsLayer = YES;
    self.layer.cornerRadius = 12;
    self.layer.borderWidth = 1;
    self.layer.borderColor = NSColor.separatorColor.CGColor;
    self.worker = [NSOperationQueue new];
    self.worker.maxConcurrentOperationCount = 1;
    [self registerForDraggedTypes:
              [NSFilePromiseReceiver.readableDraggedTypes
                  arrayByAddingObject:NSPasteboardTypeFileURL]];
    self.caption = [NSTextField wrappingLabelWithString:@""];
    self.caption.font = [NSFont systemFontOfSize:13];
    self.caption.alignment = NSTextAlignmentCenter;

    NSScrollView *scroll =
        [[NSScrollView alloc] initWithFrame:NSInsetRect(self.bounds, 12, 12)];
    scroll.drawsBackground = NO;
    scroll.hasVerticalScroller = YES;
    scroll.autohidesScrollers = YES;
    self.caption.frame = scroll.contentView.bounds;
    scroll.documentView = self.caption;
    [self addSubview:scroll];
  }
  return self;
}
- (NSView *)hitTest:(NSPoint)point {
  NSView *hit = [super hitTest:point];
  return hit && !self.names ? self : hit;
}
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)info {
  if (!self.received || self.names)
    return NSDragOperationNone;
  self.layer.borderColor = NSColor.controlAccentColor.CGColor;
  return NSDragOperationCopy;
}
- (void)draggingExited:(id<NSDraggingInfo>)info {
  self.layer.borderColor = NSColor.separatorColor.CGColor;
}
- (BOOL)performDragOperation:(id<NSDraggingInfo>)info {
  [self draggingExited:info];
  return [self receive:info.draggingPasteboard];
}
- (BOOL)receive:(NSPasteboard *)board {
  if (!self.received || self.names)
    return NO;
  NSArray *items = [board
      readObjectsForClasses:@[ NSFilePromiseReceiver.class, NSURL.class ]
                    options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}];
  if (!items.count || items.count > (self.imagesOnly ? 1 : 24))
    return NO;
  self.remaining = items.count;
  self.caption.stringValue = self.loading;
  self.names = [NSMutableArray array];
  for (NSUInteger i = 0; i < items.count; i++)
    [self.names addObject:NSNull.null];
  self.titles = [self.names mutableCopy];
  for (NSUInteger i = 0; i < items.count; i++) {
    id item = items[i];
    if ([item isKindOfClass:NSFilePromiseReceiver.class]) {
      [item receivePromisedFilesAtDestination:self.root
                                      options:@{}
                               operationQueue:self.worker
                                       reader:^(NSURL *file, NSError *error) {
                                         [self stage:error ? nil : file
                                                index:i
                                             promised:YES];
                                       }];
    } else {
      [self.worker addOperationWithBlock:^{
        [self stage:item index:i promised:NO];
      }];
    }
  }
  return YES;
}
- (void)stage:(NSURL *)url index:(NSUInteger)index promised:(BOOL)promised {
  NSString *name = url.lastPathComponent;
  NSString *display = name;
  NSString *kind =
      url ? [NSFileManager.defaultManager attributesOfItemAtPath:url.path
                                                           error:nil]
                .fileType
          : nil;
  unsigned long long length = url ? sizeOf(url) : 0;
  unsigned long long limit = self.imagesOnly ? (16ULL << 20) : budget;
  BOOL ok = url.isFileURL && [kind isEqual:NSFileTypeRegular] && length &&
            length <= limit - self.bytes &&
            (photo(name) || (!self.imagesOnly && movie(name)));
  if (promised) {
    ok = ok && [url.URLByDeletingLastPathComponent.URLByStandardizingPath.path
                   isEqual:self.root.URLByStandardizingPath.path];
  } else if (ok) {
    name = [NSUUID.UUID.UUIDString
        stringByAppendingPathExtension:url.pathExtension];
    ok = [NSFileManager.defaultManager
        copyItemAtURL:url
                toURL:[self.root URLByAppendingPathComponent:name]
                error:nil];
  }
  if (ok)
    self.bytes += length;
  dispatch_async(dispatch_get_main_queue(), ^{
    if (!self.received)
      return;
    if (!ok || self.names[index] != NSNull.null) {
      self.received(nil);
      self.received = nil;
      return;
    }
    self.names[index] = name;
    self.titles[index] = display;
    if (--self.remaining == 0) {
      self.caption.stringValue = [self.titles componentsJoinedByString:@"\n"];
      CGFloat w = self.caption.frame.size.width;
      CGFloat h =
          [self.caption.cell cellSizeForBounds:NSMakeRect(0, 0, w, CGFLOAT_MAX)]
              .height;
      [self.caption
          setFrameSize:NSMakeSize(w, MAX(h, self.caption.frame.size.height))];
      self.received([self.names copy]);
      self.received = nil;
    }
  });
}
@end

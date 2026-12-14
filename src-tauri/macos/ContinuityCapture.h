// Included by MediaPicker.m. Reuse the picker sheet, cancellation and private
// staging lease. The capture queue alone mutates the AVFoundation graph.
#import <AVKit/AVKit.h>

API_AVAILABLE(macos(13))
static AVCaptureDevice *phoneCamera(NSArray<AVCaptureDevice *> *devices) {
  for (AVCaptureDevice *device in devices)
    if (device.isContinuityCamera && device.connected &&
        ![device.deviceType isEqual:AVCaptureDeviceTypeDeskViewCamera] &&
        [device hasMediaType:AVMediaTypeVideo])
      return device;
  return nil;
}

// The legacy identifiers are required only on Ventura.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
API_AVAILABLE(macos(13))
static NSArray *phoneDevices(void) {
  NSArray *types;
  if (@available(macOS 14, *))
    types = @[ AVCaptureDeviceTypeContinuityCamera ];
  else
    types = @[
      AVCaptureDeviceTypeExternalUnknown,
      AVCaptureDeviceTypeBuiltInWideAngleCamera
    ];
  return [AVCaptureDeviceDiscoverySession
             discoverySessionWithDeviceTypes:types
                                   mediaType:AVMediaTypeVideo
                                    position:AVCaptureDevicePositionUnspecified]
      .devices;
}

static NSArray *audioDevices(void) {
  NSArray *types;
  if (@available(macOS 14, *))
    types = @[ AVCaptureDeviceTypeMicrophone, AVCaptureDeviceTypeExternal ];
  else
    types = @[
      AVCaptureDeviceTypeBuiltInMicrophone, AVCaptureDeviceTypeExternalUnknown
    ];
  return [AVCaptureDeviceDiscoverySession
             discoverySessionWithDeviceTypes:types
                                   mediaType:AVMediaTypeAudio
                                    position:AVCaptureDevicePositionUnspecified]
      .devices;
}
#pragma clang diagnostic pop

API_AVAILABLE(macos(13))
@interface MTContinuityCapture
    : MTMediaPicker <AVCapturePhotoCaptureDelegate,
                     AVCaptureFileOutputRecordingDelegate>
@property(nonatomic) dispatch_queue_t captureQueue;
@property(nonatomic) AVCaptureSession *session;
@property(nonatomic) AVCapturePhotoOutput *still;
@property(nonatomic) AVCaptureMovieFileOutput *movie;
@property(nonatomic) AVCaptureVideoPreviewLayer *preview;
@property(nonatomic) NSView *canvas;
@property(nonatomic) AVPlayerView *player;
@property(nonatomic) NSButton *shutter, *record;
@property(nonatomic) NSPopUpButton *microphones;
@property(nonatomic) NSURL *result;
@property(atomic) BOOL retired;
@end

@implementation MTContinuityCapture
- (void)finish:(NSString *)value {
  if (!self.reply)
    return;
  self.retired = YES;
  [self.player.player pause];
  self.player.player = nil;
  [self.preview removeFromSuperlayer];
  if (self.captureQueue)
    dispatch_async(self.captureQueue, ^{
      if (self.movie.recording)
        [self.movie stopRecording];
      [self.session stopRunning];
    });
  [super finish:value];
}

- (void)showRecents {
  CGFloat width = MIN(690, MAX(480, self.parent.frame.size.width - 36));
  CGFloat height =
      MIN(width * 9 / 16, MAX(210, self.parent.frame.size.height - 220));
  [self page:width height:height + 126];
  self.canvas = [[NSView alloc] initWithFrame:NSMakeRect(0, 74, width, height)];
  self.canvas.wantsLayer = YES;
  self.canvas.layer.backgroundColor = NSColor.blackColor.CGColor;
  [self.sheet.contentView addSubview:self.canvas];
  self.status.stringValue = self.labels[@"starting"];
  self.status.frame = NSMakeRect(8, height + 78, width - 16, 44);
  self.status.lineBreakMode = NSLineBreakByWordWrapping;
  self.captureQueue =
      dispatch_queue_create("mesh.camera.continuity", DISPATCH_QUEUE_SERIAL);
  self.shutter = [self button:@"shutter" action:@selector(photo:)];
  [self.shutter
      setFrameOrigin:NSMakePoint(width - self.shutter.frame.size.width - 12,
                                 12)];
  self.shutter.enabled = NO;
  if (!self.imagesOnly) {
    self.record = [self button:@"record" action:@selector(video:)];
    [self.record
        setFrameOrigin:NSMakePoint(NSMinX(self.shutter.frame) -
                                       self.record.frame.size.width - 6,
                                   12)];
    self.record.enabled = NO;
    self.microphones =
        [[NSPopUpButton alloc] initWithFrame:NSMakeRect(14, 44, width - 28, 26)
                                   pullsDown:NO];
    [self.microphones addItemWithTitle:self.labels[@"mic"]];
    self.microphones.accessibilityLabel = self.labels[@"mic"];
    self.microphones.target = self;
    self.microphones.action = @selector(selectMic:);
    [self.sheet.contentView addSubview:self.microphones];
  }
  [self authorizeCamera];
}
- (void)authorizeCamera {
  [AVCaptureDevice
      requestAccessForMediaType:AVMediaTypeVideo
              completionHandler:^(BOOL granted) {
                dispatch_async(self.captureQueue, ^{
                  if (self.retired)
                    return;
                  AVCaptureDevice *device =
                      granted ? phoneCamera(phoneDevices()) : nil;
                  AVCaptureDeviceInput *input =
                      device
                          ? [AVCaptureDeviceInput deviceInputWithDevice:device
                                                                  error:nil]
                          : nil;
                  AVCaptureSession *session = [AVCaptureSession new];
                  if (!input || ![session canAddInput:input]) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                      [self unavailable:granted ? @"missing" : @"denied"];
                    });
                    return;
                  }
                  [session addInput:input];
                  if ([session
                          canSetSessionPreset:AVCaptureSessionPreset1280x720])
                    session.sessionPreset = AVCaptureSessionPreset1280x720;
                  self.session = session;
                  AVCapturePhotoOutput *still = [AVCapturePhotoOutput new];
                  if ([session canAddOutput:still]) {
                    [session addOutput:still];
                    self.still = still;
                  }
                  if (!self.imagesOnly) {
                    AVCaptureMovieFileOutput *movie =
                        [AVCaptureMovieFileOutput new];
                    if ([session canAddOutput:movie]) {
                      [session addOutput:movie];
                      movie.maxRecordedDuration = CMTimeMake(60, 1);
                      movie.maxRecordedFileSize = 48LL << 20;
                      self.movie = movie;
                    }
                  }
                  NSArray *mics = self.movie ? audioDevices() : @[];
                  if (self.retired)
                    return;
                  [session startRunning];
                  dispatch_async(dispatch_get_main_queue(), ^{
                    if (!self.reply)
                      return;
                    if (!session.running || !device.connected ||
                        (!self.movie && !self.still)) {
                      [self unavailable:@"missing"];
                      return;
                    }
                    [NSNotificationCenter.defaultCenter
                        addObserver:self
                           selector:@selector(lost:)
                               name:AVCaptureDeviceWasDisconnectedNotification
                             object:device];
                    [NSNotificationCenter.defaultCenter
                        addObserver:self
                           selector:@selector(lost:)
                               name:AVCaptureSessionRuntimeErrorNotification
                             object:session];
                    self.preview =
                        [AVCaptureVideoPreviewLayer layerWithSession:session];
                    self.preview.frame = self.canvas.bounds;
                    [self.canvas.layer addSublayer:self.preview];
                    self.shutter.enabled = self.still != nil;
                    self.status.stringValue = device.localizedName;
                    self.microphones.hidden = !self.movie;
                    self.record.hidden = !self.movie;
                    for (AVCaptureDevice *mic in mics) {
                      NSMenuItem *item =
                          [[NSMenuItem alloc] initWithTitle:mic.localizedName
                                                     action:nil
                                              keyEquivalent:@""];
                      item.representedObject = mic;
                      [self.microphones.menu addItem:item];
                    }
                  });
                });
              }];
}
- (void)lost:(NSNotification *)note {
  dispatch_async(dispatch_get_main_queue(), ^{
    if (!self.result)
      [self unavailable:@"missing"];
  });
}
- (void)unavailable:(NSString *)key {
  if (!self.reply || self.retired)
    return;
  self.retired = YES;
  self.status.stringValue = self.labels[key];
  self.shutter.enabled = self.record.enabled = self.microphones.enabled = NO;
  dispatch_async(self.captureQueue, ^{
    [self.session stopRunning];
  });
}
- (void)selectMic:(id)sender {
  self.record.enabled = self.microphones.selectedItem.representedObject != nil;
  self.status.stringValue = self.labels[@"videoHint"];
}
- (void)photo:(id)sender {
  self.shutter.enabled = self.record.enabled = self.microphones.enabled = NO;
  dispatch_async(self.captureQueue, ^{
    if (self.retired)
      return;
    if (![self.still.availablePhotoCodecTypes
            containsObject:AVVideoCodecTypeJPEG]) {
      dispatch_async(dispatch_get_main_queue(), ^{
        [self unavailable:@"captureFailed"];
      });
      return;
    }
    [self.still
        capturePhotoWithSettings:[AVCapturePhotoSettings
                                     photoSettingsWithFormat:@{
                                       AVVideoCodecKey : AVVideoCodecTypeJPEG
                                     }]
                        delegate:self];
  });
}
- (void)captureOutput:(AVCapturePhotoOutput *)output
    didFinishProcessingPhoto:(AVCapturePhoto *)photo
                       error:(NSError *)error {
  NSData *data = error ? nil : photo.fileDataRepresentation;
  dispatch_async(self.captureQueue, ^{
    NSURL *url = [self.root URLByAppendingPathComponent:@"photo.jpg"];
    BOOL ok = !self.retired && data.length && data.length <= (16 << 20) &&
              [data writeToURL:url
                       options:NSDataWritingWithoutOverwriting
                         error:nil];
    [self.session stopRunning];
    dispatch_async(dispatch_get_main_queue(), ^{
      if (ok)
        [self review:url];
      else
        [self unavailable:@"captureFailed"];
    });
  });
}
- (void)video:(id)sender {
  self.record.enabled = self.shutter.enabled = self.microphones.enabled = NO;
  AVCaptureDevice *mic = self.microphones.selectedItem.representedObject;
  self.status.stringValue = self.labels[@"preparing"];
  [AVCaptureDevice
      requestAccessForMediaType:AVMediaTypeAudio
              completionHandler:^(BOOL granted) {
                dispatch_async(self.captureQueue, ^{
                  if (self.retired)
                    return;
                  AVCaptureDeviceInput *input =
                      granted && mic.connected
                          ? [AVCaptureDeviceInput deviceInputWithDevice:mic
                                                                  error:nil]
                          : nil;
                  if (!input || ![self.session canAddInput:input]) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                      [self
                          unavailable:granted ? @"recordFailed" : @"micDenied"];
                    });
                    return;
                  }
                  [self.session addInput:input];
                  if (!self.retired)
                    [NSNotificationCenter.defaultCenter
                        addObserver:self
                           selector:@selector(lost:)
                               name:AVCaptureDeviceWasDisconnectedNotification
                             object:mic];
                  if (self.retired ||
                      ![self.movie connectionWithMediaType:AVMediaTypeAudio]) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                      [self unavailable:@"recordFailed"];
                    });
                    return;
                  }
                  [self.movie
                      startRecordingToOutputFileURL:
                          [self.root URLByAppendingPathComponent:@"video.mov"]
                                  recordingDelegate:self];
                });
              }];
}
- (void)captureOutput:(AVCaptureFileOutput *)output
    didStartRecordingToOutputFileAtURL:(NSURL *)url
                       fromConnections:(NSArray *)connections {
  dispatch_async(dispatch_get_main_queue(), ^{
    if (!self.reply || self.retired || self.result)
      return;
    self.record.title = self.labels[@"stop"];
    [self.record sizeToFit];
    self.record.action = @selector(stop:);
    self.record.enabled = YES;
    self.status.textColor = NSColor.systemRedColor;
    self.status.stringValue =
        [@"●  " stringByAppendingString:self.microphones.title];
  });
}
- (void)stop:(id)sender {
  self.record.enabled = NO;
  dispatch_async(self.captureQueue, ^{
    if (self.movie.recording)
      [self.movie stopRecording];
  });
}
- (void)captureOutput:(AVCaptureFileOutput *)output
    didFinishRecordingToOutputFileAtURL:(NSURL *)url
                        fromConnections:(NSArray *)connections
                                  error:(NSError *)error {
  dispatch_async(self.captureQueue, ^{
    [self.session stopRunning];
    BOOL ok = !error || [error.userInfo[AVErrorRecordingSuccessfullyFinishedKey]
                            boolValue];
    unsigned long long bytes = sizeOf(url);
    dispatch_async(dispatch_get_main_queue(), ^{
      if (bytes > (48LL << 20))
        [self unavailable:@"tooLarge"];
      else if (ok && bytes)
        [self review:url];
      else
        [self unavailable:@"recordFailed"];
    });
  });
}
- (void)review:(NSURL *)url {
  if (!self.reply || self.retired)
    return;
  self.result = url;
  [self.preview removeFromSuperlayer];
  self.shutter.hidden = self.record.hidden = self.microphones.hidden = YES;
  if (movie(url.lastPathComponent)) {
    self.player = [[AVPlayerView alloc] initWithFrame:self.canvas.bounds];
    self.player.player = [AVPlayer playerWithURL:url];
    [self.canvas addSubview:self.player];
  } else {
    NSImageView *image = [[NSImageView alloc] initWithFrame:self.canvas.bounds];
    image.image = [[NSImage alloc] initWithContentsOfURL:url];
    image.imageScaling = NSImageScaleProportionallyUpOrDown;
    [self.canvas addSubview:image];
  }
  self.status.textColor = NSColor.labelColor;
  self.status.stringValue = self.labels[@"title"];
  self.send = [self button:@"send" action:@selector(confirm:)];
  [self.send setFrameOrigin:NSMakePoint(self.canvas.frame.size.width -
                                            self.send.frame.size.width - 12,
                                        12)];
  NSButton *retake = [self button:@"retake" action:@selector(retake:)];
  [retake setFrameOrigin:NSMakePoint(NSMinX(self.send.frame) -
                                         retake.frame.size.width - 6,
                                     12)];
}
- (void)retake:(id)sender {
  [NSNotificationCenter.defaultCenter
      removeObserver:self
                name:AVCaptureDeviceWasDisconnectedNotification
              object:nil];
  [NSNotificationCenter.defaultCenter
      removeObserver:self
                name:AVCaptureSessionRuntimeErrorNotification
              object:nil];
  [self.player.player pause];
  self.player.player = nil;
  if (![NSFileManager.defaultManager removeItemAtURL:self.result error:nil]) {
    [self fail];
    return;
  }
  self.result = nil;
  self.movie = nil;
  self.still = nil;
  self.preview = nil;
  self.session = nil;
  [self showRecents];
}
- (void)confirm:(id)sender {
  if (self.result && self.reply)
    [self finish:movie(self.result.lastPathComponent) ? @"[\"video.mov\"]"
                                                      : @"[\"photo.jpg\"]"];
}
@end

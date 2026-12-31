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

// The main webview selects a supported locale. No webview-provided text
// is interpolated into the system-facing guide.
static NSString *guideLanguage;
void mesh_permission_language(const char *tag) {
    NSString *language = [NSString stringWithUTF8String:tag];
    dispatch_async(dispatch_get_main_queue(), ^{ guideLanguage = language; });
}

static NSUInteger languageIndex(NSString *tag) {
    NSArray *tags = @[@"en", @"es", @"pt-BR", @"ja", @"ko", @"zh-Hans", @"zh-Hant", @"yue"];
    NSUInteger index = [tags indexOfObject:tag ?: @""];
    if (index != NSNotFound) return index;
    if ([tag hasPrefix:@"zh-Hant"] || [tag hasPrefix:@"zh-TW"] || [tag hasPrefix:@"zh-HK"]) return 6;
    if ([tag hasPrefix:@"zh"]) return 5;
    if ([tag hasPrefix:@"pt"]) return 2;
    index = [tags indexOfObject:[tag componentsSeparatedByString:@"-"].firstObject ?: @""];
    return index == NSNotFound ? 0 : index;
}

typedef NS_ENUM(NSUInteger, GuideText) {
    GuideDrop, GuideEnable, GuideDrag, GuideAllow, GuideRestart, GuideInstructions, GuideBack, GuideClose, GuideFinder, GuideShort, GuideLimitedToast, GuideSuccessToast, GuideRepair, GuideManual, GuideDragRepair, GuideAgain, GuideInputRetry,
    GuideReplacing, GuideHold, GuideContinue, GuideScope
};

static NSString *guideText(NSUInteger language, GuideText key) {
    static NSArray *strings;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        strings = @[
            @[@"Drop into the list above", @"Suelta en la lista superior", @"Solte na lista acima", @"上のリストにドロップ", @"위 목록에 놓기", @"松手放入上方列表", @"放入上方列表", @"放入上面列表"], // Drop
            @[@"Enable in Settings", @"Activar en Ajustes", @"Ativar nos Ajustes", @"設定で許可", @"설정에서 허용", @"在设置中开启", @"在設定中開啟", @"喺設定開啟"], // Enable
            @[@"Drag up ↑", @"Arrastra ↑", @"Arraste ↑", @"上にドラッグ ↑", @"위로 드래그 ↑", @"向上拖动 ↑", @"向上拖移 ↑", @"向上拖 ↑"], // Drag
            @[@"Allow Mesh Talk · %@", @"Permite Mesh Talk · %@", @"Permita Mesh Talk · %@", @"%@で Mesh Talk を許可", @"%@에서 Mesh Talk 허용", @"请在系统设置中允许%@", @"請在系統設定中允許%@", @"請喺系統設定允許%@"], // Allow
            @[@"Turn on Mesh Talk", @"Activa Mesh Talk", @"Ative o Mesh Talk", @"Mesh Talk をオンにする", @"Mesh Talk 켜기", @"开启 Mesh Talk", @"開啟 Mesh Talk", @"開啟 Mesh Talk"], // Restart
            @[@"Drag up for %@ or turn on Mesh Talk", @"%@ · Arrastra o activa Mesh Talk", @"%@ · Arraste ou ative Mesh Talk", @"%@ · 上にドラッグするかオンにします", @"%@ · 위로 드래그하거나 켜세요", @"拖入上方列表开启%@，已有则打开开关", @"拖入上方列表開啟%@，已有則打開開關", @"拖入上面列表開啟%@，已有就撳開關"], // Instructions
            @[@"Back to Mesh Talk", @"Volver a Mesh Talk", @"Voltar ao Mesh Talk", @"Mesh Talk に戻る", @"Mesh Talk으로 돌아가기", @"返回 Mesh Talk", @"返回 Mesh Talk", @"返去 Mesh Talk"], // Back
            @[@"Close", @"Cerrar", @"Fechar", @"閉じる", @"닫기", @"关闭", @"關閉", @"關閉"], // Close
            @[@"Show in Finder", @"Mostrar en Finder", @"Mostrar no Finder", @"Finder に表示", @"Finder에서 보기", @"在 Finder 中显示", @"在 Finder 中顯示", @"喺 Finder 顯示"], // Finder
            @[@"Drag up or turn on Mesh Talk", @"Arrastra o activa Mesh Talk", @"Arraste ou ative Mesh Talk", @"上にドラッグするかオンにします", @"위로 드래그하거나 켜세요", @"拖入上方列表，已有则开启", @"拖入上方列表，已有則開啟", @"拖入上面列表，已有就開啟"], // Short
            @[@"✓  %@ · Limited access", @"✓  %@ · Acceso limitado", @"✓  %@ · Acesso limitado", @"✓  %@ · 一部のみ", @"✓  %@ · 제한된 접근", @"✓  %@ · 有限访问", @"✓  %@ · 有限取用", @"✓  %@ · 有限存取"], // LimitedToast
            @[@"✓  %@ enabled", @"✓  %@ activado", @"✓  %@ ativado", @"✓  %@を許可しました", @"✓  %@ 허용됨", @"✓  已允许%@", @"✓  已允許%@", @"✓  已允許%@"], // SuccessToast
            @[@"Replace old entry", @"Reemplazar", @"Substituir", @"古い項目を置換", @"기존 항목 교체", @"替换旧项", @"替換舊項目", @"替換舊項目"],
            @[@"Remove the old entry with −, then drag again", @"Elimina la entrada con − y vuelve a arrastrar", @"Remova com − e arraste de novo", @"古い項目を − で削除し再度ドラッグ", @"−로 기존 항목을 지운 후 다시 드래그하세요", @"选中旧条目点 − 移除，再重新拖入", @"選取舊項目按 − 移除，再重新拖入", @"揀舊項目撳 − 移除，再拖入"],
            @[@"Already on? Drag Replace old entry ↑", @"¿Ya está activo? Arrastra Reemplazar ↑", @"Já ativo? Arraste Substituir ↑", @"オンでも使えない場合は「古い項目を置換」を上へ ↑", @"이미 켜져 있나요? 기존 항목 교체를 위로 드래그 ↑", @"开关已开仍不可用？向上拖动「替换旧项」", @"已開啟仍無法使用？向上拖移「替換舊項目」", @"開咗都用唔到？向上拖「替換舊項目」"],
            @[@"Allow Mesh Talk", @"Permite Mesh Talk", @"Permita o Mesh Talk", @"Mesh Talk を許可", @"Mesh Talk 허용", @"请允许 Mesh Talk", @"請允許 Mesh Talk", @"請允許 Mesh Talk"],
            @[@"Accessibility is on. Try restarting Mesh Talk.", @"Accesibilidad activa. Reinicia Mesh Talk.", @"Acessibilidade ativa. Reinicie o Mesh Talk.", @"アクセシビリティは許可済みです。Mesh Talk を再起動してください。", @"손쉬운 사용이 켜져 있습니다. Mesh Talk을 재시작하세요.", @"辅助功能已开启，请尝试重启 Mesh Talk", @"輔助使用已開啟，請嘗試重新啟動 Mesh Talk", @"輔助使用已開啟，試下重新啟動 Mesh Talk"],
            @[@"Replacing…", @"Reemplazando…", @"Substituindo…", @"置換中…", @"교체 중…", @"正在替换…", @"正在替換…", @"替換緊…"],
            @[@"Keep holding until the app icon appears", @"Mantén pulsado hasta ver el icono", @"Segure até o ícone aparecer", @"アイコンが出るまで押したままにしてください", @"앱 아이콘이 나타날 때까지 누르세요", @"按住别松手，等应用图标出现后拖入列表", @"按住直到出現 App 圖示，再拖入列表", @"撳住等圖示出現，再拖入列表"],
            @[@"Old entry removed. Drag Mesh Talk up ↑", @"Entrada eliminada. Arrastra Mesh Talk ↑", @"Entrada removida. Arraste Mesh Talk ↑", @"古い項目を削除しました。Mesh Talk を上へ ↑", @"기존 항목을 지웠습니다. Mesh Talk을 위로 드래그 ↑", @"旧项已移除，向上拖动 Mesh Talk 即可", @"已移除舊項目，請向上拖移 Mesh Talk", @"舊項目已移除，將 Mesh Talk 向上拖"],
            @[@"Choose which apps Mesh Talk may control", @"Elige qué apps puede controlar Mesh Talk", @"Escolha quais apps o Mesh Talk pode controlar", @"Mesh Talk で操作できるアプリを選択してください", @"Mesh Talk이 제어할 앱을 선택하세요", @"选择允许 Mesh Talk 控制的应用", @"選擇允許 Mesh Talk 控制的 App", @"揀選准許 Mesh Talk 控制嘅 App"],
        ];
    });
    return strings[key][language];
}

static NSString *permissionName(NSUInteger language, int kind) {
    NSArray *names = @[
        @[@"", @"Screen Recording", @"Accessibility", @"Accessibility", @"Microphone", @"Camera", @"Speech Recognition", @"Photos", @"Notifications", @"Local network"],
        @[@"", @"Grabación de pantalla", @"Accesibilidad", @"Accesibilidad", @"Micrófono", @"Cámara", @"Reconocimiento de voz", @"Fotos", @"Notificaciones", @"Red local"],
        @[@"", @"Gravação de tela", @"Acessibilidade", @"Acessibilidade", @"Microfone", @"Câmera", @"Reconhecimento de fala", @"Fotos", @"Notificações", @"Rede local"],
        @[@"", @"画面収録", @"アクセシビリティ", @"アクセシビリティ", @"マイク", @"カメラ", @"音声認識", @"写真", @"通知", @"ローカルネットワーク"],
        @[@"", @"화면 기록", @"손쉬운 사용", @"손쉬운 사용", @"마이크", @"카메라", @"음성 인식", @"사진", @"알림", @"로컬 네트워크"],
        @[@"", @"屏幕录制", @"辅助功能", @"辅助功能", @"麦克风", @"摄像头", @"语音识别", @"照片", @"通知", @"本地网络"],
        @[@"", @"螢幕錄製", @"輔助使用", @"輔助使用", @"麥克風", @"相機", @"語音辨識", @"照片", @"通知", @"區域網路"],
        @[@"", @"螢幕錄製", @"輔助使用", @"輔助使用", @"咪高峰", @"相機", @"語音辨識", @"相片", @"通知", @"本地網絡"],
    ];
    return names[language][kind];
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

// A user can move the card out of the way by its header. Preserve only the
// offset for this visit, clamped to the display containing Settings.
static NSRect shiftedFrame(NSRect frame, NSRect area, NSPoint offset) {
    frame.origin.x = MAX(NSMinX(area)+8, MIN(NSMinX(frame)+offset.x,NSMaxX(area)-NSWidth(frame)-8));
    frame.origin.y = MAX(NSMinY(area)+8, MIN(NSMinY(frame)+offset.y,NSMaxY(area)-NSHeight(frame)-8));
    return frame;
}

@interface MeshGuideHeading : NSTextField
@property NSPoint lastPoint;
@property(copy) void (^shift)(NSPoint);
@end
@implementation MeshGuideHeading
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor]; }
- (void)mouseDown:(NSEvent *)event {
    self.lastPoint = NSEvent.mouseLocation;
    [NSCursor.closedHandCursor set];
}
- (void)mouseDragged:(NSEvent *)event {
    NSPoint p = NSEvent.mouseLocation;
    self.shift(NSMakePoint(p.x-self.lastPoint.x,p.y-self.lastPoint.y));
    self.lastPoint = p;
}
- (void)mouseUp:(NSEvent *)event { [NSCursor.arrowCursor set]; }
@end

// Use the same bundle check for the entry action and the actual drag source.
static BOOL packagedApp(void) {
    return [NSBundle.mainBundle.bundleURL.pathExtension isEqualToString:@"app"];
}
static BOOL granularControl(void) {
    return [NSProcessInfo.processInfo isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion){27,3,0}];
}
static BOOL dragTarget(int kind) {
    // Input shares the Accessibility entry. Never suggest adding or replacing
    // it when AX is already trusted, even if event posting still fails.
    return kind == 1 || (!granularControl() && (kind == 3 || (kind == 2 && statusFor(3) != Allowed)));
}
bool mesh_can_drag_permission(int kind) {
    return dragTarget(kind) && packagedApp();
}

// Keep the grabbed point under the pointer when the row shrinks to a chip.
static NSRect previewFrame(NSPoint start, NSPoint current, NSRect bounds) {
    CGFloat x = (start.x - NSMinX(bounds)) / MAX(1, NSWidth(bounds));
    CGFloat y = (start.y - NSMinY(bounds)) / MAX(1, NSHeight(bounds));
    return NSMakeRect(current.x - 152*MIN(1,MAX(0,x)), current.y - 44*MIN(1,MAX(0,y)), 152, 44);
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
@property BOOL hover, pressed, dragging, switchOnly, inputRetry, repairing, hasRepair;
@property NSUInteger language;
@property NSPoint start;
@property NSRect destination;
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
    if (self.switchOnly || self.repairing) return;
    self.start = [self convertPoint:event.locationInWindow fromView:nil];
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
        NSString *label = guideText(self.language,GuideDrop);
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
    if (preview || self.inputRetry) return;
    NSString *action = guideText(self.language,self.switchOnly ? GuideEnable : GuideDrag);
    NSDictionary *attrs = @{NSFontAttributeName:[NSFont systemFontOfSize:12 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName:highlight ? blue : NSColor.lightGrayColor};
    CGFloat right = NSWidth(rect) - (self.hasRepair ? 154 : 14);
    CGFloat x = right - [action sizeWithAttributes:attrs].width;
    if (x >= 134) [action drawAtPoint:NSMakePoint(x,15) withAttributes:attrs];
}
- (void)drawRect:(NSRect)dirty { [self paint:self.bounds preview:NO]; }
- (void)mouseDragged:(NSEvent *)event {
    NSPoint p = [self convertPoint:event.locationInWindow fromView:nil];
    if (!self.pressed || !shouldDrag(self.start, p)) return;
    [self startBundleDrag:event];
}
- (void)startBundleDrag:(NSEvent *)event {
    NSPoint p = [self convertPoint:event.locationInWindow fromView:nil];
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
    [item setDraggingFrame:previewFrame(self.start,p,self.bounds) contents:preview];
    NSDraggingSession *session = [self beginDraggingSessionWithItems:@[item] event:event source:self];
    session.animatesToStartingPositionsOnCancelOrFail = !reduced();
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ?
        (NSDragOperationCopy | NSDragOperationLink | NSDragOperationGeneric) : NSDragOperationNone;
}
- (void)draggingSession:(NSDraggingSession *)session endedAtPoint:(NSPoint)point operation:(NSDragOperation)op {
    [self finishDrag:point operation:op];
}
- (void)finishDrag:(NSPoint)point operation:(NSDragOperation)op {
    self.dragging = NO;
    if (!reduced()) {
        self.alphaValue = .45;
        [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx) {
            ctx.duration = .14;
            self.animator.alphaValue = 1;
        } completionHandler:nil];
    }
    self.hover = NSPointInRect([self convertPoint:[self.window convertPointFromScreen:point] fromView:nil], self.bounds);
    [self releasePress];
    // A duplicate bundle may be refused by Settings. Offer the same recovery
    // when released over the list, without treating this as proof of access.
    BOOL overList = NSPointInRect(point,self.destination) && point.y > NSMaxY(self.window.frame);
    self.dragChanged(NO, overList || (NSIsEmptyRect(self.destination) && op != NSDragOperationNone));
}
@end

// Keep actions readable while System Settings is key. NSButton still
// owns hit testing, accessibility and press tracking.
@interface MeshGuideButton : NSButton
@end
@implementation MeshGuideButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)drawRect:(NSRect)dirty {
    BOOL pill = NSWidth(self.bounds) > 40;
    BOOL pressed = self.highlighted;
    if (pill || pressed) {
        NSColor *fill = NSColor.whiteColor;
        [[fill colorWithAlphaComponent:pressed ? .32 : .12] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds,1,1) xRadius:8 yRadius:8] fill];
    }
    NSDictionary *style = @{NSFontAttributeName:[NSFont systemFontOfSize:pill ? 12 : 18 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName:[NSColor.whiteColor colorWithAlphaComponent:self.enabled ? .96 : .6]};
    NSSize size = [self.title sizeWithAttributes:style];
    [self.title drawAtPoint:NSMakePoint(round(NSMidX(self.bounds)-size.width/2),round(NSMidY(self.bounds)-size.height/2)) withAttributes:style];
}
@end

// Only this explicitly labelled control may initiate a reset. Keep the latest
// real drag event while the process runs, never synthesize or replay a release.
@interface MeshRepairButton : MeshGuideButton
@property(strong) NSEvent *press, *motion;
- (void)cancelGesture;
@end
@implementation MeshRepairButton
- (void)cancelGesture {
    self.press = self.motion = nil;
    [self highlight:NO];
}
- (void)resetCursorRects {
    if (self.enabled) [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor];
}
- (void)mouseDown:(NSEvent *)event {
    if (!self.enabled || self.hidden || self.motion) return;
    self.press = event;
    [self highlight:YES];
}
- (void)mouseDragged:(NSEvent *)event {
    if (!self.press) return;
    if (self.motion) { self.motion = event; return; }
    NSPoint start = self.press.locationInWindow, p = event.locationInWindow;
    if (MAX(fabs(p.x-start.x),fabs(p.y-start.y)) < 6) return;
    if (p.y - start.y < fabs(p.x - start.x)) {
        [self cancelGesture];
        return;
    }
    self.motion = event;
    [self sendAction:self.action to:self.target];
    if (self.enabled) [self cancelGesture];
}
- (void)mouseUp:(NSEvent *)event {
    BOOL click = self.press && !self.motion && self.enabled && !self.hidden &&
        NSPointInRect([self convertPoint:event.locationInWindow fromView:nil],self.bounds);
    [self cancelGesture];
    if (click) [self sendAction:self.action to:self.target];
}
@end

// Main thread owns all transitions. The two workers return observations only.
@interface MeshPermissionPanel : NSPanel
@property(strong) NSTimer *expiry, *track, *check, *retry;
@property(strong) MeshRepairButton *repair;
@property BOOL repairDrag;
@property BOOL manual, resetDone;
- (void)probe;
- (void)instructions;
@property(strong) MeshAppDrag *row;
@property(strong) MeshGuideHeading *hint;
@property NSPoint offset;
@property(strong) NSPanel *pointer;
@property(strong) MeshDirectionHint *arrow;
@property int kind;
@property NSUInteger language;
@property BOOL completed, seenMissing, dropped, docked;
@property pid_t pid;
@property NSUInteger visit;
@property NSTimeInterval nextSample, placementDeadline, candidateSince;
@property CGRect candidateBounds;
- (BOOL)canPlace:(CGRect)bounds at:(NSTimeInterval)now;
@property BOOL followingMouse;
@end
static MeshPermissionPanel *guide;
static NSTask *repairTask;

// Only this installed app and a single selected service.
// Never issue a system-wide reset or modify the privacy database directly.
static NSArray *repairArguments(int kind, NSString *bundle) {
    if (![bundle isEqualToString:@"com.mesh-talk.desktop"] || kind < 1 || kind > 3) return nil;
    if (kind != 1 && granularControl()) return nil;
    return @[@"reset", kind == 1 ? @"ScreenCapture" : @"Accessibility", bundle];
}

@implementation MeshPermissionPanel
- (void)pause {
    [self.repair cancelGesture];
    self.visit++;
    self.offset = NSZeroPoint;
    self.candidateBounds = CGRectZero;
    self.docked = NO;
    [self.retry invalidate];
    self.retry = nil;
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
    // Accessibility may be granted while this guide is still attached to
    // System Settings. Do not keep presenting the stale-entry repair action
    // after the current bundle is trusted.
    BOOL trusted = statusFor(self.kind) == Allowed;
    // A duplicate cannot be distinguished from first use by the permission probe.
    // macOS does not reliably replace an existing TCC row when the drag source
    // is the same installed bundle path. Keep the explicit reset step so the
    // following drag always registers the current bundle.
    self.repair.hidden = trusted || !self.seenMissing || self.row.switchOnly || self.row.dragging ||
        self.resetDone || self.manual;
    if (self.repair && self.repair.enabled == self.row.repairing) {
        self.repair.enabled = !self.row.repairing;
        [self invalidateCursorRectsForView:self.repair];
    }
    self.repair.title = self.row.repairing ? guideText(self.language,GuideReplacing) :
        [guideText(self.language,GuideRepair) stringByAppendingString:@" ↑"];
    self.row.hasRepair = self.repair && !self.repair.hidden;
    self.row.needsDisplay = YES;
    BOOL screenRequest = self.resetDone && self.kind == 1 && !self.repairDrag;
    GuideText key = self.manual ? GuideManual :
        self.row.repairing ? (self.repairDrag ? GuideHold : GuideReplacing) :
        screenRequest ? GuideAgain :
        self.resetDone && !self.dropped && !self.row.dragging ? GuideContinue :
        (self.kind == 2 || self.kind == 3) && granularControl() ? GuideScope :
        self.row.inputRetry ? GuideInputRetry :
        self.row.switchOnly ? GuideAllow :
        self.row.hasRepair && self.dropped ? GuideDragRepair :
        self.dropped ? GuideRestart : GuideInstructions;
    self.hint.stringValue = [guideText(self.language,key) stringByReplacingOccurrencesOfString:@"%@" withString:permissionName(self.language,self.kind)];
    self.hint.toolTip = self.hint.stringValue;
    CGFloat textHeight = [self.hint.cell cellSizeForBounds:NSMakeRect(0,0,NSWidth(self.hint.frame),36)].height;
    self.hint.frame = NSMakeRect(40,round(78-MIN(36,textHeight)/2),NSWidth(self.hint.frame),MIN(36,textHeight));
    if ((key == GuideInstructions || key == GuideAllow || key == GuideRestart) &&
        self.hint.intrinsicContentSize.width > NSWidth(self.hint.frame))
        self.hint.stringValue = self.row.switchOnly ? permissionName(self.language,self.kind) :
            guideText(self.language,self.dropped ? GuideEnable : GuideShort);
}
- (void)finishRepair:(BOOL)success {
    [self finishRepair:success buttons:NSEvent.pressedMouseButtons
        foreground:NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier];
}
- (void)finishRepair:(BOOL)success buttons:(NSUInteger)buttons foreground:(pid_t)foreground {
    self.row.repairing = NO;
    self.manual = !success;
    self.resetDone = success;
    self.dropped = NO;
    NSEvent *motion = self.repair.motion;
    NSEvent *press = self.repair.press;
    [self.repair cancelGesture];
    self.arrow.hidden = (success && self.kind == 1 && !self.repairDrag) || !self.docked;
    [self instructions];
    if (success && self.pid && self == guide && !self.completed && !self.row.switchOnly) {
        // Accessibility is already open. Prompting again only asks the user
        // to open that same pane. A single drop registers the current bundle.
        if (self.repairDrag && motion && press && motion.window == self &&
            (buttons & 1) && foreground == self.pid) {
            self.row.start = [self.row convertPoint:press.locationInWindow fromView:nil];
            [self.row startBundleDrag:motion];
        } else if (self.kind == 1 && !self.repairDrag) {
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
                if (@available(macOS 10.15, *)) CGRequestScreenCaptureAccess();
            });
        }
        [self checkSoon];
    }
    [self probe];
}
- (void)repairAccess:(id)sender {
    if (self != guide || self.completed || self.row.switchOnly || self.row.repairing ||
        !self.seenMissing || !self.pid || self.row.dragging || self.resetDone || repairTask) return;
    self.repairDrag = sender == self.repair && self.repair.motion != nil;
    NSArray *args = repairArguments(self.kind, NSBundle.mainBundle.bundleIdentifier);
    if (!args) { [self finishRepair:NO]; return; }
    // Only reset an unconfirmed entry. Input and Accessibility share a pane.
    if (statusFor(self.kind) == Allowed) {
        [self close];
        return;
    }
    if (statusFor(self.kind) != Unconfirmed ||
        (self.kind == 2 && statusFor(3) == Allowed)) {
        [self.repair cancelGesture];
        self.dropped = NO;
        [self instructions];
        [self probe];
        return;
    }
    self.visit++;
    self.arrow.hidden = YES;
    self.row.repairing = YES;
    [self instructions];
    NSTask *task = [NSTask new];
    task.launchPath = @"/usr/bin/tccutil";
    task.arguments = args;
    task.standardOutput = task.standardError = NSFileHandle.fileHandleWithNullDevice;
    NSUInteger visit = self.visit;
    __weak MeshPermissionPanel *weak = self;
    task.terminationHandler = ^(NSTask *finished) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (repairTask != finished) return;
            repairTask = nil;
            if (changedHandler) changedHandler();
            if (weak && weak == guide) {
                if (weak.visit == visit) [weak finishRepair:finished.terminationStatus == 0];
                else {
                    weak.row.repairing = NO;
                    weak.dropped = NO;
                    [weak instructions];
                }
            }
        });
    };
    repairTask = task;
    if (![task launchAndReturnError:NULL]) {
        repairTask = nil;
        [self finishRepair:NO];
        return;
    }
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC),dispatch_get_main_queue(), ^{
        if (repairTask == task && task.running) [task terminate];
    });
}
- (void)checkSoon {
    if (self.kind == 9 || !self.pid || self.completed || self.retry.valid) return;
    __weak MeshPermissionPanel *weak = self;
    self.retry = [NSTimer scheduledTimerWithTimeInterval:.25 repeats:NO block:^(__unused NSTimer *timer) {
        [weak probe];
    }];
}
- (NSButton *)button:(NSString *)label x:(CGFloat)x width:(CGFloat)w action:(SEL)action {
    MeshGuideButton *button = action == @selector(repairAccess:) ? [MeshRepairButton new] : [MeshGuideButton new];
    button.title = label;
    button.target = self;
    button.action = action;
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
    [self button:@"‹" x:7 width:30 action:@selector(back:)].toolTip = guideText(self.language,GuideBack);
    [self button:@"×" x:width-37 width:30 action:@selector(stop:)].toolTip = guideText(self.language,GuideClose);
    self.hint = [[MeshGuideHeading alloc] initWithFrame:NSZeroRect];
    self.hint.editable = self.hint.selectable = self.hint.bordered = self.hint.drawsBackground = NO;
    self.hint.frame = NSMakeRect(40,61,width-80,32);
    self.hint.maximumNumberOfLines = 2;
    self.hint.autoresizingMask = NSViewWidthSizable;
    self.hint.lineBreakMode = NSLineBreakByWordWrapping;
    self.hint.alignment = NSTextAlignmentCenter;
    self.hint.font = [NSFont systemFontOfSize:12];
    self.hint.textColor = NSColor.whiteColor;
    [surface addSubview:self.hint];
    self.row = [[MeshAppDrag alloc] initWithFrame:NSMakeRect(14,12,width-28,44)];
    self.row.autoresizingMask = NSViewWidthSizable;
    self.row.language = self.language;
    self.row.switchOnly = !dragTarget(self.kind);
    self.row.inputRetry = self.row.switchOnly && self.kind == 2 && !granularControl();
    [self instructions];
    if (!self.row.switchOnly) {
        NSMenu *menu = [[NSMenu alloc] init];
        [menu addItemWithTitle:guideText(self.language,GuideFinder)
            action:@selector(reveal:) keyEquivalent:@""].target = self;
        if (self.kind != 2 && self.kind != 3) {
            [menu addItemWithTitle:guideText(self.language,GuideRepair)
                action:@selector(repairAccess:) keyEquivalent:@""].target = self;
        }
        self.row.menu = menu;
    }
    [self.row setAccessibilityElement:YES];
    [self.row setAccessibilityRole:NSAccessibilityImageRole];
    self.row.accessibilityLabel = self.row.switchOnly ? @"Mesh Talk" : guideText(self.language,GuideShort);
    [surface addSubview:self.row];
    if (!self.row.switchOnly) {
        self.repair = (MeshRepairButton *)[self button:@"" x:width-157 width:138 action:@selector(repairAccess:)];
        self.repair.frame = NSMakeRect(width-157,20,138,28);
        self.repair.hidden = YES;
    }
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
    self.hint.shift = ^(NSPoint delta) {
        MeshPermissionPanel *panel = weak;
        if (!panel || panel != guide || panel.completed || !panel.screen) return;
        NSRect old = panel.frame;
        NSRect next = shiftedFrame(old,panel.screen.visibleFrame,delta);
        panel.offset = NSMakePoint(panel.offset.x+NSMinX(next)-NSMinX(old),panel.offset.y+NSMinY(next)-NSMinY(old));
        [panel setFrameOrigin:next.origin];
    };
    self.row.dragChanged = ^(BOOL active, BOOL attempted) {
        MeshPermissionPanel *panel = weak;
        if (!panel || panel != guide) return;
        panel.arrow.hidden = active || attempted || !panel.docked;
        if (attempted) panel.manual = NO;
        if (!active) {
            panel.dropped = attempted;
            [panel checkSoon];
            [panel.check fire];
            [panel.track fire];
        }
        [panel instructions];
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
    NSRect frame = shiftedFrame(dockFrame(window,target.visibleFrame),target.visibleFrame,self.offset);
    BOOL docked = !NSIsEmptyRect(window);
    self.row.destination = window;
    if (self.visible && NSEqualRects(frame,self.frame) && self.docked == docked) return;
    self.docked = docked;
    self.arrow.hidden = !docked || self.dropped || (self.resetDone && self.kind == 1 && !self.repairDrag) || self.row.switchOnly;
    [self setFrame:frame display:YES];
    [self instructions];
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
    self.track = [NSTimer scheduledTimerWithTimeInterval:pressed ? 1.0/60 : .1
        repeats:YES block:^(__unused NSTimer *timer) { [weak follow]; }];
}
// During launch Settings may have no window yet, then animate its bounds.
// Keep the panel offscreen until a stable sample or a bounded fallback.
// A missing sample must never detach an already docked panel.
- (BOOL)canPlace:(CGRect)bounds at:(NSTimeInterval)now {
    if (self.docked) return !CGRectIsEmpty(bounds);
    if (CGRectIsEmpty(bounds)) {
        self.candidateBounds = CGRectZero;
        return !self.visible && now >= self.placementDeadline;
    }
    if (!CGRectEqualToRect(bounds, self.candidateBounds)) {
        self.candidateBounds = bounds;
        self.candidateSince = now;
    }
    return now - self.candidateSince >= .08 || (!self.visible && now >= self.placementDeadline);
}
- (void)follow {
    static BOOL locating;
    if (locating || self.row.dragging || self.repair.press || self.completed || !self.pid) return;
    // Follow a moving window at interactive speed, then back off while stationary.
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    BOOL pressed = (NSEvent.pressedMouseButtons & 1) != 0;
    if (pressed != self.followingMouse) {
        if (!pressed) [self checkSoon];
        [self scheduleFollow:pressed];
        self.nextSample = 0;
    }
    if (!pressed && now < self.nextSample) return;
    self.nextSample = !self.docked && now < self.placementDeadline ? now : now + .4;
    locating = YES;
    pid_t pid = self.pid;
    NSUInteger visit = self.visit;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        CGRect bounds = settingsBounds(pid);
        dispatch_async(dispatch_get_main_queue(), ^{
            locating = NO;
            if (guide != self || visit != self.visit || self.row.dragging || self.repair.press || self.completed) return;
            NSTimeInterval sample = NSProcessInfo.processInfo.systemUptime;
            if ([self canPlace:bounds at:sample]) [self place:bounds];
        });
    });
}
- (void)showSuccess:(BOOL)limited {
    if (self.pointer.parentWindow) [self removeChildWindow:self.pointer];
    [self.pointer orderOut:nil];
    for (NSView *view in self.contentView.subviews.copy)
        if (view != self.hint) [view removeFromSuperview];
    NSString *format = guideText(self.language,limited ? GuideLimitedToast : GuideSuccessToast);
    self.hint.stringValue = [format stringByReplacingOccurrencesOfString:@"%@" withString:permissionName(self.language,self.kind)];
    self.hint.toolTip = nil;
    self.hint.textColor = NSColor.systemGreenColor;
    self.hint.font = [NSFont boldSystemFontOfSize:13];
    self.hint.alignment = NSTextAlignmentCenter;
    CGFloat w = self.hint.intrinsicContentSize.width+36;
    NSRect frame = NSMakeRect(NSMidX(self.frame)-w/2,MAX(NSMinY(self.screen.visibleFrame)+8,NSMinY(self.frame)-66),w,40);
    if (self.visible && !reduced()) {
        self.hint.frame = NSMakeRect(8,(NSHeight(self.frame)-20)/2,NSWidth(self.frame)-16,20);
        self.hint.autoresizingMask = NSViewWidthSizable | NSViewMinYMargin | NSViewMaxYMargin;
        [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx) {
            ctx.duration = .2;
            ctx.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
            [self.animator setFrame:frame display:YES];
        } completionHandler:nil];
    } else {
        [self setFrame:frame display:YES];
        self.hint.frame = NSMakeRect(8,10,w-16,20);
    }
    self.ignoresMouseEvents = YES;
    NSAccessibilityPostNotification(self.hint, NSAccessibilityValueChangedNotification);
}
- (void)probe {
    static BOOL checking;
    if (checking || self.completed || self.row.dragging || self.row.repairing || !self.pid || self.kind == 9) return;
    checking = YES;
    int kind = self.kind;
    NSUInteger visit = self.visit;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        unsigned status = statusFor(kind);
        BOOL allowed = status == Allowed || status == Limited;
        dispatch_async(dispatch_get_main_queue(), ^{
            checking = NO;
            if (guide != self || visit != self.visit || self.row.dragging || self.row.repairing) return;
            if (status == Unknown) return;
            if (!allowed) {
                if (!self.seenMissing) { self.seenMissing = YES; [self instructions]; }
                return;
            }
            if (!self.seenMissing) { [self close]; return; }
            self.completed = YES;
            [self.track invalidate];
            [self.check invalidate];
            [self.retry invalidate];
            if (changedHandler) changedHandler();
            [self showSuccess:status == Limited];
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2400*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                if (guide != self) return;
                if (reduced()) { [self close]; return; }
                [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx) {
                    ctx.duration = .15;
                    self.animator.alphaValue = 0;
                } completionHandler:^{ if (guide == self) [self close]; }];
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
    self.placementDeadline = NSProcessInfo.processInfo.systemUptime + 1.5;
    self.nextSample = 0;
    __weak MeshPermissionPanel *weak = self;
    [self scheduleFollow:NO];
    [self follow];
    // Local Network has no read-only grant query. Never infer it from discovery.
    if (self.kind != 9) {
        self.check = [NSTimer scheduledTimerWithTimeInterval:self.row.switchOnly ? 1.5 : .75 repeats:YES block:^(__unused NSTimer *t) { [weak probe]; }];
        [self probe];
    }
}
@end

void mesh_permission_guide(int kind, bool zh) {
    [guide close];
    if (kind < 1 || kind > 9 || !packagedApp()) return;
    guide = [[MeshPermissionPanel alloc] initWithContentRect:NSMakeRect(0,0,width,height)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    guide.kind = kind;
    guide.language = languageIndex(guideLanguage ?: (zh ? @"zh-Hans" : NSLocale.preferredLanguages.firstObject));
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
        mesh_permission_guide(kind, false);
    });
}

// Called only on the AppKit thread by a deliberate cross-app selection action.
bool mesh_open_accessibility_guide(void) {
    NSURL *url = [NSURL URLWithString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"];
    mesh_permission_guide(3, false);
    return [NSWorkspace.sharedWorkspace openURL:url];
}

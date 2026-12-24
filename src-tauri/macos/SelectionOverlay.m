#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

// Only the AppKit main queue owns the monitor, selection ticket and floating panel.
static void hideAssistant(void);
extern bool mesh_selection_unlocked(void);
extern void mesh_selection_menu_unavailable(void);
static id monitor, activation, termination;
static NSPanel *bubble;
static void prepareBubble(void);
static NSRunningApplication *source;
static NSPoint down;
static uint64_t generation;
static NSString *original;
static id element, windowRef, rangeRef;
static NSString *offeredText;
static BOOL offerNeedsReview;
static BOOL matchesOffer(NSString *text,id focus,id window,id range) {
    return (!offeredText || [offeredText isEqual:text]) && (!element || [element isEqual:focus]) &&
           (!windowRef || [windowRef isEqual:window]) && (!rangeRef || [rangeRef isEqual:range]);
}
static BOOL verifiedOffer(id focus, id range) {
    return element && rangeRef && [element isEqual:focus] && [rangeRef isEqual:range];
}
static BOOL dragging, busy;
// Keep only a pasteboard revision until the user clicks the logo.
static NSInteger copiedRevision = -1, beforeCopy = -1;
static BOOL copyOnly;
static NSDictionary *rexDraft;
typedef struct {
    pid_t pid;
    NSPoint end;
    NSInteger revision;
    BOOL rex, copyRequested;
    NSTimeInterval released;
} TerminalDrag;
static TerminalDrag terminalDrag;

static NSRunningApplication *awaitingMenuPermission;
static void watchMenus(NSRunningApplication *app);

bool mesh_selection_trusted(bool request) {
    bool granted = !request ? AXIsProcessTrusted() : AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)@{
        (__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES
    });
    if (granted) dispatch_async(dispatch_get_main_queue(), ^{
        if (monitor && awaitingMenuPermission.active && AXIsProcessTrusted())
            watchMenus(awaitingMenuPermission);
    });
    return granted;
}

static void dismiss(void) {
    ++generation;
    terminalDrag = (TerminalDrag){0};
    hideAssistant();
    [bubble orderOut:nil];
    source = nil;
    original = offeredText = nil;
    offerNeedsReview = NO;
    copiedRevision = -1;
    copyOnly = NO;
    rexDraft = nil;
    element = windowRef = rangeRef = nil;
    dragging = NO;
}

// A bubble click can navigate to Settings. An existing editor must retain its draft.
extern bool mesh_open_accessibility_guide(void);
static BOOL selectionAccess(void) {
    if (mesh_selection_trusted(false)) return YES;
    dismiss();
    if (mesh_selection_unlocked() && !mesh_open_accessibility_guide())
        mesh_selection_trusted(true);
    return NO;
}

static BOOL current(uint64_t ticket) {
    return ticket == generation && mesh_selection_unlocked() && source.active && !source.terminated && AXIsProcessTrusted();
}

static id attr(id object, NSString *name) {
    CFTypeRef result = NULL;
    if (!object || AXUIElementCopyAttributeValue((__bridge AXUIElementRef)object,
            (__bridge CFStringRef)name, &result) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(result);
}

static void shortcut(pid_t pid, CGKeyCode key) {
    for (int pressed = 1; pressed >= 0; --pressed) {
        CGEventRef e = CGEventCreateKeyboardEvent(NULL, key, pressed);
        if (!e) return;
        CGEventSetFlags(e, kCGEventFlagMaskCommand);
        CGEventPostToPid(pid, e);
        CFRelease(e);
    }
}

static void later(int ms, dispatch_block_t block) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, ms * NSEC_PER_MSEC), dispatch_get_main_queue(), block);
}

// Borrow only on explicit click or Apply. Refuse promised/unreadable and large items.
static NSArray *backup(NSPasteboard *board) {
    NSMutableArray *saved = [NSMutableArray array];
    NSUInteger remaining = 8 * 1024 * 1024;
    for (NSPasteboardItem *item in board.pasteboardItems) {
        NSPasteboardItem *copy = [NSPasteboardItem new];
        for (NSString *type in item.types) {
            NSData *data = [item dataForType:type];
            if (!data || data.length > remaining || ![copy setData:data forType:type]) return nil;
            remaining -= data.length;
        }
        [saved addObject:copy];
    }
    return saved;
}

static void restore(NSPasteboard *board, NSArray *items, NSInteger count) {
    if (board.changeCount != count) return;
    [board clearContents];
    if (items.count) [board writeObjects:items];
}

// A rejected write may only roll back the revision created by this click.
static BOOL writeCopy(NSPasteboard *board, BOOL (^write)(void)) {
    if (!board) return NO;
    NSInteger before = board.changeCount;
    NSArray *saved = backup(board);
    if (!saved || board.changeCount != before) return NO;
    NSInteger owned = [board clearContents];
    if (write()) return YES;
    restore(board,saved,owned);
    return NO;
}

static BOOL copyTypes(NSArray<NSString *> *types) {
    return [types containsObject:NSPasteboardTypeString] &&
        ![types containsObject:NSPasteboardTypeFileURL] &&
        ![types containsObject:@"org.nspasteboard.ConcealedType"] &&
        ![types containsObject:@"org.nspasteboard.TransientType"] &&
        ![types containsObject:@"org.nspasteboard.AutoGeneratedType"];
}

static NSString *readCopiedText(NSPasteboard *board, NSInteger revision) {
    if (revision < 0 || board.changeCount != revision || !copyTypes(board.types)) return nil;
    NSString *text = [board stringForType:NSPasteboardTypeString];
    if (board.changeCount != revision || text.length > 4000 || [text containsString:@"\0"] ||
        ![text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) return nil;
    return text;
}

static NSString *rexDragRange(id focus, CGPoint start, CGPoint end, CFRange *captured);
static NSDictionary *rexSnapshot(id focus);
static BOOL rexSuffix(NSDictionary *draft, NSString *text);
static BOOL rexPlain(NSString *text);
static BOOL reviewCapture;

static BOOL matchesTerminalSelection(NSString *copied, NSString *selected, NSString *estimate) {
    return copied.length && ([copied isEqual:selected] || [copied isEqual:estimate]);
}

typedef void (^ReadResult)(NSString *, id, id, id);
static void inspect(uint64_t ticket, ReadResult done) {
    if (!current(ticket)) { done(nil,nil,nil,nil); return; }
    pid_t pid = source.processIdentifier;
    BOOL terminal = copyOnly;
    BOOL locate = terminalDrag.rex && terminalDrag.pid == pid && !original;
    BOOL checkDraft = locate && !terminalDrag.copyRequested && copiedRevision < 0;
    CGFloat top = locate ? NSMaxY(NSScreen.screens.firstObject.frame) : 0;
    CGPoint start = CGPointMake(down.x,top-down.y);
    CGPoint end = CGPointMake(terminalDrag.end.x,top-terminalDrag.end.y);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
        AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app, 0.2);
        id focus = attr(app, @"AXFocusedUIElement");
        id window = terminal ? nil : attr(app, @"AXFocusedWindow");
        BOOL secure = [attr(focus, @"AXSubrole") isEqual:@"AXSecureTextField"];
        id range = secure || terminal ? nil : attr(focus, @"AXSelectedTextRange");
        id text = secure ? nil : attr(focus, @"AXSelectedText");
        NSString *estimate = nil;
        CFRange span = CFRangeMake(-1,0);
        if (locate && !secure && (![text isKindOfClass:NSString.class] || ![text length]))
            estimate = rexDragRange(focus,start,end,&span);
        NSDictionary *draft = nil;
        if (checkDraft && !secure) {
            NSString *selected = estimate ?: ([text isKindOfClass:NSString.class] ? text : nil);
            NSDictionary *snapshot = selected.length ? rexSnapshot(focus) : nil;
            if (rexSuffix(snapshot,selected)) {
                NSInteger endIndex = [snapshot[@"start"] integerValue]+[snapshot[@"text"] length];
                if (estimate ? span.location+span.length == endIndex :
                    [snapshot[@"length"] unsignedIntegerValue] == selected.length) draft = snapshot;
            }
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!current(ticket) || secure) { done(nil,nil,nil,nil); return; }
            if (checkDraft) rexDraft = draft;
            if (copiedRevision >= 0 && !original) {
                NSString *copied = readCopiedText(NSPasteboard.generalPasteboard,copiedRevision);
                reviewCapture = terminalDrag.rex && !matchesTerminalSelection(copied,text,estimate);
                copyOnly = copyOnly || ![copied isEqual:text] || (!focus && !window);
                done(copied,focus,window,range);
                return;
            }
            if ([text isKindOfClass:NSString.class] && [text length]) {
                done(text,focus,window,range);
                return;
            }
            if (estimate.length) {
                reviewCapture = YES;
                done(estimate,focus,window,nil);
                return;
            }
            if (![source.bundleIdentifier isEqual:@"com.tencent.xinWeChat"]) {
                done(nil,nil,nil,nil); return;
            }
            NSPasteboard *board = NSPasteboard.generalPasteboard;
            NSInteger before = board.changeCount;
            NSArray *saved = backup(board);
            if (!saved || board.changeCount != before || !current(ticket)) {
                done(nil,nil,nil,nil); return;
            }
            shortcut(pid, 8); // Command-C, directed only at the original WeChat process.
            later(300, ^{
                NSInteger count = board.changeCount;
                NSString *value = nil;
                if (count == before + 1 && current(ticket)) {
                    value = [board stringForType:NSPasteboardTypeString];
                    restore(board,saved,count);
                }
                done(value,focus,window,range);
            });
        });
    });
}

// AppKit coordinates are already in points, including screens left of the primary.
static NSRect panelFrame(NSPoint point, NSRect screen) {
    NSRect limits = NSInsetRect(screen, 8, 8);
    CGFloat width = MIN(500, NSWidth(limits));
    CGFloat height = MIN(354, NSHeight(limits));
    CGFloat x = point.x - 14, y = point.y - height - 14;
    if (y < NSMinY(limits) && point.y + height + 14 <= NSMaxY(limits)) y = point.y + 14;
    return NSMakeRect(MAX(NSMinX(limits), MIN(x, NSMaxX(limits)-width)),
                      MAX(NSMinY(limits), MIN(y, NSMaxY(limits)-height)), width, height);
}

extern void mesh_selection_translate(uint64_t, const char *, const char *, uint8_t, const char *);
extern bool mesh_selection_remember(const char *);
static NSDictionary *serviceOptions;
static NSString *preferredService;
static uint64_t preferenceRevision, editorRevision;
static NSString *unsavedProvider;

static NSString *providerForChoice(NSDictionary *choice) {
    return choice[@"request"][@"online"][@"purpose"][@"selection"][@"provider"] ?: @"system";
}
static void applySelection(uint64_t, NSString *, void (^)(BOOL));
static void applyRexDraft(uint64_t, NSString *, void (^)(BOOL));
static uint64_t translationID;
// Match the Rust single-flight limit per online service. Retain only the
// latest requested target in the existing panel, never a second text buffer.
static NSMutableDictionary<NSNumber *, NSString *> *onlineFlights;
static uint64_t waitingRequest;
// Theme tokens are the same space-separated HSL values as the chat popover.
// Resolve them once per theme, never while observing selections.
static NSDictionary<NSString *, NSColor *> *palette;
static void loadPalette(NSDictionary *tokens) {
    NSDictionary *fallback = @{@"popover":@"44 28% 99%",@"popover-foreground":@"172 20% 15%",
        @"background":@"44 19% 96%",@"foreground":@"172 20% 15%",@"muted":@"44 14% 92%",
        @"muted-foreground":@"168 10% 37%",@"border":@"44 12% 83%",@"primary":@"163 43% 30%",
        @"primary-foreground":@"0 0% 100%",@"accent":@"157 14% 87%"};
    NSMutableDictionary *colors = [NSMutableDictionary dictionary];
    for (NSString *key in fallback) {
        NSString *value = tokens[key];
        double h, saturation, light;
        if (![value isKindOfClass:NSString.class] ||
            sscanf(value.UTF8String,"%lf %lf%% %lf%%",&h,&saturation,&light) != 3 ||
            !(h >= 0 && h <= 360 && saturation >= 0 && saturation <= 100 && light >= 0 && light <= 100))
            sscanf([fallback[key] UTF8String],"%lf %lf%% %lf%%",&h,&saturation,&light);
        light /= 100;
        double brightness = light + saturation/100 * MIN(light,1-light);
        colors[key] = [NSColor colorWithHue:h/360 saturation:brightness ? 2*(1-light/brightness) : 0
            brightness:brightness alpha:1];
    }
    palette = colors;
}

static void drawControl(NSButton *button, BOOL primary, BOOL menu, BOOL plain) {
    NSRect rect = NSInsetRect(button.bounds,0.5,0.5);
    NSBezierPath *shape = [NSBezierPath bezierPathWithRoundedRect:rect xRadius:7 yRadius:7];
    NSColor *fill = palette[primary ? @"primary" : menu ? @"background" : @"muted"];
    if (button.highlighted) fill = [fill blendedColorWithFraction:0.16 ofColor:palette[@"foreground"]];
    if (!plain || button.highlighted) {
        [[fill colorWithAlphaComponent:button.enabled ? 1 : 0.42] setFill];
        [shape fill];
    }
    if (menu || button.window.firstResponder == button) {
        [palette[button.window.firstResponder == button ? @"primary" : @"border"] setStroke];
        [shape stroke];
    }
    NSColor *ink = palette[primary ? @"primary-foreground" : @"popover-foreground"];
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.alignment = menu ? NSTextAlignmentLeft : NSTextAlignmentCenter;
    style.lineBreakMode = NSLineBreakByTruncatingTail;
    NSDictionary *attrs = @{NSFontAttributeName:button.font,
        NSForegroundColorAttributeName:[ink colorWithAlphaComponent:button.enabled ? 1 : 0.65],
        NSParagraphStyleAttributeName:style};
    CGFloat height = ceil([button.title sizeWithAttributes:attrs].height);
    NSRect line = NSMakeRect(menu ? 10 : 0,floor(NSMidY(rect)-height/2),NSWidth(rect)-(menu ? 36 : 0),height);
    [button.title drawInRect:line withAttributes:attrs];
    if (menu) {
        CGFloat x=NSMaxX(rect)-14, y=NSMidY(rect);
        NSBezierPath *arrow=[NSBezierPath bezierPath];
        [arrow moveToPoint:NSMakePoint(x-3.5,y-1.5)];
        [arrow lineToPoint:NSMakePoint(x,y+2)];
        [arrow lineToPoint:NSMakePoint(x+3.5,y-1.5)];
        arrow.lineWidth=1.5;
        [palette[@"muted-foreground"] setStroke];
        [arrow stroke];
    }
}
@interface MeshTranslationButton : NSButton
@property BOOL primary;
@property BOOL plain;
@end
@implementation MeshTranslationButton
- (void)drawRect:(NSRect)rect { drawControl(self,self.primary,NO,self.plain); }
@end
@interface MeshTranslationMenu : NSPopUpButton
@end
@implementation MeshTranslationMenu
- (id)accessibilityValue { return self.selectedItem.toolTip ?: self.title; }
- (BOOL)becomeFirstResponder {
    if (![super becomeFirstResponder]) return NO;
    // Space opens the native menu, whose rows have the full title, independent of the compact control.
    [self setAccessibilityHelp:self.selectedItem.toolTip ?: self.title];
    return YES;
}
- (void)drawRect:(NSRect)rect { drawControl(self,NO,YES,NO); }
@end

static NSString *replacementText(NSString *sourceText, NSString *result) {
    NSCharacterSet *ws = NSCharacterSet.whitespaceCharacterSet;
    NSCharacterSet *letters = ws.invertedSet;
    NSRange first = [sourceText rangeOfCharacterFromSet:letters];
    NSRange last = [sourceText rangeOfCharacterFromSet:letters options:NSBackwardsSearch];
    if (first.location == NSNotFound) return @"";
    return [NSString stringWithFormat:@"%@%@%@", [sourceText substringToIndex:first.location],
        [result stringByTrimmingCharactersInSet:ws], [sourceText substringFromIndex:NSMaxRange(last)]];
}

static BOOL chinese(void) {
    return [NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"];
}
static NSString *label(NSString *en, NSString *zh) { return chinese() ? zh : en; }

@interface MeshSelectionPanel : NSPanel <NSTextViewDelegate>
@property(nonatomic,strong) NSTextView *inputView, *resultView;
@property(nonatomic,strong) NSPopUpButton *language, *service;
@property(nonatomic,strong) NSButton *retrySave, *runButton, *applyButton, *clipboardButton;
@property(nonatomic,strong) NSTextField *statusLine, *sourceLabel;
@property(nonatomic) NSTimeInterval started, lastInteraction;
@property(nonatomic) BOOL pendingReview, download, edited, resultEdited, interruptedTranslation, suspended, replacingSelection;
@property(nonatomic,copy) NSString *previousDraft;
@property(nonatomic) BOOL confirmingReplacement;
- (void)replace:(id)sender;
@property(nonatomic,strong) NSButton *draftButton, *discardButton, *keepButton;
@property(nonatomic,strong) NSTextField *shortcuts, *heading, *resultLabel;
@property(nonatomic) uint64_t ticket;
@end

static MeshSelectionPanel *assistant;
static NSPoint anchor;

@implementation MeshSelectionPanel
- (void)showSelectionStatus:(NSString *)text {
    self.statusLine.stringValue = text ?: @"";
    self.statusLine.toolTip = text.length ? text : nil;
    [self.statusLine setAccessibilityValue:text ?: @""];
    [self.runButton setAccessibilityHelp:text ?: @""];
}
- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return NO; }
- (void)keepEditing:(id)sender {
    if (!self.keepButton.hidden) {
        self.retrySave.enabled = YES;
        self.inputView.editable = YES;
        self.resultView.editable = YES;
        self.service.enabled = YES;
        self.language.enabled = self.service.selectedItem.tag != -1;
        self.runButton.enabled = self.inputView.string.length && self.service.selectedItem.tag != -1;
    }
    self.confirmingReplacement = NO;
    self.keepButton.hidden = self.discardButton.hidden = YES;
    self.clipboardButton.hidden = NO;
    self.shortcuts.hidden = self.previousDraft.length > 0;
    self.draftButton.hidden = !self.shortcuts.hidden;
    [self updateButtons];
    [self makeFirstResponder:self.resultView];
}
- (void)discardEdits:(id)sender {
    if (!self.confirmingReplacement) { dismiss(); return; }
    [self keepEditing:nil];
    [self replace:self.discardButton];
}
- (void)cancelOperation:(id)sender {
    if ((!self.edited && !self.previousDraft.length) || !mesh_selection_unlocked()) { dismiss(); return; }
    if (!self.keepButton.hidden) { [self keepEditing:nil]; return; }
    if (!self.runButton.enabled && self.inputView.string.length && self.service.selectedItem.tag != -1)
        [self showSelectionStatus:label(@"Translation stopped. Press Translate to retry.",@"翻译已停止，请点击翻译重试。")];
    ++translationID;
    waitingRequest = 0;
    self.inputView.editable = self.resultView.editable = NO;
    self.retrySave.enabled = self.service.enabled = self.language.enabled = self.runButton.enabled = NO;
    self.discardButton.title = label(@"Discard edits and close",@"舍弃编辑并关闭");
    self.shortcuts.hidden = self.draftButton.hidden = self.applyButton.hidden = self.clipboardButton.hidden = YES;
    self.keepButton.hidden = self.discardButton.hidden = NO;
    [self makeFirstResponder:self.keepButton];
}
- (NSButton *)action:(NSString *)title selector:(SEL)selector frame:(NSRect)frame {
    MeshTranslationButton *b = [[MeshTranslationButton alloc] initWithFrame:frame];
    b.title = title;
    b.target = self;
    b.action = selector;
    b.bordered = NO;
    b.primary = selector == @selector(replace:);
    b.plain = selector == @selector(cancelOperation:);
    b.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    [self.contentView addSubview:b];
    return b;
}
- (NSTextField *)caption:(NSString *)value frame:(NSRect)frame {
    NSTextField *caption = [NSTextField labelWithString:value];
    caption.frame = frame;
    caption.textColor = palette[@"muted-foreground"];
    caption.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    [self.contentView addSubview:caption];
    return caption;
}
- (NSTextView *)editor:(NSRect)frame name:(NSString *)name {
    NSView *card = [[NSView alloc] initWithFrame:frame];
    card.identifier = @"editor-card";
    card.wantsLayer = YES;
    card.layer.backgroundColor = palette[@"background"].CGColor;
    card.layer.cornerRadius = 9;
    card.layer.borderWidth = 0.6;
    card.layer.borderColor = palette[@"border"].CGColor;
    [self.contentView addSubview:card];
    NSRect area = NSInsetRect(frame, 9, 5);
    area.size.height -= 21;
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:area];
    scroll.drawsBackground = NO;
    scroll.hasVerticalScroller = YES;
    scroll.autohidesScrollers = YES;
    scroll.wantsLayer = YES;
    scroll.layer.cornerRadius = 9;
    NSTextView *view = [[NSTextView alloc] initWithFrame:NSMakeRect(0,0,scroll.contentSize.width,scroll.contentSize.height)];
    view.autoresizingMask = NSViewWidthSizable;
    view.verticallyResizable = YES;
    view.horizontallyResizable = NO;
    view.textContainer.widthTracksTextView = YES;
    view.textContainerInset = NSMakeSize(2,3);
    view.drawsBackground = NO;
    view.textColor = palette[@"foreground"];
    view.insertionPointColor = palette[@"primary"];
    view.richText = NO;
    view.font = [NSFont systemFontOfSize:15];
    view.automaticQuoteSubstitutionEnabled = NO;
    view.automaticDashSubstitutionEnabled = NO;
    view.delegate = self;
    [view setAccessibilityLabel:name];
    scroll.documentView = view;
    [self.contentView addSubview:scroll];
    return view;
}
- (instancetype)init {
    self = [super initWithContentRect:NSMakeRect(0,0,500,354)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    if (!self) return nil;
    self.identifier = @"mesh-selection";
    self.level = NSPopUpMenuWindowLevel;
    self.floatingPanel = YES;
    self.hidesOnDeactivate = NO;
    self.releasedWhenClosed = NO;
    self.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    self.backgroundColor = NSColor.clearColor;
    self.opaque = NO;
    self.hasShadow = YES;
    self.movableByWindowBackground = YES;
    if (!palette) loadPalette(nil);
    if (@available(macOS 10.14, *)) self.appearance = [NSAppearance appearanceNamed:
        [serviceOptions[@"palette"][@"dark"] boolValue] ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    NSView *surface = self.contentView;
    surface.wantsLayer = YES;
    surface.layer.backgroundColor = palette[@"popover"].CGColor;
    surface.layer.cornerRadius = 13;
    surface.layer.masksToBounds = YES;
    surface.layer.borderWidth = 1;
    surface.layer.borderColor = palette[@"border"].CGColor;
    self.title = label(@"Mesh Talk Translation", @"Mesh Talk 翻译");
    NSImageView *logo = [[NSImageView alloc] initWithFrame:NSMakeRect(14,315,26,26)];
    logo.image = NSApp.applicationIconImage;
    [surface addSubview:logo];
    NSTextField *title = [self caption:label(@"Translate",@"翻译") frame:NSMakeRect(47,317,130,21)];
    _heading = title;
    _retrySave = [self action:label(@"Unsaved · Retry",@"未保存 · 重试") selector:@selector(saveService:) frame:NSMakeRect(44,313,130,30)];
    _retrySave.hidden = YES;
    title.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
    title.textColor = palette[@"popover-foreground"];
    NSButton *close = [self action:@"×" selector:@selector(cancelOperation:) frame:NSMakeRect(460,314,28,28)];
    close.font = [NSFont systemFontOfSize:20];
    close.toolTip = label(@"Close (Esc)",@"关闭 (Esc)");
    [close setAccessibilityLabel:close.toolTip];
    _service = [[MeshTranslationMenu alloc] initWithFrame:NSMakeRect(180,313,270,30) pullsDown:NO];
    _service.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
    _service.target = self;
    _service.action = @selector(changeService:);
    [_service setAccessibilityLabel:label(@"Translation service",@"翻译服务")];
    [surface addSubview:_service];
    [self caption:label(@"Auto-detect    →",@"自动检测    →") frame:NSMakeRect(17,278,110,18)];
    _language = [[MeshTranslationMenu alloc] initWithFrame:NSMakeRect(126,272,220,30) pullsDown:NO];
    _language.font = _service.font;
    [_language setAccessibilityLabel:label(@"Target language",@"目标语言")];
    _language.target = self;
    _language.action = @selector(changeTarget:);
    [surface addSubview:_language];
    _runButton = [self action:label(@"Translate  ↩",@"翻译  ↩") selector:@selector(run:) frame:NSMakeRect(356,272,130,30)];
    _inputView = [self editor:NSMakeRect(14,164,472,96) name:label(@"Source",@"原文")];
    _sourceLabel = [self caption:@"" frame:NSMakeRect(27,235,410,17)];
    _resultView = [self editor:NSMakeRect(14,56,472,98) name:label(@"Translation",@"译文")];
    _resultLabel = [self caption:label(@"Translation",@"译文") frame:NSMakeRect(27,129,88,17)];
    _resultLabel.textColor = palette[@"primary"];
    _statusLine = [self caption:@"" frame:NSMakeRect(119,129,353,17)];
    _statusLine.selectable = YES;
    _statusLine.refusesFirstResponder = NO;
    [_statusLine setAccessibilityLabel:label(@"Translation status",@"翻译状态")];
    _statusLine.alignment = NSTextAlignmentRight;
    _statusLine.lineBreakMode = NSLineBreakByTruncatingTail;
    _keepButton = [self action:label(@"Keep editing",@"继续编辑") selector:@selector(keepEditing:) frame:NSMakeRect(14,12,210,32)];
    _discardButton = [self action:label(@"Discard edits and close",@"舍弃编辑并关闭") selector:@selector(discardEdits:) frame:NSMakeRect(230,12,256,32)];
    _keepButton.hidden = _discardButton.hidden = YES;
    _draftButton = [self action:label(@"Copy previous edit",@"复制上次编辑") selector:@selector(copyResult:) frame:NSMakeRect(14,12,190,32)];
    _draftButton.hidden = YES;
    _shortcuts = [self caption:label(@"Source ↩ Translate · ⇧↩ Line",@"原文 ↩ 翻译 · ⇧↩ 换行") frame:NSMakeRect(16,19,190,17)];
    _clipboardButton = [self action:label(@"Copy  ⌘↩",@"复制  ⌘↩") selector:@selector(copyResult:) frame:NSMakeRect(214,12,94,32)];
    _applyButton = [self action:label(@"Translate & Replace",@"翻译并替换") selector:@selector(replace:) frame:NSMakeRect(318,12,168,32)];
    _applyButton.toolTip = label(@"Replace the original selection (⌥↩)",@"替换原选区 (⌥↩)");
    return self;
}
- (void)refreshColors {
    if (@available(macOS 10.14, *)) self.appearance = [NSAppearance appearanceNamed:
        [serviceOptions[@"palette"][@"dark"] boolValue] ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    self.contentView.layer.backgroundColor = palette[@"popover"].CGColor;
    self.contentView.layer.borderColor = palette[@"border"].CGColor;
    for (NSView *view in self.contentView.subviews) {
        if ([view.identifier isEqual:@"editor-card"]) {
            view.layer.backgroundColor = palette[@"background"].CGColor;
            view.layer.borderColor = palette[@"border"].CGColor;
        } else if ([view isKindOfClass:NSTextField.class]) {
            ((NSTextField *)view).textColor = palette[view == self.heading ? @"popover-foreground" :
                view == self.resultLabel ? @"primary" : @"muted-foreground"];
        }
        view.needsDisplay = YES;
    }
    for (NSTextView *editor in @[self.inputView,self.resultView]) {
        editor.textColor = palette[@"foreground"];
        editor.insertionPointColor = palette[@"primary"];
    }
}
- (void)sendEvent:(NSEvent *)event {
    if (event.type == NSEventTypeKeyDown || event.type == NSEventTypeLeftMouseDown ||
        event.type == NSEventTypeScrollWheel)
        self.lastInteraction = NSProcessInfo.processInfo.systemUptime;
    BOOL editing = [self.firstResponder isKindOfClass:NSTextView.class];
    if (event.type == NSEventTypeKeyDown && (!editing || ![(NSTextView *)self.firstResponder hasMarkedText])) {
        if (event.keyCode == 53) { [self cancelOperation:nil]; return; }
        if (editing && (event.keyCode == 36 || event.keyCode == 76)) {
            if (!self.keepButton.hidden) return;
            if (event.modifierFlags & NSEventModifierFlagCommand) [self.clipboardButton performClick:nil];
            else if (event.modifierFlags & NSEventModifierFlagOption) [self.applyButton performClick:nil];
            else if (self.firstResponder == self.resultView || (event.modifierFlags & NSEventModifierFlagShift)) [(NSTextView *)self.firstResponder insertNewline:nil];
            else [self.runButton performClick:nil];
            return;
        }
    }
    [super sendEvent:event];
}
- (void)updateButtons {
    if (self.previousDraft.length >= 32000 && self.resultEdited) {
        self.sourceLabel.stringValue = label(@"Edits full. Copy both drafts and reopen to translate.",@"编辑记录已满，请复制两份草稿后重新打开翻译。");
        [self.inputView setAccessibilityHelp:self.sourceLabel.stringValue];
        [self.service setAccessibilityHelp:self.sourceLabel.stringValue];
        [self.language setAccessibilityHelp:self.sourceLabel.stringValue];
    }
    if (!self.keepButton.hidden || (self.previousDraft.length >= 32000 && self.resultEdited)) {
        // Keep both drafts available, but stop operations that would evict an edit.
        self.inputView.editable = NO;
        self.service.enabled = self.language.enabled = self.runButton.enabled = NO;
    }
    self.clipboardButton.enabled = self.resultView.string.length > 0;
    self.applyButton.hidden = !self.keepButton.hidden || (copyOnly && !rexDraft);
    BOOL editable = !copyOnly || (rexDraft && [self.inputView.string isEqual:original] && rexPlain(self.resultView.string));
    self.applyButton.enabled = self.service.selectedItem.tag != -1 && editable && self.clipboardButton.enabled && original &&
        [self.resultView.string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length &&
        ![self.resultView.string isEqual:original] && self.resultView.string.length <= 4000;
}
- (void)loadLanguages {
    self.service.toolTip = self.service.selectedItem.toolTip ?: self.service.title;
    [self.service setAccessibilityHelp:self.service.toolTip];
    NSString *previous = self.language.selectedItem.representedObject;
    [self.language removeAllItems];
    NSArray *base = @[@"en",@"zh-Hans",@"zh-Hant",@"ja",@"ko",@"es",@"pt"];
    [self.language addItemsWithTitles:@[@"English",@"简体中文",@"繁體中文",@"日本語",@"한국어",@"Español",@"Português"]];
    for (NSUInteger i=0;i<base.count;i++) [self.language itemAtIndex:i].representedObject = base[i];
    if (self.service.indexOfSelectedItem > 0) {
        NSDictionary *languages = serviceOptions[@"languages"];
        for (NSString *code in [languages.allKeys sortedArrayUsingSelector:@selector(compare:)]) {
            if ([base containsObject:code]) continue;
            NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:languages[code] action:nil keyEquivalent:@""];
            item.representedObject = code;
            [self.language.menu addItem:item];
        }
    }
    NSInteger index = [self.language indexOfItemWithRepresentedObject:previous];
    [self.language selectItemAtIndex:index < 0 ? 0 : index];
    for (NSMenuItem *item in self.language.itemArray) {
        item.toolTip = [NSString stringWithFormat:@"%@ · %@", item.title, item.representedObject];
        [item setAccessibilityLabel:item.toolTip];
    }
    [self.language setAccessibilityHelp:self.language.selectedItem.toolTip];
}
- (void)loadServices {
    [self.service removeAllItems];
    [self.service addItemWithTitle:label(@"Apple · On device",@"Apple · 本机翻译")];
    for (NSDictionary *choice in serviceOptions[@"choices"]) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:choice[@"label"] action:nil keyEquivalent:@""];
        item.representedObject = choice;
        item.toolTip = [NSString stringWithFormat:@"%@ · %@",choice[@"label"],choice[@"host"]];
        if (![choice[@"label"] isEqual:choice[@"host"]]) {
            item.title = [NSString stringWithFormat:@"%ld · %@ · %@", (long)self.service.numberOfItems, choice[@"host"], choice[@"label"]];
        }
        item.toolTip = item.title;
        [item setAccessibilityLabel:item.title];
        [self.service.menu addItem:item];
    }
    [self.service selectItemAtIndex:0];
    for (NSMenuItem *item in self.service.itemArray) {
        if ([providerForChoice(item.representedObject) isEqual:preferredService]) {
            [self.service selectItem:item];
            break;
        }
    }
    [self loadLanguages];
}
- (void)changeService:(id)sender {
    if (!self.keepButton.hidden) return;
    if (self.service.selectedItem.tag == -1) return;
    if (self.service.lastItem.tag == -1) [self.service removeItemAtIndex:self.service.numberOfItems-1];
    self.language.enabled = YES;
    [self loadLanguages];
    [self changeTarget:sender];
    [self saveService:sender];
}
- (void)saveService:(id)sender {
    if (self.ticket != generation || !mesh_selection_unlocked() || self.service.selectedItem.tag == -1) return;
    if (self.firstResponder == self.retrySave) [self makeFirstResponder:self.service];
    self.heading.hidden = NO;
    self.retrySave.hidden = YES;
    NSDictionary *choice = self.service.selectedItem.representedObject;
    NSString *provider = providerForChoice(choice);
    unsavedProvider = nil;
    NSDictionary *identity = [serviceOptions[@"choices"] firstObject][@"request"];
    if (!identity[@"owner"] || !identity[@"account"]) return;
    NSDictionary *payload = @{@"owner":identity[@"owner"], @"account":identity[@"account"],
        @"selection":@{@"provider":provider,
            @"revision":choice[@"request"][@"online"][@"relay_revision"] ?: NSNull.null}};
    NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    NSString *json = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    if (!json) return;
    // Order rapid changes without waiting for profile I/O on the main thread.
    static dispatch_queue_t writer;
    if (!writer) writer = dispatch_queue_create("mesh.selection.preference", DISPATCH_QUEUE_SERIAL);
    self.heading.stringValue = label(@"Translate",@"翻译");
    self.heading.toolTip = nil;
    [self.heading setAccessibilityHelp:nil];
    uint64_t revision = ++preferenceRevision;
    uint64_t editor = editorRevision;
    NSString *scope = serviceOptions[@"scope"];
    dispatch_async(writer, ^{
        BOOL saved = mesh_selection_remember(json.UTF8String);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (![scope isEqual:serviceOptions[@"scope"]]) return;
            if (choice && ![serviceOptions[@"choices"] containsObject:choice]) return;
            if (saved) {
                // The serial writer establishes the rollback value even when a newer save is pending.
                NSMutableDictionary *updated = [serviceOptions mutableCopy];
                updated[@"preferred"] = provider;
                serviceOptions = updated;
                preferredService = provider;
                if (bubble.visible) prepareBubble();
                return;
            }
            if (revision != preferenceRevision) return;
            unsavedProvider = provider;
            if (editor != editorRevision && (self.visible || self.suspended)) {
                self.heading.stringValue = label(@"Save failed",@"保存失败");
                self.heading.toolTip = label(@"Select the service again to retry saving.",@"请重新选择服务以重试保存。");
                [self.heading setAccessibilityHelp:self.heading.toolTip];
            }
            if (bubble.visible) prepareBubble();
            if (editor == editorRevision && (self.visible || self.suspended)) {
                self.heading.stringValue = label(@"Service unsaved",@"服务未保存");
                self.heading.hidden = YES;
                self.retrySave.hidden = NO;
                [self.retrySave setAccessibilityLabel:label(@"Service unsaved. Retry saving service",@"服务未保存。重试保存服务")];
                NSAccessibilityPostNotification(self.retrySave, NSAccessibilityLayoutChangedNotification);
            }
        });
    });
}
- (void)resetTranslation {
    if (self.resultEdited && self.previousDraft.length >= 32000) {
        [self updateButtons];
        return;
    }
    if (self.resultEdited && self.resultView.string.length) {
        if (self.previousDraft.length) {
            self.previousDraft = [self.previousDraft stringByAppendingFormat:@"\n\n——\n\n%@",self.resultView.string];
            self.draftButton.title = label(@"Copy all previous edits",@"复制全部历史编辑");
        } else self.previousDraft = self.resultView.string;
        if (self.previousDraft.length >= 32000) {
            self.draftButton.title = label(@"Edits full · Copy all",@"记录已满 · 复制全部");
        }
        self.draftButton.hidden = NO;
        self.shortcuts.hidden = YES;
    }
    self.resultEdited = NO;
    ++translationID;
    waitingRequest = 0;
    self.download = NO;
    self.sourceLabel.stringValue = [NSString stringWithFormat:label(@"Source    %lu chars",@"原文    %lu 字符"),(unsigned long)self.inputView.string.length];
    self.runButton.title = label(@"Translate  ↩",@"翻译  ↩");
    self.runButton.enabled = self.service.selectedItem.tag != -1 && self.inputView.string.length > 0;
    self.resultView.string = @"";
    NSDictionary *choice = self.service.selectedItem.representedObject;
    [self showSelectionStatus:choice ? [NSString stringWithFormat:label(@"Service · %@",@"翻译服务 · %@"),choice[@"host"]] : @""];
    [self updateButtons];
}
- (void)textDidChange:(NSNotification *)note {
    if (note.object == self.inputView) [self resetTranslation];
    else {
        ++translationID;
        self.resultEdited = YES;
        self.download = NO;
        self.runButton.title = label(@"Translate  ↩",@"翻译  ↩");
        waitingRequest = 0;
        [self showSelectionStatus:@""];
        self.runButton.enabled = self.service.selectedItem.tag != -1 && self.inputView.string.length > 0;
        [self updateButtons];
    }
    self.edited = YES;
    self.lastInteraction = NSProcessInfo.processInfo.systemUptime;
}
- (void)changeTarget:(id)sender {
    if (!self.keepButton.hidden) return;
    [self.language setAccessibilityHelp:self.language.selectedItem.toolTip];
    [self resetTranslation];
    if (!self.pendingReview) [self run:nil];
    else [self showSelectionStatus:label(@"Check text, then press Translate",@"请核对原文后点击翻译")];
 }
- (void)run:(id)sender {
    if (!self.keepButton.hidden || (self.resultEdited && self.previousDraft.length >= 32000) || !self.runButton.enabled || self.ticket != generation || !mesh_selection_unlocked()) return;
    self.pendingReview = NO;
    BOOL prepare = self.download;
    [self resetTranslation];
    if (self.inputView.string.length > 4000) {
        [self showSelectionStatus:label(@"Select up to 4,000 characters",@"请选择不超过 4000 字的内容")];
        return;
    }
    NSString *service = nil;
    if (self.service.indexOfSelectedItem != 0) {
        NSDictionary *choice = self.service.selectedItem.representedObject;
        if (!choice[@"request"] || prepare) return;
        NSData *data = [NSJSONSerialization dataWithJSONObject:choice[@"request"] options:0 error:nil];
        service = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        if (!service) return;
    }
    self.runButton.enabled = NO;
    self.started = NSProcessInfo.processInfo.systemUptime;
    NSDictionary *choice = self.service.selectedItem.representedObject;
    [self showSelectionStatus:service ? [NSString stringWithFormat:label(@"Translating · %@",@"翻译中 · %@"),choice[@"host"]] : label(@"Translating…",@"翻译中…")];
    if (service) {
        NSString *provider = providerForChoice(choice);
        if (!onlineFlights) onlineFlights = [NSMutableDictionary dictionary];
        if ([onlineFlights.allValues containsObject:provider]) {
            waitingRequest = translationID;
            return;
        }
        onlineFlights[@(translationID)] = provider;
    }
    NSString *target = self.language.selectedItem.representedObject;
    mesh_selection_translate(translationID,self.inputView.string.UTF8String,target.UTF8String,prepare ? 2 : 0,service.UTF8String);
}
- (void)copyResult:(id)sender {
    NSString *value = sender == self.draftButton ? self.previousDraft : self.resultView.string;
    if (!value.length || self.ticket != generation || !mesh_selection_unlocked()) return;
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    NSPasteboardItem *item = [NSPasteboardItem new];
    BOOL copied = NO;
    if ([item setString:value forType:NSPasteboardTypeString] && pb) {
        copied = writeCopy(pb, ^BOOL{ return [pb writeObjects:@[item]]; });
    }
    if (sender == self.draftButton) {
        [self showSelectionStatus:copied ? label(@"Previous edits copied",@"已复制历史编辑") :
            label(@"Could not copy previous edits. Retry here.",@"未能复制历史编辑，请在此重试。")];
    } else [self showSelectionStatus:copied ? label(@"Copied",@"已复制") :
        label(@"Copy failed. Select the result and try again.",@"复制失败，请选中结果后重试。")];
    NSAccessibilityPostNotificationWithUserInfo(self, NSAccessibilityAnnouncementRequestedNotification,
        @{NSAccessibilityAnnouncementKey:self.statusLine.stringValue,
          NSAccessibilityPriorityKey:@(NSAccessibilityPriorityMedium)});
}
- (BOOL)canReplaceSelection {
    if (mesh_selection_trusted(false)) return YES;
    // Retire the selection, not the editable result. Permission restoration
    // requires a fresh selection before another write can be attempted.
    copyOnly = YES;
    rexDraft = nil;
    element = windowRef = rangeRef = nil;
    [self updateButtons];
    [self showSelectionStatus:label(@"Accessibility off. Use Copy.",@"辅助功能权限已关闭，请手动复制")];
    return NO;
}
- (void)replace:(id)sender {
    if (!self.keepButton.hidden || !self.applyButton.enabled || self.ticket != generation || !mesh_selection_unlocked()) return;
    if (![self canReplaceSelection]) return;
    if (!source.active) {
        [self showSelectionStatus:label(@"Source changed. Use Copy.",@"来源已变化，请手动复制")];
        return;
    }
    if (self.previousDraft.length && sender != self.discardButton) {
        if (self.keepButton.hidden) {
            [self cancelOperation:nil];
            self.confirmingReplacement = YES;
            self.discardButton.title = label(@"Replace and discard prior edits",@"替换并舍弃之前的编辑");
        }
        return;
    }
    uint64_t ticket = self.ticket;
    [self orderOut:nil];
    BOOL terminal = rexDraft != nil;
    self.replacingSelection = !terminal;
    void (^complete)(BOOL) = ^(BOOL ok) {
        if (ticket == generation) self.replacingSelection = NO;
        if (!ok && ticket == generation && source.active && mesh_selection_unlocked()) {
            if (![self canReplaceSelection]) {
                [self makeKeyAndOrderFront:nil];
                return;
            }
            if (terminal) {
                rexDraft = nil;
                [self updateButtons];
            }
            [self showSelectionStatus:terminal ?
                label(@"Check terminal input. Use Copy.",@"请检查终端输入，必要时手动复制") :
                label(@"Check selection or use Copy",@"请确认选区或手动复制")];
            [self makeKeyAndOrderFront:nil];
        }
    };
    NSString *value = replacementText(original,self.resultView.string);
    if (terminal) applyRexDraft(ticket,value,complete);
    else applySelection(ticket,value,complete);
}
@end

void mesh_selection_translated(uint64_t request, int status, const char *result) {
    NSString *text = [NSString stringWithUTF8String:result];
    dispatch_async(dispatch_get_main_queue(), ^{
        NSString *finished = onlineFlights[@(request)];
        [onlineFlights removeObjectForKey:@(request)];
        if (!assistant.visible || assistant.ticket != generation || !mesh_selection_unlocked()) return;
        if (waitingRequest == translationID && [finished isEqual:providerForChoice(assistant.service.selectedItem.representedObject)]) {
            assistant.runButton.enabled = YES;
            [assistant run:nil];
            return;
        }
        if (request != translationID) return;
        assistant.runButton.enabled = YES;
        if (!status) {
            assistant.resultView.string = text;
            [assistant showSelectionStatus:[NSString stringWithFormat:@"✓  %@   ·   %.2f s", assistant.service.title, NSProcessInfo.processInfo.systemUptime - assistant.started]];
        } else if (status == 2 && assistant.service.indexOfSelectedItem == 0) {
            assistant.download = YES;
            assistant.runButton.title = label(@"Download",@"下载语言包");
            [assistant showSelectionStatus:label(@"Language pack needed",@"需要下载语言包")];
        } else {
            [assistant showSelectionStatus:status == 1 ? label(@"Choose another language",@"请选择其他目标语言") :
                label(@"Translation unavailable",@"翻译暂不可用")];
        }
        [assistant updateButtons];
    });
}

static void hideAssistant(void) {
    ++editorRevision;
    if (!assistant) return;
    assistant.keepButton.hidden = assistant.discardButton.hidden = YES;
    assistant.clipboardButton.hidden = NO;
    assistant.heading.hidden = NO;
    assistant.retrySave.hidden = YES;
    assistant.retrySave.enabled = YES;
    assistant.heading.stringValue = label(@"Translate",@"翻译");
    assistant.heading.toolTip = nil;
    [assistant.heading setAccessibilityHelp:nil];
    assistant.confirmingReplacement = NO;
    assistant.previousDraft = nil;
    assistant.replacingSelection = assistant.resultEdited = assistant.interruptedTranslation = assistant.suspended = assistant.edited = NO;
    assistant.draftButton.title = label(@"Copy previous edit",@"复制上次编辑");
    assistant.draftButton.hidden = YES;
    assistant.shortcuts.hidden = NO;
    ++translationID;
    [assistant orderOut:nil];
    assistant.inputView.string = @"";
    assistant.resultView.string = @"";
    [assistant.inputView.undoManager removeAllActions];
    [assistant.resultView.undoManager removeAllActions];
}

// Keep a single deadline per presentation. Typing never creates extra timers.
static void expireAssistant(uint64_t ticket) {
    if (ticket != generation || !assistant.visible) return;
    NSTimeInterval remaining = 120 - (NSProcessInfo.processInfo.systemUptime - assistant.lastInteraction);
    if (!mesh_selection_unlocked()) { dismiss(); return; }
    // An explicit edit belongs to this open panel. Lock, dismissal, a new
    // selection and disabling the monitor still clear both editors immediately.
    if (assistant.edited) return;
    if (remaining <= 0) { dismiss(); return; }
    later((int)ceil(remaining * 1000), ^{ expireAssistant(ticket); });
}

static void prepareAssistant(BOOL localOnly, BOOL reading) {
    ++editorRevision;
    if (!assistant) assistant = [MeshSelectionPanel new];
    assistant.applyButton.hidden = copyOnly;
    [assistant.inputView setAccessibilityHelp:nil];
    if (unsavedProvider) {
        assistant.heading.stringValue = label(@"Save failed",@"保存失败");
        assistant.heading.toolTip = label(@"Select the service again to retry saving.",@"请重新选择服务以重试保存。");
        [assistant.heading setAccessibilityHelp:assistant.heading.toolTip];
    }
    [assistant loadServices];
    // Option-click is the explicit local-only shortcut. Preserve the saved menu choice.
    if (localOnly) {
        [assistant.service selectItemAtIndex:0];
        [assistant loadLanguages];
    }
    assistant.ticket = generation;
    assistant.edited = NO;
    if (reading) {
        assistant.inputView.editable = assistant.resultView.editable = NO;
        assistant.language.enabled = assistant.service.enabled = NO;
        assistant.inputView.string = @"";
        [assistant resetTranslation];
        [assistant showSelectionStatus:label(@"Reading selection…",@"正在读取选区…")];
    }
    NSScreen *screen = bubble.screen ?: NSScreen.mainScreen;
    for (NSScreen *candidate in NSScreen.screens)
        if (NSPointInRect(anchor,candidate.frame)) { screen = candidate; break; }
    NSRect frame = panelFrame(anchor,screen.visibleFrame);
    [assistant setFrame:frame display:NO];
    // All controls use a 500 x 354 design space. Fit that entire space even
    // when the usable display is smaller than the panel.
    CGFloat scale = MAX(0.01, MIN(NSWidth(frame)/500.0, NSHeight(frame)/354.0));
    assistant.contentView.bounds = NSMakeRect(0, 0, NSWidth(frame)/scale, NSHeight(frame)/scale);
    [assistant orderFrontRegardless];
    uint64_t ticket = generation;
    assistant.lastInteraction = NSProcessInfo.processInfo.systemUptime;
    later(120000, ^{ expireAssistant(ticket); });
}

static void finishAssistant(NSString *error) {
    assistant.pendingReview = error != nil;
    assistant.applyButton.title = rexDraft ? label(@"Replace in Codex",@"替换 Codex 输入") :
        label(@"Translate & Replace",@"翻译并替换");
    assistant.applyButton.toolTip = rexDraft ?
        label(@"Edit the end of the current Codex line without submitting",@"替换当前 Codex 行尾文字，不发送") :
        label(@"Replace the original selection (⌥↩)",@"替换原选区 (⌥↩)");
    assistant.inputView.editable = assistant.resultView.editable = YES;
    assistant.language.enabled = assistant.service.enabled = YES;
    assistant.inputView.string = original ?: @"";
    [assistant resetTranslation];
    BOOL han = [original rangeOfString:@"\\p{Han}" options:NSRegularExpressionSearch].location != NSNotFound;
    [assistant.language selectItemAtIndex:han ? 0 : 1];
    [assistant.language setAccessibilityHelp:assistant.language.selectedItem.toolTip];
    [assistant makeKeyWindow];
    if (error) {
        [assistant showSelectionStatus:error];
        [assistant makeFirstResponder:assistant.inputView];
    }
    else {
        [assistant makeFirstResponder:assistant.inputView];
        [assistant.inputView setSelectedRange:NSMakeRange(original.length,0)];
        [assistant run:nil];
    }
}

static void showAssistant(NSString *error, BOOL localOnly) {
    prepareAssistant(localOnly, NO);
    finishAssistant(error);
}

static NSInteger rexCopyRevision(NSPasteboard *board) {
    NSInteger revision = board.changeCount;
    return revision == terminalDrag.revision + 1 && copyTypes(board.types) ? revision : -1;
}

static BOOL needsSelectionReview(void) {
    return offerNeedsReview || copyOnly || !element || !rangeRef;
}

static NSDictionary *currentRecipient(void) {
    for (NSDictionary *choice in serviceOptions[@"choices"])
        if ([providerForChoice(choice) isEqual:preferredService]) return choice;
    return nil;
}

@interface MeshSelectionButton : NSButton
@property(nonatomic,copy) NSDictionary *displayedRecipient;
@end
@implementation MeshSelectionButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)openSelection:(id)sender {
    if (busy) return;
    NSEvent *activationEvent = [sender isKindOfClass:NSEvent.class] ? sender : NSApp.currentEvent;
    BOOL localOnly = (activationEvent.modifierFlags & NSEventModifierFlagOption) != 0;
    // Only the exact request displayed at activation is authorized, including revision and account.
    NSDictionary *authorized = localOnly ? nil : self.displayedRecipient;
    [bubble orderOut:nil];
    if (!mesh_selection_unlocked()) { dismiss(); return; }
    if (!selectionAccess()) return;
    reviewCapture = NO;
    if (terminalDrag.rex && terminalDrag.copyRequested)
        copiedRevision = rexCopyRevision(NSPasteboard.generalPasteboard);
    busy = YES;
    uint64_t ticket = generation;
    BOOL needsReview = needsSelectionReview();
    BOOL reading = terminalDrag.rex; // Keep Rex focused until the asynchronous read finishes.
    if (reading) prepareAssistant(!authorized || ![authorized isEqual:currentRecipient()], YES);
    inspect(ticket, ^(NSString *text, id focus, id window, id range) {
        busy = NO;
        if (ticket == generation && mesh_selection_unlocked() && source.active && !selectionAccess()) return;
        if (!current(ticket)) {
            if (reading && ticket == generation) dismiss();
            return;
        }
        BOOL localPreview = !authorized || ![authorized isEqual:currentRecipient()];
        if (reading && (localPreview || ![authorized isEqual:assistant.service.selectedItem.representedObject])) {
            [assistant.service selectItemAtIndex:0];
            [assistant loadLanguages];
        }
        if (!matchesOffer(text,focus,window,range)) {
            dismiss();
            copyOnly = YES;
            NSString *retry = label(@"Selection changed. Select text again.",@"选区已更改，请重新选择文字。");
            showAssistant(retry, YES);
            NSAccessibilityPostNotificationWithUserInfo(assistant, NSAccessibilityAnnouncementRequestedNotification,
                @{NSAccessibilityAnnouncementKey:retry, NSAccessibilityPriorityKey:@(NSAccessibilityPriorityMedium)});
            return;
        }
        offeredText = nil;
        if (copiedRevision >= 0 && !text && !terminalDrag.rex) { dismiss(); return; }
        if (text.length > 4000 || [text containsString:@"\0"] ||
            ![text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) {
            NSString *error = copyOnly ? label(@"Paste text here to translate",@"请在原文框粘贴要翻译的文字") :
                label(@"Select text and try again",@"请重新选择文字");
            if (reading) finishAssistant(error);
            else showAssistant(error, localPreview);
            return;
        }
        if (!reading && !verifiedOffer(focus, range)) offerNeedsReview = copyOnly = YES;
        original = text;
        element = focus;
        windowRef = window;
        rangeRef = range;
        if (reading) finishAssistant(reviewCapture ? label(@"Check text, then press Translate",@"请核对原文后点击翻译") : nil);
        else if (needsReview || offerNeedsReview) {
            copyOnly = YES;
            showAssistant(label(@"Check text, then press Translate",@"请核对原文后点击翻译"),localPreview);
        } else showAssistant(nil, localPreview);
    });
}
@end

static void prepareBubble(void) {
    if (!bubble) {
        bubble = [[NSPanel alloc] initWithContentRect:NSMakeRect(0,0,32,32)
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        bubble.level = NSPopUpMenuWindowLevel;
        bubble.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
            NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
        bubble.hidesOnDeactivate = NO;
        bubble.opaque = NO;
        bubble.backgroundColor = NSColor.clearColor;
        MeshSelectionButton *button = [[MeshSelectionButton alloc] initWithFrame:bubble.contentView.bounds];
        button.bordered = NO;
        button.imagePosition = NSImageOnly;
        button.imageScaling = NSImageScaleProportionallyUpOrDown;
        button.target = button;
        button.action = @selector(openSelection:);
        [bubble.contentView addSubview:button];
    }
    MeshSelectionButton *button = (MeshSelectionButton *)bubble.contentView.subviews.firstObject;
    button.displayedRecipient = currentRecipient();
    button.image = NSApp.applicationIconImage;
    NSDictionary *recipient = button.displayedRecipient;
    NSString *name = recipient[@"label"] ?: @"Apple";
    if ([recipient[@"host"] length] && ![recipient[@"host"] isEqual:name])
        name = [NSString stringWithFormat:@"%@ · %@",name,recipient[@"host"]];
    if (terminalDrag.rex)
        button.toolTip = [NSString stringWithFormat:label(@"Mesh Talk · Translate selected text with %@ on click. Review estimates first (⌃⇧⌘T)",@"Mesh Talk · 点击后使用 %@ 翻译选区，估算文字需先核对 (⌃⇧⌘T)"), name];
    else if (needsSelectionReview())
        button.toolTip = [NSString stringWithFormat:label(@"Mesh Talk · Review text before pressing Translate with %@ (⌃⇧⌘T)",@"Mesh Talk · 请先核对文字，再点击翻译（%@，⌃⇧⌘T）"), name];
    else
        button.toolTip = [NSString stringWithFormat:label(@"Mesh Talk · Automatically translate with %@ on click (⌃⇧⌘T)",@"Mesh Talk · 点击后自动使用 %@ 翻译 (⌃⇧⌘T)"),name];
    button.toolTip = [button.toolTip stringByAppendingString:label(@" · ⌥-click for local preview",@" · ⌥ 点按本机预览")];
    button.toolTip = [button.toolTip stringByAppendingString:label(@" · Local preview ⌃⇧⌥⌘T",@" · 本机预览 ⌃⇧⌥⌘T")];
    if ([serviceOptions[@"loadFailed"] boolValue])
        button.toolTip = [button.toolTip stringByAppendingString:label(@" · Preferences unavailable. Reopen the app setting to retry.",@" · 偏好无法加载，请重新启用此设置重试。")];
    [button setAccessibilityLabel:button.toolTip];
}

// Quartz uses the top of the primary display as its origin, even on other screens.
// Keep only nearby rectangles. No window names, screen images or AX calls.
static NSArray<NSValue *> *nearbyBars(NSArray *windows, NSPoint point, CGFloat top) {
    NSMutableArray *bars = [NSMutableArray array];
    NSRect nearby = NSMakeRect(point.x-200,point.y-160,400,320);
    for (NSDictionary *entry in windows) {
        if ([entry[(id)kCGWindowOwnerPID] intValue] == getpid() ||
            [entry[(id)kCGWindowLayer] intValue] < 0 ||
            (entry[(id)kCGWindowAlpha] && [entry[(id)kCGWindowAlpha] doubleValue] <= 0)) continue;
        NSDictionary *bounds = entry[(id)kCGWindowBounds];
        CGRect box;
        if (!bounds || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds,&box) ||
            box.size.width < 12 || box.size.width > 640 ||
            box.size.height < 12 || box.size.height > 160) continue;
        box.origin.y = top-CGRectGetMaxY(box);
        if (!NSIntersectsRect(box,nearby)) continue;
        [bars addObject:[NSValue valueWithRect:NSInsetRect(box,-6,-6)]];
        if (bars.count == 24) break;
    }
    return bars;
}

static CGFloat coveredArea(NSRect frame, NSArray<NSValue *> *bars) {
    CGFloat area = 0;
    for (NSValue *bar in bars) {
        NSRect overlap = NSIntersectionRect(frame,bar.rectValue);
        area += NSWidth(overlap)*NSHeight(overlap);
    }
    return area;
}

// Keep a clear icon stationary. Search above and below the selected line first,
// then to either side and farther away only when those spots are occupied.
static NSRect bubbleFrame(NSPoint point, NSRect screen, NSRect frame, NSArray<NSValue *> *bars) {
    CGFloat w = NSWidth(frame), h = NSHeight(frame);
    if (NSContainsRect(screen,frame) && !coveredArea(frame,bars)) return frame;
    CGFloat leastOverlap = CGFLOAT_MAX, shortest = CGFLOAT_MAX;
    frame.origin.x = MAX(NSMinX(screen),MIN(frame.origin.x,NSMaxX(screen)-w));
    frame.origin.y = MAX(NSMinY(screen),MIN(frame.origin.y,NSMaxY(screen)-h));
    for (int row=0; row<4; row++) {
        for (int side=0; side<2; side++) {
            CGFloat offset = 15+row*(h+6);
            CGFloat y = side ? point.y-offset-h : point.y+offset;
            if (y < NSMinY(screen) || y+h > NSMaxY(screen)) continue;
            for (int column=-4; column<=4; column++) {
                CGFloat x = point.x-28+column*(w+6);
                x = MAX(NSMinX(screen),MIN(x,NSMaxX(screen)-w));
                NSRect candidate = NSMakeRect(x,y,w,h);
                CGFloat distance = hypot(NSMidX(candidate)-point.x,NSMidY(candidate)-point.y);
                CGFloat overlap = coveredArea(candidate,bars);
                if (overlap < leastOverlap || (overlap == leastOverlap && distance < shortest)) {
                    leastOverlap = overlap;
                    shortest = distance;
                    frame = candidate;
                }
            }
        }
    }
    return frame;
}

// Validate the active offer again after the Window Server round trip. Never
// move the target between mouse-down and mouse-up or change the text anchor.
static BOOL placeBubble(uint64_t ticket, NSRect frame, NSRect screen, NSRect placement) {
    if (ticket != generation || !bubble.visible || !NSEqualRects(frame,bubble.frame) ||
        !NSEqualRects(screen,bubble.screen.visibleFrame)) return NO;
    if (!NSEqualRects(frame,placement) && !(NSEvent.pressedMouseButtons & 1))
        [bubble setFrameOrigin:placement.origin];
    return YES;
}

static void avoidSelectionBars(uint64_t ticket, BOOL recheck) {
    if (ticket != generation || !bubble.visible) return;
    NSPoint point = anchor;
    CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    NSRect frame = bubble.frame, screen = bubble.screen.visibleFrame;
    if (NSIsEmptyRect(screen)) return;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,kCGNullWindowID));
        NSRect placement = bubbleFrame(point,screen,frame,nearbyBars(windows,point,top));
        dispatch_async(dispatch_get_main_queue(), ^{
            // Other selection utilities may appear after the mouse-up animation.
            if (placeBubble(ticket,frame,screen,placement) && recheck)
                later(300, ^{ avoidSelectionBars(ticket,NO); });
        });
    });
}

static void expireBubble(uint64_t ticket) {
    if (ticket != generation || !bubble.visible) return;
    NSButton *action = (NSButton *)bubble.contentView.subviews.firstObject;
    if (action.isAccessibilityFocused || NSPointInRect(NSEvent.mouseLocation,bubble.frame)) {
        later(8000, ^{ expireBubble(ticket); });
    } else dismiss();
}

static void showBubble(NSPoint point) {
    anchor = point;
    if ([source.bundleIdentifier isEqual:@"com.superlogical.rex"]) copyOnly = YES;
    prepareBubble();
    for (NSScreen *screen in NSScreen.screens) {
        if (!NSPointInRect(point,screen.frame)) continue;
        NSRect initial = {NSMakePoint(point.x-28,point.y+15),bubble.frame.size};
        [bubble setFrameOrigin:bubbleFrame(point,screen.visibleFrame,initial,@[]).origin];
        [bubble orderFrontRegardless];
        uint64_t ticket = generation;
        avoidSelectionBars(ticket,YES);
        later(8000, ^{ expireBubble(ticket); });
        break;
    }
}

static void offer(NSPoint point) {
    if ([source.bundleIdentifier isEqual:@"com.tencent.xinWeChat"]) {
        offerNeedsReview = copyOnly = YES;
        showBubble(point);
        return;
    }
    uint64_t ticket = generation;
    later(90, ^{
        if (!current(ticket) || busy) return;
        // Passive AX reads can be superseded by Command-A. Only clipboard
        // operations need exclusive access.
        inspect(ticket, ^(NSString *text, id focus, id window, id range) {
            if (current(ticket) && !busy && !bubble.visible && !assistant.visible && text.length && text.length <= 4000) {
                offeredText = [text copy];
                element = focus;
                windowRef = window;
                rangeRef = range;
                if (!focus || !range) offerNeedsReview = copyOnly = YES;
                showBubble(point);
            }
        });
    });
}

// Menus can consume Command-A before an NSEvent key-down reaches our monitor.
// Keep just one observer for the active external app. AX calls run off AppKit.
static id menuObserver;
static BOOL menuUnavailable;
static uint64_t observerGeneration;
static NSPoint lastEditorPoint;
static pid_t lastEditorPID;

static BOOL commandSelection(NSEventModifierFlags flags) {
    return (flags & (NSEventModifierFlagCommand | NSEventModifierFlagShift |
        NSEventModifierFlagOption | NSEventModifierFlagControl)) == NSEventModifierFlagCommand;
}

// macOS can route the key-down to the menu and deliver A-up only after
// Command has been released. A bare A-up may only request a full-range check.
static NSTimeInterval commandReleased = -1;
static BOOL recentCommand(NSTimeInterval now) {
    return now >= commandReleased && now - commandReleased <= 0.30;
}

static BOOL selectAllKey(NSEvent *event) {
    if (event.type != NSEventTypeKeyDown && event.type != NSEventTypeKeyUp) return NO;
    if (!commandSelection(event.modifierFlags)) return NO;
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    return [key isEqual:@"a"] || (event.keyCode == 0 && !key.length);
}

static BOOL selectAllItem(NSString *title, NSString *key, NSNumber *modifiers) {
    if ([key isKindOfClass:NSString.class] && [key.lowercaseString isEqual:@"a"] &&
        [modifiers isKindOfClass:NSNumber.class] && modifiers.integerValue == 0) return YES;
    if (![title isKindOfClass:NSString.class]) return NO;
    return [@[@"select all",@"全选",@"全選",@"すべてを選択",@"すべて選択",@"모두 선택",
        @"seleccionar todo",@"selecionar tudo"] containsObject:title.lowercaseString ?: @""];
}

static BOOL copyItem(NSString *title, NSString *key, NSNumber *modifiers) {
    if ([key isKindOfClass:NSString.class] && [key.lowercaseString isEqual:@"c"] &&
        [modifiers isKindOfClass:NSNumber.class] && modifiers.integerValue == 0) return YES;
    return [title isKindOfClass:NSString.class] &&
        [@[@"copy",@"拷贝",@"拷貝",@"复制",@"複製",@"コピー",@"복사",@"copiar"] containsObject:title.lowercaseString];
}

static BOOL copyKey(NSEvent *event) {
    if ((event.type != NSEventTypeKeyDown && event.type != NSEventTypeKeyUp) ||
        !commandSelection(event.modifierFlags) || event.isARepeat) return NO;
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    return [key isEqual:@"c"] || (event.keyCode == 8 && !key.length);
}

// Some terminal programs draw their own selection and forward the copied
// text to the Mac later. Never inject a shortcut or interpret a bare interrupt.
static BOOL terminalApp(NSString *bundle) {
    return [bundle isEqual:@"com.superlogical.rex"] || [bundle isEqual:@"com.apple.Terminal"] ||
        [bundle isEqual:@"com.googlecode.iterm2"] || [bundle isEqual:@"com.mitchellh.ghostty"];
}

static void rememberTerminalDrag(NSPoint point, NSTimeInterval released, NSPasteboard *board) {
    if (!terminalApp(source.bundleIdentifier)) return;
    terminalDrag.pid = source.processIdentifier;
    terminalDrag.end = point;
    terminalDrag.released = released;
    terminalDrag.rex = [source.bundleIdentifier isEqual:@"com.superlogical.rex"];
    if (terminalDrag.rex) {
        // Rex can draw the highlight entirely inside a remote TUI. Offer the
        // icon first. Resolve text only on click, even for fast clipboard writes.
        terminalDrag.revision = board.changeCount;
        copyOnly = YES;
        showBubble(point);
    }
}

static BOOL terminalCopyKey(NSEvent *event) {
    if (!terminalDrag.pid || event.type != NSEventTypeKeyDown || event.isARepeat ||
        source.processIdentifier != terminalDrag.pid || !source.active ||
        event.timestamp < terminalDrag.released || event.timestamp - terminalDrag.released > 8) return NO;
    NSEventModifierFlags flags = event.modifierFlags & (NSEventModifierFlagCommand |
        NSEventModifierFlagOption | NSEventModifierFlagControl | NSEventModifierFlagShift);
    if (!flags) return event.keyCode == 36 || event.keyCode == 76;
    return flags == NSEventModifierFlagControl &&
        [event.charactersIgnoringModifiers.lowercaseString isEqual:@"c"];
}

// Check metadata at 90 and 290 ms. A terminal copy gets one more chance at
// 1200 ms for remote clipboard delivery. Never follow a second revision.
static void checkCopy(NSPasteboard *board, NSInteger before, uint64_t ticket, NSPoint point,
                      unsigned attempt, BOOL terminal) {
    if (before < 0 || !current(ticket) || busy || assistant.visible || copiedRevision >= 0) return;
    NSInteger revision = board.changeCount;
    if (revision == before && (attempt == 0 || (terminal && attempt == 1))) {
        later(attempt == 0 ? 200 : 910, ^{
            checkCopy(board,before,ticket,point,attempt+1,terminal);
        });
        return;
    }
    if (revision != before + 1 || !copyTypes(board.types) || board.changeCount != revision) return;
    copiedRevision = revision;
    beforeCopy = revision;
    copyOnly = terminal;
    offerNeedsReview = YES;
    showBubble(point);
}

static void offerCopy(NSPasteboard *board, NSInteger before, NSPoint point, BOOL terminal) {
    uint64_t ticket = generation;
    later(90, ^{ checkCopy(board,before,ticket,point,0,terminal); });
}

static void offerTerminalCopy(NSPasteboard *board) {
    NSRunningApplication *app = source;
    NSPoint point = terminalDrag.end;
    dismiss(); // Retire any outstanding AX drag read before waiting for the write.
    source = app;
    beforeCopy = -1;
    commandReleased = -1;
    offerCopy(board,board.changeCount,point,YES);
}

static BOOL readAXValue(id value, AXValueType type, void *output) {
    if (!value || CFGetTypeID((__bridge CFTypeRef)value) != AXValueGetTypeID()) return NO;
    return AXValueGetValue((__bridge AXValueRef)value,type,output);
}

static CGRect rangeBounds(id focus, id range) {
    CFTypeRef value = NULL;
    CGRect frame = CGRectZero;
    if (range && AXUIElementCopyParameterizedAttributeValue((__bridge AXUIElementRef)focus,
        kAXBoundsForRangeParameterizedAttribute,(__bridge CFTypeRef)range,&value) == kAXErrorSuccess &&
        readAXValue(CFBridgingRelease(value),kAXValueCGRectType,&frame) && !CGRectIsEmpty(frame)) return frame;
    return CGRectZero;
}

static CGRect editorBounds(id focus) {
    CGRect frame = CGRectZero;
    if (readAXValue(attr(focus,@"AXPosition"),kAXValueCGPointType,&frame.origin) &&
        readAXValue(attr(focus,@"AXSize"),kAXValueCGSizeType,&frame.size)) return frame;
    return CGRectZero;
}

static BOOL usableBounds(CGRect rect) {
    return !CGRectIsEmpty(rect) && isfinite(CGRectGetMaxX(rect)) && isfinite(CGRectGetMaxY(rect)) &&
        isfinite(CGRectGetMinX(rect)) && isfinite(CGRectGetMinY(rect));
}

static BOOL visibleGlyph(CGRect glyph, CGRect editor) {
    return usableBounds(glyph) && glyph.size.width <= 80 && glyph.size.height <= 96 &&
        (!usableBounds(editor) || CGRectIntersectsRect(glyph,editor));
}

// Both endpoints must map back to visible cells in the same terminal.
// A drag is an estimate, never permission to upload the inferred text.
static BOOL rexCell(id focus, CGPoint point, CGPoint other, CFRange *cell, BOOL *adjusted) {
    // Rex may report a zero-length insertion point on a blank margin or
    // the trailing half of a wide glyph. Never search outside the drag.
    const CGFloat steps[] = {0,1,4,8,12,16,20,24};
    CGFloat distance = fabs(other.x-point.x);
    NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 0.08;
    for (NSUInteger i=0; i<sizeof(steps)/sizeof(steps[0]); i++) {
        if (steps[i]>distance || (i && NSProcessInfo.processInfo.systemUptime>=deadline)) break;
        CGPoint probe = CGPointMake(point.x+copysign(steps[i],other.x-point.x),point.y);
        id position = CFBridgingRelease(AXValueCreate(kAXValueCGPointType,&probe));
        if (!position) return NO;
        CFTypeRef result = NULL;
        AXError error = AXUIElementCopyParameterizedAttributeValue((__bridge AXUIElementRef)focus,
            kAXRangeForPositionParameterizedAttribute,(__bridge CFTypeRef)position,&result);
        if (error == kAXErrorNoValue) continue;
        if (error != kAXErrorSuccess) return NO;
        id range = CFBridgingRelease(result);
        if (!readAXValue(range,kAXValueCFRangeType,cell)) return NO;
        if (!cell->length) continue;
        if (cell->location < 0 || cell->length < 0 || cell->length > 32 ||
            cell->location > LONG_MAX-cell->length) return NO;
        CGRect box = rangeBounds(focus,range);
        if (!visibleGlyph(box,CGRectZero) || !CGRectContainsPoint(CGRectInset(box,-1,-1),probe)) return NO;
        // Horizontal recovery is ambiguous across line breaks. Only shift
        // when the opposite endpoint is on this same row.
        if (i && (other.y < CGRectGetMinY(box) || other.y >= CGRectGetMaxY(box))) return NO;
        *adjusted = i > 0;
        return YES;
    }
    return NO;
}

static NSString *rexDragRange(id focus, CGPoint start, CGPoint end, CFRange *captured) {
    if (![attr(focus,@"AXRole") isEqual:@"AXTextArea"]) return nil;
    CFRange a,b;
    BOOL movedStart,movedEnd;
    if (!rexCell(focus,start,end,&a,&movedStart) || !rexCell(focus,end,start,&b,&movedEnd)) return nil;
    if ((movedStart || movedEnd) && (start.x < end.x ? a.location > b.location : a.location < b.location))
        return nil;
    CFIndex first = MIN(a.location,b.location);
    CFIndex last = MAX(a.location+a.length,b.location+b.length);
    if (last-first > 4000) return nil;
    CFRange span = CFRangeMake(first,last-first);
    *captured = span;
    id query = CFBridgingRelease(AXValueCreate(kAXValueCFRangeType,&span));
    CFTypeRef result = NULL;
    if (!query || AXUIElementCopyParameterizedAttributeValue((__bridge AXUIElementRef)focus,
        kAXStringForRangeParameterizedAttribute,(__bridge CFTypeRef)query,&result) != kAXErrorSuccess) return nil;
    id text = CFBridgingRelease(result);
    return [text isKindOfClass:NSString.class] && [text length] == (NSUInteger)span.length ? text : nil;
}

// A terminal selection can point at scrollback. Only consider a bounded,
// visible Codex prompt with an independent insertion line and model footer.
static id axParameter(id focus, CFStringRef name, id argument) {
    CFTypeRef value = NULL;
    if (!argument || AXUIElementCopyParameterizedAttributeValue((__bridge AXUIElementRef)focus,
        name,(__bridge CFTypeRef)argument,&value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static NSString *rexRow(id focus, NSInteger line, CFRange *span, CFIndex limit) {
    id range = axParameter(focus,kAXRangeForLineParameterizedAttribute,@(line));
    if (!readAXValue(range,kAXValueCFRangeType,span) || span->location < 0 ||
        span->length <= 0 || span->length > limit || span->location > LONG_MAX-span->length) return nil;
    id text = axParameter(focus,kAXStringForRangeParameterizedAttribute,range);
    if (![text isKindOfClass:NSString.class] || [text length] != (NSUInteger)span->length) return nil;
    return [text hasSuffix:@"\n"] ? [text substringToIndex:[text length]-1] : text;
}

static BOOL rexPlain(NSString *text) {
    if (!text.length || text.length > 512) return NO;
    for (NSUInteger i=0; i<text.length; i++) {
        unichar c = [text characterAtIndex:i];
        if (c < 32 || (c >= 127 && c <= 159) || c == 0x2028 || c == 0x2029) return NO;
    }
    return YES;
}

static NSDictionary *rexSnapshot(id focus) {
    if (![attr(focus,@"AXRole") isEqual:@"AXTextArea"] ||
        [attr(focus,@"AXSubrole") isEqual:@"AXSecureTextField"]) return nil;
    id window = attr(focus,@"AXWindow");
    NSNumber *line = attr(focus,@"AXInsertionPointLineNumber");
    CFRange selection,visible,row,separator,footer;
    if (!window || ![line isKindOfClass:NSNumber.class] || line.integerValue < 0 ||
        line.integerValue > LONG_MAX-2 ||
        !readAXValue(attr(focus,@"AXSelectedTextRange"),kAXValueCFRangeType,&selection) ||
        !readAXValue(attr(focus,@"AXVisibleCharacterRange"),kAXValueCFRangeType,&visible) ||
        visible.location < 0 || visible.length <= 0 || visible.location > LONG_MAX-visible.length) return nil;
    NSString *prompt = rexRow(focus,line.integerValue,&row,516);
    if (![prompt hasPrefix:@"› "] || !rexPlain(prompt) || row.location < visible.location ||
        row.location+row.length > visible.location+visible.length ||
        selection.location < row.location+2 || selection.length < 0 || selection.length > 512 ||
        selection.location > row.location+(CFIndex)prompt.length-selection.length) return nil;
    NSString *gap = rexRow(focus,line.integerValue+1,&separator,64);
    if (!gap || [gap stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet].length) return nil;
    NSString *model = rexRow(focus,line.integerValue+2,&footer,512);
    if (![[model.lowercaseString stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet]
          hasPrefix:@"gpt-"]) return nil;
    return @{@"focus":focus, @"window":window, @"line":line, @"start":@(row.location+2),
             @"text":[prompt substringFromIndex:2], @"offset":@(selection.location-row.location-2),
             @"length":@(selection.length)};
}

// A suffix must end at the caret. If Rex reports a highlighted range,
// require that exact suffix and separately confirm the caret before erasing.
static BOOL rexSuffix(NSDictionary *draft, NSString *text) {
    NSString *line = draft[@"text"];
    if (!rexPlain(text) || text.length > line.length || ![line hasSuffix:text] ||
        [line containsString:@"[Pasted Content"] || [line containsString:@"[Image #"]) return NO;
    NSUInteger selected = [draft[@"length"] unsignedIntegerValue];
    NSUInteger offset = [draft[@"offset"] unsignedIntegerValue];
    NSRange suffix = NSMakeRange(line.length-text.length,text.length);
    if ((selected && selected != text.length) || offset+selected != line.length ||
        ![[line substringFromIndex:suffix.location] isEqual:text] ||
        !NSEqualRanges(suffix,[line rangeOfComposedCharacterSequencesForRange:suffix])) return NO;
    if (suffix.location) {
        NSUInteger index = line.length;
        for (int i=0; i<32 && index>suffix.location; i++)
            index = [line rangeOfComposedCharacterSequenceAtIndex:index-1].location;
        if (index != suffix.location) return NO;
    }
    return YES;
}

static BOOL sameRexRow(NSDictionary *before, NSDictionary *now) {
    for (NSString *key in @[@"focus",@"window",@"line",@"start"])
        if (![before[key] isEqual:now[key]]) return NO;
    return YES;
}

static BOOL rexAtEnd(NSDictionary *now, NSString *expected) {
    // Empty Codex prompts can display a placeholder after the caret.
    return now && ![now[@"length"] unsignedIntegerValue] &&
        [now[@"offset"] unsignedIntegerValue] == expected.length &&
        (!expected.length || [now[@"text"] isEqual:expected]);
}

// Some editors return the whole field even for a one-character AX request.
// Never use the trailing edge of that rectangle as the end of the text.
static NSPoint selectAllAnchor(CGRect glyph, CGRect selection, CGRect editor,
                               CGFloat desktopTop, NSPoint fallback) {
    BOOL hasEditor = usableBounds(editor);
    if (visibleGlyph(glyph,editor))
        return NSMakePoint(CGRectGetMaxX(glyph),desktopTop-CGRectGetMinY(glyph));
    if (usableBounds(selection)) {
        CGRect visible = hasEditor ? CGRectIntersection(selection,editor) : selection;
        if (usableBounds(visible) && visible.size.height <= 320) {
            CGFloat inset = MIN(48,visible.size.width/2);
            return NSMakePoint(CGRectGetMinX(visible)+inset,desktopTop-CGRectGetMinY(visible));
        }
    }
    if (hasEditor)
        return NSMakePoint(CGRectGetMinX(editor)+MIN(48,editor.size.width/2),desktopTop-CGRectGetMinY(editor));
    return fallback;
}

static BOOL fullRange(CFRange selected, id length) {
    return selected.location == 0 && selected.length > 0 && [length isKindOfClass:NSNumber.class] &&
        selected.length == [length integerValue];
}

// Coalesce duplicate selection notifications for the same gesture. An explicit
// shortcut or menu action can still supersede a range-only observation.
static uint64_t pendingRangeTicket = UINT64_MAX;
static BOOL editorAtPoint(id app,id focus,NSPoint point,CGFloat top) {
    if (!focus) return NO;
    AXUIElementRef hit = NULL;
    if (AXUIElementCopyElementAtPosition((__bridge AXUIElementRef)app,point.x,top-point.y,&hit) != kAXErrorSuccess)
        return NO;
    return [focus isEqual:CFBridgingRelease(hit)];
}

static void probeSelectAll(BOOL explicitAction, BOOL retry) {
    uint64_t ticket = generation;
    pid_t pid = source.processIdentifier;
    BOOL rangeOnly = !explicitAction;
    if (rangeOnly && pendingRangeTicket == ticket) return;
    if (rangeOnly) pendingRangeTicket = ticket;
    BOOL wechat = [source.bundleIdentifier isEqual:@"com.tencent.xinWeChat"];
    BOOL rex = explicitAction && [source.bundleIdentifier isEqual:@"com.superlogical.rex"];
    BOOL sameApp = lastEditorPID == pid;
    NSPoint fallback = lastEditorPoint;
    CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    later(retry ? 90 : 160, ^{
        if (rangeOnly && pendingRangeTicket == ticket) pendingRangeTicket = UINT64_MAX;
        if (!current(ticket) || assistant.visible || busy || bubble.visible) return;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
            AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app,0.2);
            id focus = attr(app,@"AXFocusedUIElement");
            if ([attr(focus,@"AXSubrole") isEqual:@"AXSecureTextField"]) return;
            id range = attr(focus,@"AXSelectedTextRange");
            CFRange selected = {0,0};
            BOOL hasRange = readAXValue(range,kAXValueCFRangeType,&selected);
            // A selection change or menu close alone needs a verified full range.
            if (rangeOnly && (!hasRange || !fullRange(selected,attr(focus,@"AXNumberOfCharacters")))) return;
            if (hasRange && selected.length > 4000) {
                if (!rex) return;
                hasRange = NO;
                range = nil;
            }
            id text = !rex && !wechat ? attr(focus,@"AXSelectedText") : nil;
            if (![text isKindOfClass:NSString.class] || ![text length]) text = nil;
            if ([text length] > 4000) return;
            if (!rex && !wechat && (!hasRange || selected.length <= 0)) {
                if (![text isKindOfClass:NSString.class] || ![text length]) {
                    // Some editors commit the selection after handling the command.
                    // The menu action was already verified. Never retry a stale gesture.
                    if (retry) dispatch_async(dispatch_get_main_queue(), ^{
                        if (current(ticket) && !busy && !assistant.visible && !bubble.visible)
                            probeSelectAll(YES,NO);
                    });
                    return;
                }
                if ([text length] > 4000) return;
            }
            CGRect glyph = CGRectZero;
            if (hasRange && selected.location >= 0 && selected.length > 0 &&
                selected.location <= LONG_MAX - selected.length) {
                CFRange last = CFRangeMake(selected.location+selected.length-1,1);
                glyph = rangeBounds(focus,CFBridgingRelease(AXValueCreate(kAXValueCFRangeType,&last)));
            }
            CGRect editor = editorBounds(focus);
            CGRect bounds = visibleGlyph(glyph,editor) ? CGRectZero : rangeBounds(focus,range);
            BOOL remembered = sameApp && !usableBounds(editor) && !usableBounds(bounds) &&
                !usableBounds(glyph) && editorAtPoint(app,focus,fallback,top);
            dispatch_async(dispatch_get_main_queue(), ^{
                if (!current(ticket) || busy || assistant.visible || bubble.visible) return;
                if (!remembered && !usableBounds(editor) && !usableBounds(bounds) && !usableBounds(glyph)) return;
                NSPoint point = selectAllAnchor(glyph,bounds,editor,NSMaxY(NSScreen.screens.firstObject.frame),remembered ? fallback : NSMakePoint(NAN,NAN));
                BOOL visible = NO;
                for (NSScreen *screen in NSScreen.screens)
                    if (NSPointInRect(point,screen.frame)) { visible = YES; break; }
                dragging = NO;
                if (rex) copyOnly = YES;
                offeredText = [text copy];
                offerNeedsReview = !text && !rex;
                if (!rex && !wechat) {
                    element = focus;
                    rangeRef = hasRange && selected.length > 0 ? range : nil;
                    if (!focus || !rangeRef) offerNeedsReview = copyOnly = YES;
                }
                if (visible || remembered) showBubble(visible ? point : fallback);
            });
        });
    });
}

static void offerSelectionAction(id menuItem, BOOL shortcutUsed) {
    if (!menuItem) { probeSelectAll(shortcutUsed,YES); return; }
    // Resolve the transient menu item before waiting for the edit to settle.
    uint64_t ticket = generation;
    NSInteger baseline = beforeCopy;
    NSPoint point = NSEvent.mouseLocation;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
        AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)menuItem,0.2);
        id title = attr(menuItem,@"AXTitle"), key = attr(menuItem,@"AXMenuItemCmdChar");
        id flags = attr(menuItem,@"AXMenuItemCmdModifiers");
        BOOL copy = copyItem(title,key,flags);
        if (!copy && !selectAllItem(title,key,flags)) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!current(ticket) || busy || assistant.visible) return;
            if (copy) offerCopy(NSPasteboard.generalPasteboard,baseline,point,NO);
            else probeSelectAll(YES,YES);
        });
    });
}

static void menuSelection(AXObserverRef observer, AXUIElementRef element, CFStringRef name, void *context) {
    (void)context;
    // Ignore typing and pointer selection without querying the editor.
    if (CFEqual(name,kAXSelectedTextChangedNotification) &&
        (dragging || (!commandSelection(NSEvent.modifierFlags) && !recentCommand(NSProcessInfo.processInfo.systemUptime)))) return;
    if ((__bridge id)observer != menuObserver || busy || assistant.suspended || assistant.visible ||
        !mesh_selection_unlocked()) return;
    NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
    pid_t pid = 0;
    if (AXUIElementGetPid(element,&pid) != kAXErrorSuccess || pid != app.processIdentifier) return;
    if (CFEqual(name,kAXMenuOpenedNotification)) {
        beforeCopy = NSPasteboard.generalPasteboard.changeCount;
        return;
    }
    source = app;
    offerSelectionAction(CFEqual(name,kAXMenuItemSelectedNotification) ? (__bridge id)element : nil,NO);
}

static void watchMenus(NSRunningApplication *app) {
    uint64_t ticket = ++observerGeneration;
    if (menuObserver) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(),AXObserverGetRunLoopSource((__bridge AXObserverRef)menuObserver),kCFRunLoopCommonModes);
        menuObserver = nil;
    }
    lastEditorPID = 0;
    terminalDrag = (TerminalDrag){0};
    commandReleased = -1;
    beforeCopy = -1;
    pid_t pid = app.processIdentifier;
    awaitingMenuPermission = nil;
    if (!app || pid == getpid() || !mesh_selection_unlocked()) return;
    if (!AXIsProcessTrusted()) {
        awaitingMenuPermission = app;
        return;
    }
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        AXObserverRef ref = NULL;
        if (AXObserverCreate(pid,menuSelection,&ref) != kAXErrorSuccess) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (ticket == observerGeneration && app.active && mesh_selection_unlocked()) {
                    menuUnavailable = YES;
                    mesh_selection_menu_unavailable();
                }
            });
            return;
        }
        id observer = CFBridgingRelease(ref);
        AXUIElementRef target = AXUIElementCreateApplication(pid);
        AXUIElementSetMessagingTimeout(target,0.2);
        AXError selected = AXObserverAddNotification(ref,target,kAXMenuItemSelectedNotification,NULL);
        AXError opened = AXObserverAddNotification(ref,target,kAXMenuOpenedNotification,NULL);
        AXError closed = AXObserverAddNotification(ref,target,kAXMenuClosedNotification,NULL);
        AXError changed = AXObserverAddNotification(ref,target,kAXSelectedTextChangedNotification,NULL);
        CFRelease(target);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (ticket != observerGeneration || !app.active || !mesh_selection_unlocked()) return;
            menuUnavailable = selected || opened || closed || changed;
            if (menuUnavailable) mesh_selection_menu_unavailable();
            // Retain working notifications even if a single registration failed.
            if (selected && opened && closed && changed) return;
            menuObserver = observer;
            CFRunLoopAddSource(CFRunLoopGetMain(),AXObserverGetRunLoopSource((__bridge AXObserverRef)observer),kCFRunLoopCommonModes);
        });
    });
}

// Tag only our targeted events so the global monitor still cancels on real
// user input. No Return, line breaks, global keystrokes or command strings.
static const int64_t rexEventTag = 0x4d657368526578;
static BOOL rexKey(pid_t pid, CGKeyCode code, CGEventFlags flags) {
    CGEventRef press = CGEventCreateKeyboardEvent(NULL,code,true);
    CGEventRef release = CGEventCreateKeyboardEvent(NULL,code,false);
    if (press && release) {
        CGEventSetFlags(press,flags);
        CGEventSetFlags(release,flags);
        CGEventSetIntegerValueField(press,kCGEventSourceUserData,rexEventTag);
        CGEventSetIntegerValueField(release,kCGEventSourceUserData,rexEventTag);
        CGEventPostToPid(pid,press);
        CGEventPostToPid(pid,release);
    }
    if (press) CFRelease(press);
    if (release) CFRelease(release);
    return press && release;
}

typedef NS_ENUM(NSInteger, RexStep) { RexCheck, RexCaret, RexErased, RexInserted };
// Split only the first Backspace wait. A fast echo can advance after 25 ms,
// while slow echoes retain the original 100/300/700/1500 ms checkpoints.
// Each probe follows the previous read, with no concurrent reads or key retries.
static int rexProbeDelay(RexStep step, BOOL suffix, unsigned attempt) {
    static const int normal[] = {100,200,400,800};
    static const int backspace[] = {25,75,200,400,800};
    if (step == RexErased && suffix)
        return attempt < sizeof(backspace)/sizeof(*backspace) ? backspace[attempt] : 0;
    return attempt < sizeof(normal)/sizeof(*normal) ? normal[attempt] : 0;
}

@interface MeshRexEdit : NSObject
@property(nonatomic) uint64_t ticket;
@property(nonatomic) pid_t pid;
@property(nonatomic,copy) NSDictionary *draft;
@property(nonatomic,copy) NSString *prefix, *translation, *remaining;
@property(nonatomic,copy) NSArray *saved;
@property(nonatomic,strong) NSPasteboard *board;
@property(nonatomic) NSInteger revision;
@property(nonatomic) BOOL wroteClipboard;
@property(nonatomic,copy) void (^done)(BOOL);
- (void)check:(RexStep)step attempt:(int)attempt;
@end

@implementation MeshRexEdit
- (void)finish:(BOOL)success {
    if (self.saved && self.wroteClipboard) restore(self.board,self.saved,self.revision);
    busy = NO;
    if (success) dismiss();
    else if ((self.wroteClipboard || assistant.edited) && self.draft && self.draft == rexDraft &&
             mesh_selection_unlocked() && assistant) {
        // Cancellation can precede clipboard staging. Keep the edited result
        // under the same draft lease, without reviving any write permission.
        assistant.ticket = generation;
        BOOL prior = assistant.previousDraft.length > 0;
        assistant.previousDraft = prior ? [assistant.previousDraft stringByAppendingFormat:@"\n\n——\n\n%@",self.draft[@"text"]] : self.draft[@"text"];
        assistant.draftButton.title = prior ? label(@"Copy edits and original",@"复制历史编辑与原始行") : label(@"Copy original line",@"复制原始行");
        assistant.draftButton.hidden = NO;
        assistant.shortcuts.hidden = YES;
        assistant.edited = YES;
        rexDraft = nil;
        copyOnly = YES;
        [assistant updateButtons];
        [assistant showSelectionStatus:label(@"Check terminal input before retrying",@"重试前请检查终端输入")];
        if (source.terminated) source = nil;
        assistant.suspended = source && !source.active;
        if (!assistant.suspended) [assistant orderFrontRegardless];
    }
    self.done(success);
}
- (void)advance:(RexStep)step attempt:(int)attempt snapshot:(NSDictionary *)now {
    if (!current(self.ticket) || !sameRexRow(self.draft,now) ||
        (self.saved && self.board.changeCount != self.revision)) { [self finish:NO]; return; }
    if (step == RexCheck) {
        if (![self.draft isEqual:now]) { [self finish:NO]; return; }
        if ([now[@"length"] unsignedIntegerValue]) {
            if (!rexKey(self.pid,14,kCGEventFlagMaskControl)) { [self finish:NO]; return; } // Ctrl-E
            [self check:RexCaret attempt:0];
            return;
        }
        step = RexCaret;
    }
    NSString *expected = step == RexCaret ? self.draft[@"text"] : step == RexErased ?
        self.remaining : [self.prefix stringByAppendingString:self.translation];
    if (!rexAtEnd(now,expected) || (!expected.length && [now[@"text"] isEqual:self.draft[@"text"]])) {
        [self check:step attempt:attempt+1];
        return;
    }
    if (step == RexInserted) { [self finish:YES]; return; }
    if (step == RexCaret) {
        // Stage the validated translation before erasing anything. Never
        // overwrite a newer clipboard revision on failure or cancellation.
        self.revision = [self.board clearContents];
        self.wroteClipboard = YES;
        if (![self.board setString:self.translation forType:NSPasteboardTypeString] ||
            self.board.changeCount != self.revision || !current(self.ticket)) { [self finish:NO]; return; }
        self.remaining = self.draft[@"text"];
    }
    if (self.remaining.length > self.prefix.length) {
        BOOL ok;
        if (!self.prefix.length) {
            self.remaining = @"";
            ok = rexKey(self.pid,32,kCGEventFlagMaskControl); // Ctrl-U
        } else {
            // Wait for each grapheme deletion to be reflected by Rex before
            // sending another key. A timeout only retries the read.
            NSRange last = [self.remaining rangeOfComposedCharacterSequenceAtIndex:self.remaining.length-1];
            self.remaining = [self.remaining substringToIndex:last.location];
            ok = rexKey(self.pid,51,0); // Backspace
        }
        if (!ok) { [self finish:NO]; return; }
        [self check:RexErased attempt:0];
        return;
    }
    if (self.board.changeCount != self.revision || !rexKey(self.pid,9,kCGEventFlagMaskCommand)) {
        [self finish:NO]; return;
    }
    [self check:RexInserted attempt:0];
}
- (void)check:(RexStep)step attempt:(int)attempt {
    int delay = rexProbeDelay(step,self.prefix.length > 0,attempt);
    if (!delay) { [self finish:NO]; return; }
    later(delay, ^{
        if (!current(self.ticket)) { [self finish:NO]; return; }
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            id app = CFBridgingRelease(AXUIElementCreateApplication(self.pid));
            AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app,0.2);
            id focus = attr(app,@"AXFocusedUIElement");
            NSDictionary *now = [focus isEqual:self.draft[@"focus"]] ? rexSnapshot(focus) : nil;
            dispatch_async(dispatch_get_main_queue(), ^{ [self advance:step attempt:attempt snapshot:now]; });
        });
    });
}
@end

static void applyRexDraft(uint64_t ticket, NSString *text, void (^done)(BOOL)) {
    if (busy || !current(ticket) || !terminalDrag.rex || !rexPlain(text) ||
        !rexSuffix(rexDraft,original) || ![source.bundleIdentifier isEqual:@"com.superlogical.rex"]) {
        done(NO); return;
    }
    MeshRexEdit *edit = [MeshRexEdit new];
    edit.ticket = ticket;
    edit.pid = source.processIdentifier;
    edit.draft = rexDraft;
    NSString *line = rexDraft[@"text"];
    edit.prefix = [line substringToIndex:line.length-original.length];
    edit.translation = text;
    edit.board = NSPasteboard.generalPasteboard;
    edit.revision = edit.board.changeCount;
    edit.saved = backup(edit.board);
    if (!edit.saved || edit.revision != edit.board.changeCount) { done(NO); return; }
    edit.done = done;
    busy = YES;
    [edit check:RexCheck attempt:0];
}

// Interrupt the AX write lease without discarding text from the hidden editor.
// Terminal edits own a separate cancellation and clipboard recovery path.
static BOOL interruptSelectionReplacement(void) {
    if (!assistant.replacingSelection || !mesh_selection_unlocked()) return NO;
    assistant.replacingSelection = NO;
    assistant.ticket = ++generation;
    element = windowRef = rangeRef = nil;
    copyOnly = YES;
    assistant.suspended = !source.active;
    [assistant updateButtons];
    [assistant showSelectionStatus:label(@"Check selection or use Copy",@"请确认选区或手动复制")];
    if (!assistant.suspended) { [assistant orderFrontRegardless]; assistant.suspended = !assistant.visible; }
    return YES;
}

// Returning to the editor never restores permission to replace its selection.
static void suspendEditedPanel(void) {
    if (busy && rexDraft && assistant.edited && mesh_selection_unlocked()) {
        ++generation;
        return; // MeshRexEdit.finish owns clipboard recovery and presentation.
    }
    if (assistant.suspended || interruptSelectionReplacement() || (!source && assistant.edited && copyOnly)) return;
    // A revoked AX write may still be settling. Its callback cannot write or retire this editor.
    BOOL recovering = copyOnly && !rexDraft && assistant.resultView.string.length;
    if (!assistant.visible || (!assistant.edited && !recovering) || (busy && !recovering) ||
        !mesh_selection_unlocked()) { dismiss(); return; }
    assistant.interruptedTranslation = !assistant.runButton.enabled && assistant.inputView.string.length &&
        assistant.service.selectedItem.tag != -1 && !assistant.confirmingReplacement;
    assistant.suspended = YES;
    [assistant orderOut:nil];
    copyOnly = YES;
    rexDraft = nil;
    element = windowRef = rangeRef = nil;
    ++translationID;
    waitingRequest = 0;
    assistant.ticket = ++generation;
}
static void retireSelectionSource(NSRunningApplication *app) {
    if (!app || ![source isEqual:app]) return;
    if (busy && rexDraft && assistant.edited && mesh_selection_unlocked()) {
        ++generation;
        source = nil;
        return;
    }
    if (!assistant.edited || !mesh_selection_unlocked() || (!assistant.visible && !assistant.suspended && !assistant.replacingSelection)) {
        dismiss();
        return;
    }
    suspendEditedPanel();
    if (!assistant.suspended) return;
    source = nil;
    assistant.suspended = NO;
    copyOnly = YES;
    rexDraft = nil;
    [assistant updateButtons];
    assistant.runButton.enabled = assistant.inputView.string.length && assistant.service.selectedItem.tag != -1 && !assistant.confirmingReplacement;
    [assistant showSelectionStatus:assistant.interruptedTranslation ?
        label(@"Translate again. Copy only.",@"请重新翻译，仅可复制") : label(@"Source closed. Use Copy.",@"来源已关闭，请复制译文")];
    [assistant orderFrontRegardless];
}
static void observe(NSEvent *event) {
    if (assistant.suspended) return;
    // A cancelled AX write still owns busy until its completion callback.
    if (busy && !assistant.replacingSelection && !rexDraft && copyOnly && assistant.visible && assistant.resultView.string.length) return;
    if (busy && rexDraft && event.type == NSEventTypeScrollWheel) {
        ++generation; // Leave recovery, including the clipboard lease, to MeshRexEdit.finish.
        return;
    }
    if ((event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeRightMouseDown ||
         event.type == NSEventTypeKeyDown || event.type == NSEventTypeScrollWheel) &&
        interruptSelectionReplacement()) return;
    if (assistant.visible && assistant.edited && event.type == NSEventTypeKeyDown && event.keyCode == 53) { [assistant cancelOperation:nil]; return; }
    // An orphaned draft has no live write target. Only explicit panel actions
    // or a session boundary may discard it, never another app's global input.
    if (!source && copyOnly && assistant.visible && assistant.edited && !busy) return;
    // Consume both halves of a navigation key before selection detection.
    if (assistant.visible && assistant.edited && !busy &&
        (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp)) {
        copyOnly = YES;
        rexDraft = nil;
        [assistant updateButtons];
        return;
    }
    if (event.type == NSEventTypeKeyDown && bubble.visible && !event.isARepeat &&
        (event.modifierFlags & (NSEventModifierFlagControl|NSEventModifierFlagShift|NSEventModifierFlagCommand)) ==
            (NSEventModifierFlagControl|NSEventModifierFlagShift|NSEventModifierFlagCommand) &&
        [event.charactersIgnoringModifiers.lowercaseString isEqual:@"t"] && current(generation)) {
        [(MeshSelectionButton *)bubble.contentView.subviews.firstObject openSelection:event];
        return;
    }
    if (event.type == NSEventTypeScrollWheel && assistant.visible && assistant.edited) return;
    if (busy && (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp) &&
        event.CGEvent && CGEventGetIntegerValueField(event.CGEvent,kCGEventSourceUserData) == rexEventTag) return;
    if (busy && rexDraft && (event.type == NSEventTypeKeyDown || event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeRightMouseDown)) {
        ++generation;
        return;
    }
    if (event.type == NSEventTypeFlagsChanged) {
        if (event.keyCode == 54 || event.keyCode == 55) {
            commandReleased = (event.modifierFlags & NSEventModifierFlagCommand) ? -1 : event.timestamp;
            if (commandReleased < 0 && !busy && mesh_selection_unlocked())
                beforeCopy = NSPasteboard.generalPasteboard.changeCount;
        }
        return;
    }
    if (assistant.visible && NSPointInRect(NSEvent.mouseLocation,assistant.frame) &&
        (event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeScrollWheel)) return;
    if (busy && (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp) &&
        (event.keyCode == 8 || event.keyCode == 9) &&
        (event.modifierFlags & NSEventModifierFlagCommand)) return;
    NSPoint point = NSEvent.mouseLocation;
    if (event.type == NSEventTypeLeftMouseUp) {
        if (!dragging || !source.active) return;
        dragging = NO;
        BOOL dragged = hypot(point.x-down.x,point.y-down.y) >= 5;
        if (dragged && terminalApp(source.bundleIdentifier))
            rememberTerminalDrag(point,event.timestamp,NSPasteboard.generalPasteboard);
        if (terminalDrag.rex) return;
        if (event.clickCount >= 2 || dragged) offer(point);
        return;
    }
    if (terminalDrag.rex && (terminalCopyKey(event) || copyKey(event)) &&
        source.active && !busy && !assistant.visible) {
        terminalDrag.copyRequested = YES;
        return;
    }
    if (terminalCopyKey(event) && !busy && !assistant.visible && current(generation)) {
        offerTerminalCopy(NSPasteboard.generalPasteboard);
        return;
    }
    BOOL lateCopy = event.type == NSEventTypeKeyUp && event.keyCode == 8 &&
        recentCommand(event.timestamp) && beforeCopy >= 0;
    if ((copyKey(event) || lateCopy) && !busy && !assistant.visible && mesh_selection_unlocked()) {
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        if (!app || app.processIdentifier == getpid()) return;
        if (event.type == NSEventTypeKeyUp && (copiedRevision >= 0 || beforeCopy < 0)) return;
        NSPoint location = bubble.visible && source == app ? anchor : point;
        if (beforeCopy < 0) beforeCopy = NSPasteboard.generalPasteboard.changeCount;
        dismiss();
        source = app;
        offerCopy(NSPasteboard.generalPasteboard,beforeCopy,location,NO);
        return;
    }
    BOOL selectAll = selectAllKey(event);
    if (!selectAll && event.type == NSEventTypeKeyUp && event.keyCode == 0 &&
        recentCommand(event.timestamp) && !assistant.visible && !bubble.visible &&
        !busy && mesh_selection_unlocked()) {
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        if (app && app.processIdentifier != getpid()) {
            source = app;
            offerSelectionAction(nil,NO);
        }
        return;
    }
    if (event.type == NSEventTypeKeyUp && !selectAll && !(event.keyCode >= 123 && event.keyCode <= 126)) return;
    // A verified Select All gesture must supersede an older bubble. The menu
    // can consume key-down, so keep the key-up path even when a bubble exists.
    if (selectAll && event.isARepeat) return;
    if (event.type == NSEventTypeKeyDown && !commandSelection(event.modifierFlags)) beforeCopy = -1;
    if (event.type == NSEventTypeRightMouseDown) {
        if (!busy && mesh_selection_unlocked()) beforeCopy = NSPasteboard.generalPasteboard.changeCount;
        lastEditorPID = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
        lastEditorPoint = point;
    }
    if (assistant.visible && assistant.edited && !busy &&
        (event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeRightMouseDown ||
         (event.type == NSEventTypeKeyDown && event.keyCode == 48 && (event.modifierFlags & NSEventModifierFlagCommand)))) {
        // A click in the same app can change the selection. Keep only copy access.
        if (source.active && event.type != NSEventTypeKeyDown) {
            copyOnly = YES;
            rexDraft = nil;
            [assistant updateButtons];
            return;
        }
        suspendEditedPanel();
        return;
    }
    if (!source && (event.type == NSEventTypeScrollWheel || event.type == NSEventTypeRightMouseDown)) return;
    dismiss();
    if (busy || !mesh_selection_unlocked()) return;
    BOOL mouse = event.type == NSEventTypeLeftMouseDown;
    BOOL extend = event.type == NSEventTypeKeyUp && (event.modifierFlags & NSEventModifierFlagShift)
        && event.keyCode >= 123 && event.keyCode <= 126;
    if (!mouse && !selectAll && !extend) return;
    source = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (!source || source.processIdentifier == getpid()) return;
    down = point;
    dragging = mouse;
    if (mouse) {
        // Opening the Edit menu should not replace the last editor position.
        for (NSScreen *screen in NSScreen.screens) {
            if (!NSPointInRect(point,screen.visibleFrame)) continue;
            lastEditorPoint = point;
            lastEditorPID = source.processIdentifier;
            break;
        }
    } else if (selectAll) offerSelectionAction(nil,YES);
    else offer(point);
}

static NSDictionary *monitorMetadata(const char *options) {
    if (!options || !*options) return nil;
    NSData *data = [NSData dataWithBytes:options length:strlen(options)];
    NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![parsed isKindOfClass:NSDictionary.class] ||
        ![parsed[@"choices"] isKindOfClass:NSArray.class] ||
        ![parsed[@"languages"] isKindOfClass:NSDictionary.class]) return nil;
    for (NSDictionary *choice in parsed[@"choices"]) {
        if (![choice isKindOfClass:NSDictionary.class] ||
            ![choice[@"label"] isKindOfClass:NSString.class] ||
            ![choice[@"host"] isKindOfClass:NSString.class] ||
            ![choice[@"request"] isKindOfClass:NSDictionary.class]) return nil;
    }
    for (id name in [parsed[@"languages"] allValues])
        if (![name isKindOfClass:NSString.class]) return nil;
    if (parsed[@"palette"] && ![parsed[@"palette"] isKindOfClass:NSDictionary.class]) return nil;
    return parsed;
}

// Never carry editor contents across a change of account or runtime.
static BOOL refreshEditedPanel(NSDictionary *metadata) {
    NSString *scope = metadata[@"scope"];
    if (![scope isKindOfClass:NSString.class] || !scope.length || ![scope isEqual:serviceOptions[@"scope"]]) return NO;
    if (busy && rexDraft && assistant.edited) {
        // Invalidate pending keys. The edit still owns clipboard restoration and draft recovery.
        ++generation;
        assistant.suspended = YES;
    }
    if (!assistant.visible && !assistant.suspended) return NO;
    BOOL wasEnabled = assistant.runButton.enabled;
    serviceOptions = metadata;
    preferredService = metadata[@"preferred"];
    loadPalette(metadata[@"palette"]);
    [assistant refreshColors];
    // A preference update must not reattribute an edited result to a different service.
    NSMenuItem *previous = assistant.service.selectedItem;
    id choice = previous.representedObject;
    id target = assistant.language.selectedItem.representedObject;
    [assistant loadServices];
    NSInteger index = choice ? [assistant.service indexOfItemWithRepresentedObject:choice] : 0;
    if (index < 0 || previous.tag == -1) {
        assistant.heading.hidden = NO;
        assistant.retrySave.hidden = YES;
        assistant.heading.stringValue = label(@"Translate",@"翻译");
        ++translationID;
        waitingRequest = 0;
    }
    if ((index < 0 || previous.tag == -1) && !assistant.resultEdited) {
        [assistant.service selectItemAtIndex:0];
        assistant.language.enabled = YES;
        [assistant loadLanguages];
        [assistant resetTranslation];
        [assistant showSelectionStatus:label(@"Service unavailable. Translate with Apple.",@"服务不可用，请使用 Apple 翻译")];
        return YES;
    }
    if (index < 0 || previous.tag == -1) {
        NSString *title = previous.tag == -1 ? previous.title :
            [label(@"Unavailable · ",@"不可用 · ") stringByAppendingString:previous.title];
        NSMenuItem *missing = [[NSMenuItem alloc] initWithTitle:title action:nil keyEquivalent:@""];
        missing.tag = -1;
        [assistant.service.menu addItem:missing];
        [assistant.service selectItem:missing];
        assistant.service.toolTip = title;
        [assistant.service setAccessibilityHelp:title];
        assistant.language.enabled = assistant.runButton.enabled = NO;
        [assistant showSelectionStatus:label(@"Copy edits first. Choose Apple or another service.",@"请先复制译文，再选 Apple 或其他服务")];
    } else {
        [assistant.service selectItemAtIndex:index];
        [assistant loadLanguages];
        NSInteger language = [assistant.language indexOfItemWithRepresentedObject:target];
        if (language >= 0) {
            // The entire service request (including revision) and target
            // still match. Keep the in-flight request and its original ticket.
            [assistant.language selectItemAtIndex:language];
            [assistant.language setAccessibilityHelp:assistant.language.selectedItem.toolTip];
            assistant.runButton.enabled = wasEnabled;
        } else if (target) {
            [assistant resetTranslation];
            [assistant showSelectionStatus:label(@"Target changed. Translate again.",@"目标语言已变更，请重新翻译")];
        }
    }
    [assistant updateButtons];
    return YES;
}

static void installMonitorMetadata(NSDictionary *metadata) {
    serviceOptions = metadata;
    preferredService = metadata[@"preferred"];
    if (metadata) loadPalette(metadata[@"palette"]);
}

bool mesh_selection_monitor(bool enable, const char *options) {
    NSCAssert(NSThread.isMainThread, @"AppKit thread required");
    NSDictionary *metadata = enable && mesh_selection_unlocked() ? monitorMetadata(options) : nil;
    if (metadata && menuUnavailable && monitor) {
        menuUnavailable = NO;
        watchMenus(NSWorkspace.sharedWorkspace.frontmostApplication);
    }
    // A palette refresh may carry a WebView preference read before the last
    // native save. Do not replay it or invalidate the in-flight save.
    if (metadata && serviceOptions && [metadata[@"scope"] isEqual:serviceOptions[@"scope"]] &&
        [metadata[@"choices"] isEqual:serviceOptions[@"choices"]] &&
        [metadata[@"languages"] isEqual:serviceOptions[@"languages"]] &&
        ([metadata[@"paletteOnly"] isEqual:@YES] ||
         [metadata[@"preferred"] isEqual:serviceOptions[@"preferred"]]) && monitor) {
        NSMutableDictionary *updated = [serviceOptions mutableCopy];
        updated[@"palette"] = metadata[@"palette"];
        serviceOptions = updated;
        loadPalette(metadata[@"palette"]);
        [assistant refreshColors];
        return monitor != nil;
    }
    if (metadata && [metadata[@"scope"] isEqual:serviceOptions[@"scope"]] && assistant.replacingSelection)
        interruptSelectionReplacement();
    if (metadata && refreshEditedPanel(metadata)) return monitor != nil;
    dismiss();
    if (monitor) [NSEvent removeMonitor:monitor];
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    if (activation) [center removeObserver:activation];
    if (termination) [center removeObserver:termination];
    monitor = activation = termination = nil;
    menuUnavailable = NO;
    watchMenus(nil);

    ++preferenceRevision;
    preferredService = unsavedProvider = nil;
    serviceOptions = nil;
    assistant = nil;
    onlineFlights = nil;
    palette = nil;
    [assistant.service removeAllItems];
    if (!enable || !mesh_selection_unlocked()) return !enable;
    if (options && *options && !metadata) return false;
    installMonitorMetadata(metadata);
    watchMenus(NSWorkspace.sharedWorkspace.frontmostApplication);
    termination = [center addObserverForName:NSWorkspaceDidTerminateApplicationNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            retireSelectionSource(note.userInfo[NSWorkspaceApplicationKey]);
        }];
    activation = [center addObserverForName:NSWorkspaceDidActivateApplicationNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            if (!source.active) suspendEditedPanel();
            else if (assistant.suspended) {
                // Suspension already dropped every write target. Local editing and
                // copying may resume without Accessibility permission.
                if (assistant.ticket == generation && mesh_selection_unlocked() &&
                    source.active && !source.terminated && copyOnly) {
                    assistant.suspended = NO;
                    [assistant updateButtons];
                    assistant.runButton.enabled = assistant.inputView.string.length && assistant.service.selectedItem.tag != -1;
                    [assistant showSelectionStatus:assistant.interruptedTranslation ?
                        label(@"Translate again. Copy only.",@"请重新翻译，仅可复制") : label(@"Selection changed. Use Copy.",@"选区已更改，请复制译文")];
                    [assistant orderFrontRegardless];
                } else dismiss();
            }
            watchMenus(note.userInfo[NSWorkspaceApplicationKey]);
        }];
    monitor = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown |
        NSEventMaskLeftMouseUp | NSEventMaskRightMouseDown | NSEventMaskKeyDown |
        NSEventMaskKeyUp | NSEventMaskFlagsChanged | NSEventMaskScrollWheel handler:^(NSEvent *event) {
            observe(event);
        }];
    if (!monitor) {
        mesh_selection_monitor(false, NULL);
        return false;
    }
    return true;
}

// Validate only the inserted span, never the rest of the editor. A target
// without readable range evidence gets the copy fallback, not a second paste.
static BOOL insertedTextMatches(id focus, id selection, NSString *replacement) {
    CFRange before, caret;
    if (!replacement.length || replacement.length > 8000 ||
        !readAXValue(selection,kAXValueCFRangeType,&before) || before.location < 0 || before.length <= 0 ||
        !readAXValue(attr(focus,@"AXSelectedTextRange"),kAXValueCFRangeType,&caret) ||
        caret.length != 0 || caret.location < before.location ||
        caret.location - before.location != (CFIndex)replacement.length) return NO;
    CFRange span = CFRangeMake(before.location, (CFIndex)replacement.length);
    id query = CFBridgingRelease(AXValueCreate(kAXValueCFRangeType,&span));
    id text = axParameter(focus,kAXStringForRangeParameterizedAttribute,query);
    return [text isKindOfClass:NSString.class] && [text isEqual:replacement];
}

static void applySelection(uint64_t ticket, NSString *replacement, void (^done)(BOOL)) {
    if (!mesh_selection_unlocked() || busy || ticket != generation || !original || source.terminated || !AXIsProcessTrusted()) {
        done(false); return;
    }
    busy = YES;
    replacement = [replacement copy];
    later(250, ^{
        inspect(ticket, ^(NSString *value, id focus, id window, id range) {
            busy = NO;
            if (!current(ticket) || ![value isEqual:original] || !element || !rangeRef ||
                ![element isEqual:focus] || ![rangeRef isEqual:range] ||
                (windowRef && ![windowRef isEqual:window])) {
                done(false); return;
            }
            // Write only to the captured accessibility element. A process-wide
            // paste can be redirected by a change of first responder.
            pid_t pid = source.processIdentifier;
            NSString *expected = original;
            busy = YES;
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
                id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
                AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app,0.2);
                Boolean writable = false;
                AXUIElementRef target = (__bridge AXUIElementRef)focus;
                BOOL ready = AXUIElementIsAttributeSettable(target,kAXSelectedTextAttribute,&writable) == kAXErrorSuccess &&
                    writable && [focus isEqual:attr(app,@"AXFocusedUIElement")] &&
                    (!window || [window isEqual:attr(app,@"AXFocusedWindow")]) &&
                    ![attr(focus,@"AXSubrole") isEqual:@"AXSecureTextField"] &&
                    [expected isEqual:attr(focus,@"AXSelectedText")] &&
                    [range isEqual:attr(focus,@"AXSelectedTextRange")];
                __block BOOL authorized = NO;
                if (ready) dispatch_sync(dispatch_get_main_queue(), ^{ authorized = current(ticket); });
                BOOL verified = authorized && [range isEqual:attr(focus,@"AXSelectedTextRange")] &&
                    AXUIElementSetAttributeValue(target,kAXSelectedTextAttribute,(__bridge CFStringRef)replacement) == kAXErrorSuccess &&
                    insertedTextMatches(focus,range,replacement);
                dispatch_async(dispatch_get_main_queue(), ^{
                    busy = NO;
                    if (!current(ticket)) {
                        if (ticket == generation) interruptSelectionReplacement();
                        done(false);
                        return;
                    }
                    if (verified) dismiss();
                    else {
                        copyOnly = YES;
                        [assistant updateButtons];
                    }
                    done(verified);
                });
            });
        });
    });
}

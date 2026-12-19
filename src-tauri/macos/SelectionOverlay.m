#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

// Only the AppKit main queue owns the monitor, selection ticket and floating panel.
static void hideAssistant(void);
extern bool mesh_selection_unlocked(void);
static id monitor, activation;
static NSPanel *bubble;
static NSRunningApplication *source;
static NSPoint down;
static uint64_t generation;
static NSString *original;
static id element, windowRef, rangeRef;
static BOOL dragging, busy;

bool mesh_selection_trusted(bool request) {
    if (!request) return AXIsProcessTrusted();
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)@{
        (__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES
    });
}

static void dismiss(void) {
    ++generation;
    hideAssistant();
    [bubble orderOut:nil];
    source = nil;
    original = nil;
    element = windowRef = rangeRef = nil;
    dragging = NO;
}

// An explicit bubble click (including WeChat and Option-click) or replace
// action can navigate to Settings. Never offer translation over a TCC dialog.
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

typedef void (^ReadResult)(NSString *, id, id, id);
static void inspect(uint64_t ticket, ReadResult done) {
    if (!current(ticket)) { done(nil,nil,nil,nil); return; }
    pid_t pid = source.processIdentifier;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
        AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app, 0.2);
        id focus = attr(app, @"AXFocusedUIElement");
        id window = attr(app, @"AXFocusedWindow");
        BOOL secure = [attr(focus, @"AXSubrole") isEqual:@"AXSecureTextField"];
        id range = secure ? nil : attr(focus, @"AXSelectedTextRange");
        id text = secure ? nil : attr(focus, @"AXSelectedText");
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!current(ticket) || secure) { done(nil,nil,nil,nil); return; }
            if ([text isKindOfClass:NSString.class] && [text length]) {
                done(text,focus,window,range);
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
static uint64_t preferenceRevision;

static NSString *providerForChoice(NSDictionary *choice) {
    return choice[@"request"][@"online"][@"purpose"][@"selection"][@"provider"] ?: @"system";
}
static void applySelection(uint64_t, NSString *, void (^)(BOOL));
static uint64_t translationID;
static uint64_t replaceRequest;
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
@property(nonatomic,strong) NSButton *runButton, *applyButton, *clipboardButton;
@property(nonatomic,strong) NSTextField *statusLine, *sourceLabel;
@property(nonatomic) NSTimeInterval started;
@property(nonatomic) BOOL download;
@property(nonatomic) uint64_t ticket;
@end

static MeshSelectionPanel *assistant;
static NSPoint anchor;

@implementation MeshSelectionPanel
- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return NO; }
- (void)cancelOperation:(id)sender { dismiss(); }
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
    [self caption:label(@"Translation",@"译文") frame:NSMakeRect(27,129,88,17)].textColor = palette[@"primary"];
    _statusLine = [self caption:@"" frame:NSMakeRect(119,129,353,17)];
    _statusLine.alignment = NSTextAlignmentRight;
    _statusLine.lineBreakMode = NSLineBreakByTruncatingTail;
    [self caption:label(@"↩ Translate    ⇧↩ New line",@"↩ 翻译    ⇧↩ 换行") frame:NSMakeRect(16,19,190,17)];
    _clipboardButton = [self action:label(@"Copy  ⌘↩",@"复制  ⌘↩") selector:@selector(copyResult:) frame:NSMakeRect(214,12,94,32)];
    _applyButton = [self action:label(@"Translate & Replace",@"翻译并替换") selector:@selector(replace:) frame:NSMakeRect(318,12,168,32)];
    _applyButton.toolTip = label(@"Replace the original selection (⌥↩)",@"替换原选区 (⌥↩)");
    return self;
}
- (void)sendEvent:(NSEvent *)event {
    BOOL editing = [self.firstResponder isKindOfClass:NSTextView.class];
    if (event.type == NSEventTypeKeyDown && (!editing || ![(NSTextView *)self.firstResponder hasMarkedText])) {
        if (event.keyCode == 53) { dismiss(); return; }
        if (event.keyCode == 36 || event.keyCode == 76) {
            if (event.modifierFlags & NSEventModifierFlagCommand) [self.clipboardButton performClick:nil];
            else if (event.modifierFlags & NSEventModifierFlagOption) [self.applyButton performClick:nil];
            else if (editing && (event.modifierFlags & NSEventModifierFlagShift)) [(NSTextView *)self.firstResponder insertNewline:nil];
            else [self.runButton performClick:nil];
            return;
        }
    }
    [super sendEvent:event];
}
- (void)updateButtons {
    self.clipboardButton.enabled = self.resultView.string.length > 0;
    self.applyButton.enabled = self.clipboardButton.enabled && original &&
        [self.resultView.string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length &&
        ![self.resultView.string isEqual:original] && self.resultView.string.length <= 4000;
}
- (void)loadLanguages {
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
}
- (void)loadServices {
    [self.service removeAllItems];
    [self.service addItemWithTitle:label(@"Apple · On device",@"Apple · 本机翻译")];
    for (NSDictionary *choice in serviceOptions[@"choices"]) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:choice[@"label"] action:nil keyEquivalent:@""];
        item.representedObject = choice;
        item.toolTip = choice[@"host"];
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
    [self loadLanguages];
    [self changeTarget:sender];
    NSDictionary *choice = self.service.selectedItem.representedObject;
    preferredService = providerForChoice(choice);
    NSDictionary *identity = [serviceOptions[@"choices"] firstObject][@"request"];
    if (!identity[@"owner"] || !identity[@"account"]) return;
    NSDictionary *payload = @{@"owner":identity[@"owner"], @"account":identity[@"account"],
        @"selection":@{@"provider":preferredService,
            @"revision":choice[@"request"][@"online"][@"relay_revision"] ?: NSNull.null}};
    NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    NSString *json = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    if (!json) return;
    // Order rapid changes without waiting for profile I/O on the main thread.
    static dispatch_queue_t writer;
    if (!writer) writer = dispatch_queue_create("mesh.selection.preference", DISPATCH_QUEUE_SERIAL);
    uint64_t revision = ++preferenceRevision;
    uint64_t ticket = self.ticket;
    dispatch_async(writer, ^{
        if (mesh_selection_remember(json.UTF8String)) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (revision != preferenceRevision) return;
            preferredService = serviceOptions[@"preferred"];
            if (ticket == generation && self.visible)
                self.statusLine.stringValue = label(@"Could not save service",@"未能保存翻译服务");
        });
    });
}
- (void)resetTranslation {
    ++translationID;
    waitingRequest = 0;
    self.download = NO;
    replaceRequest = 0;
    self.sourceLabel.stringValue = [NSString stringWithFormat:label(@"Source    %lu chars",@"原文    %lu 字符"),(unsigned long)self.inputView.string.length];
    self.runButton.title = label(@"Translate  ↩",@"翻译  ↩");
    self.runButton.enabled = self.inputView.string.length > 0;
    self.resultView.string = @"";
    NSDictionary *choice = self.service.selectedItem.representedObject;
    self.statusLine.stringValue = choice ? [NSString stringWithFormat:label(@"Service · %@",@"翻译服务 · %@"),choice[@"host"]] : @"";
    self.statusLine.toolTip = self.statusLine.stringValue;
    [self updateButtons];
}
- (void)textDidChange:(NSNotification *)note {
    if (note.object == self.inputView) [self resetTranslation];
    else { ++translationID; self.runButton.enabled = YES; [self updateButtons]; }
}
- (void)changeTarget:(id)sender { [self resetTranslation]; [self run:nil]; }
- (void)run:(id)sender {
    if (!self.runButton.enabled || self.ticket != generation || !mesh_selection_unlocked()) return;
    BOOL prepare = self.download;
    [self resetTranslation];
    if (self.inputView.string.length > 4000) {
        self.statusLine.stringValue = label(@"Select up to 4,000 characters",@"请选择不超过 4000 字的内容");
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
    self.statusLine.stringValue = service ? [NSString stringWithFormat:label(@"Translating · %@",@"翻译中 · %@"),choice[@"host"]] : label(@"Translating…",@"翻译中…");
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
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    [pb clearContents];
    if ([pb setString:self.resultView.string forType:NSPasteboardTypeString])
        self.statusLine.stringValue = label(@"Copied",@"已复制");
}
- (void)replace:(id)sender {
    if (!self.applyButton.enabled || self.ticket != generation || !mesh_selection_unlocked()) return;
    if (!selectionAccess()) return;
    if (!source.active) {
        self.statusLine.stringValue = label(@"Source changed. Use Copy.",@"来源已变化，请手动复制");
        return;
    }
    uint64_t ticket = self.ticket;
    [self orderOut:nil];
    applySelection(ticket,replacementText(original,self.resultView.string),^(BOOL ok) {
        if (!ok && ticket == generation && source.active && mesh_selection_unlocked() && selectionAccess()) {
            self.statusLine.stringValue = label(@"Check selection or use Copy",@"请确认选区或手动复制");
            [self makeKeyAndOrderFront:nil];
        }
    });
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
            assistant.statusLine.stringValue = [NSString stringWithFormat:@"✓  %@   ·   %.2f s", assistant.service.title, NSProcessInfo.processInfo.systemUptime - assistant.started];
        } else if (status == 2 && assistant.service.indexOfSelectedItem == 0) {
            assistant.download = YES;
            assistant.runButton.title = label(@"Download",@"下载语言包");
            assistant.statusLine.stringValue = label(@"Language pack needed",@"需要下载语言包");
        } else {
            assistant.statusLine.stringValue = status == 1 ? label(@"Choose another language",@"请选择其他目标语言") :
                label(@"Translation unavailable",@"翻译暂不可用");
        }
        [assistant updateButtons];
        if (request == replaceRequest && !status && assistant.applyButton.enabled)
            [assistant replace:nil];
    });
}

static void hideAssistant(void) {
    if (!assistant || (!assistant.visible && !original)) return;
    replaceRequest = 0;
    ++translationID;
    [assistant orderOut:nil];
    assistant.inputView.string = @"";
    assistant.resultView.string = @"";
    [assistant.inputView.undoManager removeAllActions];
    [assistant.resultView.undoManager removeAllActions];
}

static void showAssistant(NSString *error, BOOL replace) {
    if (!assistant) assistant = [MeshSelectionPanel new];
    [assistant loadServices];
    // Option-click is the explicit local-only shortcut. Preserve the saved menu choice.
    if (replace) {
        [assistant.service selectItemAtIndex:0];
        [assistant loadLanguages];
    }
    assistant.ticket = generation;
    assistant.inputView.string = original ?: @"";
    [assistant resetTranslation];
    BOOL han = [original rangeOfString:@"\\p{Han}" options:NSRegularExpressionSearch].location != NSNotFound;
    [assistant.language selectItemAtIndex:han ? 0 : 1];
    NSScreen *screen = bubble.screen ?: NSScreen.mainScreen;
    for (NSScreen *candidate in NSScreen.screens)
        if (NSPointInRect(anchor,candidate.frame)) { screen = candidate; break; }
    [assistant setFrame:panelFrame(anchor,screen.visibleFrame) display:NO];
    [assistant orderFrontRegardless];
    [assistant makeKeyWindow];
    if (error) assistant.statusLine.stringValue = error;
    else {
        [assistant makeFirstResponder:assistant.inputView];
        [assistant.inputView setSelectedRange:NSMakeRange(original.length,0)];
        [assistant run:nil];
        if (replace && !assistant.runButton.enabled) replaceRequest = translationID;
    }
    uint64_t ticket = generation;
    later(120000, ^{ if (ticket == generation) dismiss(); });
}

@interface MeshSelectionButton : NSButton
@end
@implementation MeshSelectionButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)openSelection:(id)sender {
    if (busy) return;
    BOOL replace = (NSApp.currentEvent.modifierFlags & NSEventModifierFlagOption) != 0;
    [bubble orderOut:nil];
    if (!mesh_selection_unlocked()) { dismiss(); return; }
    if (!selectionAccess()) return;
    busy = YES;
    uint64_t ticket = generation;
    inspect(ticket, ^(NSString *text, id focus, id window, id range) {
        busy = NO;
        if (ticket == generation && mesh_selection_unlocked() && source.active && !selectionAccess()) return;
        if (!current(ticket)) return;
        if (text.length > 8000 || [text containsString:@"\0"] ||
            ![text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) {
            showAssistant(label(@"Select text and try again",@"请重新选择文字"), NO);
            return;
        }
        original = text;
        element = focus;
        windowRef = window;
        rangeRef = range;
        showAssistant(nil, replace);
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
    NSButton *button = (NSButton *)bubble.contentView.subviews.firstObject;
    button.image = NSApp.applicationIconImage;
    NSString *name = @"Apple";
    for (NSDictionary *choice in serviceOptions[@"choices"])
        if ([providerForChoice(choice) isEqual:preferredService]) name = choice[@"label"];
    button.toolTip = [NSString stringWithFormat:label(@"Mesh Talk · Translate with %@ · ⌥-click to replace on device",@"Mesh Talk · 使用 %@ 翻译 · ⌥ 点按本机翻译并替换"),name];
    [button setAccessibilityLabel:button.toolTip];
}

static void showBubble(NSPoint point, BOOL pointerGesture) {
    anchor = point;
    prepareBubble();
    // Leave room for an existing selection bar on the other side of the pointer.
    BOOL beside = pointerGesture && [NSRunningApplication runningApplicationsWithBundleIdentifier:@"top.xy.msnip"].count > 0;
    for (NSScreen *screen in NSScreen.screens) {
        if (!NSPointInRect(point,screen.frame)) continue;
        NSRect f = screen.visibleFrame;
        [bubble setFrameOrigin:NSMakePoint(MAX(NSMinX(f),MIN(point.x+(beside ? 42 : -28),NSMaxX(f)-NSWidth(bubble.frame))),
                                          MAX(NSMinY(f),MIN(point.y+15,NSMaxY(f)-NSHeight(bubble.frame))))];
        [bubble orderFrontRegardless];
        uint64_t ticket = generation;
        later(8000, ^{ if (ticket == generation && bubble.visible) dismiss(); });
        break;
    }
}

static void offer(NSPoint point) {
    if ([source.bundleIdentifier isEqual:@"com.tencent.xinWeChat"]) {
        showBubble(point,YES);
        return;
    }
    uint64_t ticket = generation;
    later(90, ^{
        if (!current(ticket) || busy) return;
        // Passive AX reads can be superseded by Command-A. Only clipboard
        // operations need exclusive access.
        inspect(ticket, ^(NSString *text, id focus, id window, id range) {
            (void)focus; (void)window; (void)range;
            if (current(ticket) && !busy && !bubble.visible && !assistant.visible && text.length && text.length <= 8000) showBubble(point,YES);
        });
    });
}

// Menus can consume Command-A before an NSEvent key-down reaches our monitor.
// Keep just one observer for the active external app. AX calls run off AppKit.
static id menuObserver;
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
    if (hasEditor && editor.size.height <= 320)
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
static void probeSelectAll(id menuItem, BOOL shortcutUsed, BOOL retry) {
    uint64_t ticket = generation;
    pid_t pid = source.processIdentifier;
    BOOL rangeOnly = !menuItem && !shortcutUsed;
    if (rangeOnly && pendingRangeTicket == ticket) return;
    if (rangeOnly) pendingRangeTicket = ticket;
    BOOL wechat = [source.bundleIdentifier isEqual:@"com.tencent.xinWeChat"];
    NSPoint fallback = lastEditorPID == pid ? lastEditorPoint : NSEvent.mouseLocation;
    later(retry ? 90 : 160, ^{
        if (rangeOnly && pendingRangeTicket == ticket) pendingRangeTicket = UINT64_MAX;
        if (!current(ticket) || assistant.visible || busy || bubble.visible) return;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
            AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app,0.2);
            if (menuItem) {
                AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)menuItem,0.2);
                if (!selectAllItem(attr(menuItem,@"AXTitle"),attr(menuItem,@"AXMenuItemCmdChar"),
                    attr(menuItem,@"AXMenuItemCmdModifiers"))) return;
            }
            id focus = attr(app,@"AXFocusedUIElement");
            if ([attr(focus,@"AXSubrole") isEqual:@"AXSecureTextField"]) return;
            id range = attr(focus,@"AXSelectedTextRange");
            CFRange selected = {0,0};
            BOOL hasRange = readAXValue(range,kAXValueCFRangeType,&selected);
            // A selection change or menu close alone needs a verified full range.
            if (rangeOnly && (!hasRange || !fullRange(selected,attr(focus,@"AXNumberOfCharacters")))) return;
            if (hasRange && selected.length > 8000) return;
            if (!wechat && (!hasRange || selected.length <= 0)) {
                id text = attr(focus,@"AXSelectedText");
                if (![text isKindOfClass:NSString.class] || ![text length]) {
                    // Some editors commit the selection after handling the command.
                    // The menu action was already verified. Never retry a stale gesture.
                    if (retry) dispatch_async(dispatch_get_main_queue(), ^{
                        if (current(ticket) && !busy && !assistant.visible && !bubble.visible)
                            probeSelectAll(nil,YES,NO);
                    });
                    return;
                }
                if ([text length] > 8000) return;
            }
            CGRect glyph = CGRectZero;
            if (hasRange && selected.location >= 0 && selected.length > 0 &&
                selected.location <= LONG_MAX - selected.length) {
                CFRange last = CFRangeMake(selected.location+selected.length-1,1);
                glyph = rangeBounds(focus,CFBridgingRelease(AXValueCreate(kAXValueCFRangeType,&last)));
            }
            CGRect editor = editorBounds(focus);
            CGRect bounds = visibleGlyph(glyph,editor) ? CGRectZero : rangeBounds(focus,range);
            dispatch_async(dispatch_get_main_queue(), ^{
                if (!current(ticket) || busy || assistant.visible || bubble.visible) return;
                NSPoint point = selectAllAnchor(glyph,bounds,editor,NSMaxY(NSScreen.screens.firstObject.frame),fallback);
                BOOL visible = NO;
                for (NSScreen *screen in NSScreen.screens)
                    if (NSPointInRect(point,screen.frame)) { visible = YES; break; }
                dragging = NO;
                showBubble(visible ? point : fallback,NO);
            });
        });
    });
}

static void offerSelectAll(id menuItem, BOOL shortcutUsed) {
    probeSelectAll(menuItem,shortcutUsed,YES);
}

static void menuSelection(AXObserverRef observer, AXUIElementRef element, CFStringRef name, void *context) {
    (void)context;
    // Ignore typing and pointer selection without querying the editor.
    if (CFEqual(name,kAXSelectedTextChangedNotification) &&
        (dragging || (!commandSelection(NSEvent.modifierFlags) && !recentCommand(NSProcessInfo.processInfo.systemUptime)))) return;
    if ((__bridge id)observer != menuObserver || busy || assistant.visible || bubble.visible ||
        !mesh_selection_unlocked()) return;
    NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
    pid_t pid = 0;
    if (AXUIElementGetPid(element,&pid) != kAXErrorSuccess || pid != app.processIdentifier) return;
    source = app;
    offerSelectAll(CFEqual(name,kAXMenuItemSelectedNotification) ? (__bridge id)element : nil,NO);
}

static void watchMenus(NSRunningApplication *app) {
    uint64_t ticket = ++observerGeneration;
    if (menuObserver) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(),AXObserverGetRunLoopSource((__bridge AXObserverRef)menuObserver),kCFRunLoopCommonModes);
        menuObserver = nil;
    }
    lastEditorPID = 0;
    commandReleased = -1;
    pid_t pid = app.processIdentifier;
    if (!app || pid == getpid() || !AXIsProcessTrusted() || !mesh_selection_unlocked()) return;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0), ^{
        AXObserverRef ref = NULL;
        if (AXObserverCreate(pid,menuSelection,&ref) != kAXErrorSuccess) return;
        id observer = CFBridgingRelease(ref);
        AXUIElementRef target = AXUIElementCreateApplication(pid);
        AXUIElementSetMessagingTimeout(target,0.2);
        AXObserverAddNotification(ref,target,kAXMenuItemSelectedNotification,NULL);
        AXObserverAddNotification(ref,target,kAXMenuClosedNotification,NULL);
        AXObserverAddNotification(ref,target,kAXSelectedTextChangedNotification,NULL);
        CFRelease(target);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (ticket != observerGeneration || !app.active || !mesh_selection_unlocked()) return;
            menuObserver = observer;
            CFRunLoopAddSource(CFRunLoopGetMain(),AXObserverGetRunLoopSource((__bridge AXObserverRef)observer),kCFRunLoopCommonModes);
        });
    });
}

static void observe(NSEvent *event) {
    if (event.type == NSEventTypeFlagsChanged) {
        if (event.keyCode == 54 || event.keyCode == 55)
            commandReleased = (event.modifierFlags & NSEventModifierFlagCommand) ? -1 : event.timestamp;
        return;
    }
    if (assistant.visible && NSPointInRect(NSEvent.mouseLocation,assistant.frame) &&
        (event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeScrollWheel)) return;
    if (busy && event.type == NSEventTypeKeyDown &&
        (event.keyCode == 8 || event.keyCode == 9) &&
        (event.modifierFlags & NSEventModifierFlagCommand)) return;
    NSPoint point = NSEvent.mouseLocation;
    if (event.type == NSEventTypeLeftMouseUp) {
        if (!dragging || !source.active) return;
        dragging = NO;
        if (event.clickCount >= 2 || hypot(point.x-down.x,point.y-down.y) >= 5)
            offer(point);
        return;
    }
    BOOL selectAll = selectAllKey(event);
    if (!selectAll && event.type == NSEventTypeKeyUp && event.keyCode == 0 &&
        recentCommand(event.timestamp) && !assistant.visible && !bubble.visible &&
        !busy && mesh_selection_unlocked()) {
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        if (app && app.processIdentifier != getpid()) {
            source = app;
            offerSelectAll(nil,NO);
        }
        return;
    }
    if (event.type == NSEventTypeKeyUp && !selectAll && !(event.keyCode >= 123 && event.keyCode <= 126)) return;
    if (selectAll && (event.isARepeat || (event.type == NSEventTypeKeyUp && bubble.visible))) return;
    if (event.type == NSEventTypeRightMouseDown) {
        lastEditorPID = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
        lastEditorPoint = point;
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
    } else if (selectAll) offerSelectAll(nil,YES);
    else offer(point);
}

void mesh_selection_monitor(bool enable, const char *options) {
    NSCAssert(NSThread.isMainThread, @"AppKit thread required");
    dismiss();
    if (monitor) [NSEvent removeMonitor:monitor];
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    if (activation) [center removeObserver:activation];
    monitor = activation = nil;
    watchMenus(nil);

    ++preferenceRevision;
    preferredService = nil;
    serviceOptions = nil;
    assistant = nil;
    onlineFlights = nil;
    palette = nil;
    [assistant.service removeAllItems];
    if (!enable || !mesh_selection_unlocked()) return;
    if (options && *options) {
        NSData *data = [NSData dataWithBytes:options length:strlen(options)];
        NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        if (![parsed isKindOfClass:NSDictionary.class] ||
            ![parsed[@"choices"] isKindOfClass:NSArray.class] ||
            ![parsed[@"languages"] isKindOfClass:NSDictionary.class]) return;
        for (NSDictionary *choice in parsed[@"choices"]) {
            if (![choice isKindOfClass:NSDictionary.class] ||
                ![choice[@"label"] isKindOfClass:NSString.class] ||
                ![choice[@"host"] isKindOfClass:NSString.class] ||
                ![choice[@"request"] isKindOfClass:NSDictionary.class]) return;
        }
        for (id name in [parsed[@"languages"] allValues])
            if (![name isKindOfClass:NSString.class]) return;
        if (parsed[@"palette"] && ![parsed[@"palette"] isKindOfClass:NSDictionary.class]) return;
        serviceOptions = parsed;
        loadPalette(parsed[@"palette"]);
        preferredService = parsed[@"preferred"];
    }
    watchMenus(NSWorkspace.sharedWorkspace.frontmostApplication);
    activation = [center addObserverForName:NSWorkspaceDidActivateApplicationNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            if (!source.active) dismiss();
            watchMenus(note.userInfo[NSWorkspaceApplicationKey]);
        }];
    monitor = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown |
        NSEventMaskLeftMouseUp | NSEventMaskRightMouseDown | NSEventMaskKeyDown |
        NSEventMaskKeyUp | NSEventMaskFlagsChanged | NSEventMaskScrollWheel handler:^(NSEvent *event) {
            observe(event);
        }];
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
            if (!current(ticket) || ![value isEqual:original] ||
                (!element && !windowRef) || (element && ![element isEqual:focus]) ||
                (windowRef && ![windowRef isEqual:window]) || (rangeRef && ![rangeRef isEqual:range])) {
                done(false); return;
            }
            NSPasteboard *board = NSPasteboard.generalPasteboard;
            NSInteger count = board.changeCount;
            NSArray *saved = backup(board);
            if (!saved || count != board.changeCount || !current(ticket)) { done(false); return; }
            [board clearContents];
            BOOL ok = [board setString:replacement forType:NSPasteboardTypeString];
            NSInteger written = board.changeCount;
            if (ok) shortcut(source.processIdentifier, 9);
            dismiss();
            busy = YES;
            later(350, ^{
                restore(board,saved,written);
                busy = NO;
                done(ok);
            });
        });
    });
}

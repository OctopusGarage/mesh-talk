#import <ApplicationServices/ApplicationServices.h>
static bool trusted = true;
#define AXIsProcessTrusted() trusted
#define AXIsProcessTrustedWithOptions(...) false
#import <AppKit/AppKit.h>
static NSPasteboard *editBoard;
static NSString *editLine, *editModel;
static NSUInteger editSelected;
static NSString *pendingEcho;
static BOOL delayBackspace;
static BOOL stallEdit, changeBoard, changedWindow;
static NSMutableArray *editKeys;
static int keyDown = -1;

@interface NSPasteboard (MeshFixture)
@property(class,readonly) NSPasteboard *fixtureBoard;
@end
@implementation NSPasteboard (MeshFixture)
+ (NSPasteboard *)fixtureBoard {return editBoard;}
@end
#define generalPasteboard fixtureBoard

// Intercept every synthetic event before it can reach any real application.
static void fixturePost(pid_t pid, CGEventRef event) {
    NSCAssert(pid == getpid() && editLine && NSThread.isMainThread,@"unexpected injection");
    int key = (int)CGEventGetIntegerValueField(event,kCGKeyboardEventKeycode);
    CGEventFlags flags = CGEventGetFlags(event);
    NSCAssert((key==51 && !flags) || (key==9 && flags==kCGEventFlagMaskCommand) ||
        ((key==14 || key==32) && flags==kCGEventFlagMaskControl),@"unexpected key");
    if (CGEventGetType(event)==kCGEventKeyDown) {
        NSCAssert(keyDown==-1,@"key still down");
        keyDown=key;
        return;
    }
    NSCAssert(keyDown==key && CGEventGetType(event)==kCGEventKeyUp,@"bad release");
    keyDown=-1;
    [editKeys addObject:@(key)];
    if (stallEdit) return;
    if (changeBoard) {
        [editBoard clearContents];
        [editBoard setString:@"new" forType:NSPasteboardTypeString];
    }
    if (key==14) editSelected=0;
    if (key==32) editLine=@"";
    NSCAssert(!pendingEcho,@"key posted before previous echo");
    if (key==51) {
        NSString *next=[editLine substringToIndex:
            [editLine rangeOfComposedCharacterSequenceAtIndex:editLine.length-1].location];
        if (delayBackspace) pendingEcho=next;
        else editLine=next;
    }
    if (key==9) editLine=[editLine stringByAppendingString:[editBoard stringForType:NSPasteboardTypeString]];
}
#define CGEventPostToPid fixturePost

static int reads;
static AXError fixtureAttribute(AXUIElementRef obj, CFStringRef key, CFTypeRef *value) {
    if (CFEqual(key,kAXFocusedUIElementAttribute)) *value=CFRetain(obj);
    else if (CFEqual(key,kAXRoleAttribute)) *value=CFBridgingRetain(@"AXTextArea");
    else if (editLine && CFEqual(key,kAXWindowAttribute)) *value=changedWindow ? CFBridgingRetain(@"changed") : CFRetain(obj);
    else if (editLine && CFEqual(key,kAXInsertionPointLineNumberAttribute)) *value=CFBridgingRetain(@3);
    else if (editLine && (CFEqual(key,kAXSelectedTextRangeAttribute) || CFEqual(key,kAXVisibleCharacterRangeAttribute))) {
        CFRange range=CFEqual(key,kAXSelectedTextRangeAttribute) ?
            CFRangeMake(2+editLine.length-editSelected,editSelected) : CFRangeMake(0,1024);
        *value=AXValueCreate(kAXValueCFRangeType,&range);
    }
    else if (CFEqual(key,kAXSelectedTextRangeAttribute)) {
        CFRange selection=CFRangeMake(0,++reads==1?0:5);
        *value=AXValueCreate(kAXValueCFRangeType,&selection);
    } else if (CFEqual(key,kAXNumberOfCharactersAttribute)) *value=CFBridgingRetain(@5);
    else return kAXErrorNoValue;
    return kAXErrorSuccess;
}
static BOOL mockCells, wideCells, failCell, secondRow;
static int positionReads, stringReads;
static AXError fixtureParameter(AXUIElementRef obj, CFStringRef key, CFTypeRef parameter, CFTypeRef *value) {
    (void)obj;
    if (editLine && CFEqual(key,kAXRangeForLineParameterizedAttribute)) {
        CFRange row=[(__bridge NSNumber *)parameter intValue]==3 ?
            CFRangeMake(0,editLine.length+3) : [(__bridge NSNumber *)parameter intValue]==4 ?
            CFRangeMake(550,1) : CFRangeMake(600,editModel.length);
        *value=AXValueCreate(kAXValueCFRangeType,&row);
        return kAXErrorSuccess;
    }
    if (editLine && CFEqual(key,kAXStringForRangeParameterizedAttribute)) {
        CFRange row;
        if (!AXValueGetValue(parameter,kAXValueCFRangeType,&row)) return kAXErrorNoValue;
        if (row.location==2 && row.length==(CFIndex)editLine.length) {
            *value=CFBridgingRetain(editLine);
            return kAXErrorSuccess;
        }
        *value=CFBridgingRetain(row.location==0 ? [NSString stringWithFormat:@"› %@\n",editLine] : row.location==550 ? @"\n" : editModel);
        // Complete one stale snapshot before the next read sees the deletion.
        if (row.location==600 && pendingEcho) {
            editLine=pendingEcho;
            pendingEcho=nil;
        }
        return kAXErrorSuccess;
    }
    if (!mockCells) return kAXErrorNoValue;
    if (CFEqual(key,kAXRangeForPositionParameterizedAttribute)) {
        CGPoint point;
        if (!AXValueGetValue(parameter,kAXValueCGPointType,&point)) return kAXErrorNoValue;
        positionReads++;
        if (failCell) return kAXErrorCannotComplete;
        CFRange cell=CFRangeMake((CFIndex)(point.x/7),1);
        // The blank margin reports a caret, not a character.
        if (point.x<14 || (point.x>=42 && point.x<50000)) cell=CFRangeMake(6,0);
        else if (wideCells) cell=point.x<28 ? CFRangeMake(2,1) : CFRangeMake(3,2);
        *value=AXValueCreate(kAXValueCFRangeType,&cell);
        return kAXErrorSuccess;
    }
    CFRange span;
    if (!AXValueGetValue(parameter,kAXValueCFRangeType,&span)) return kAXErrorNoValue;
    if (CFEqual(key,kAXBoundsForRangeParameterizedAttribute)) {
        CGRect box=CGRectMake(span.location*7,30,7,14);
        if (secondRow && span.location==5) box.origin.y=48;
        if (wideCells) box=CGRectMake(span.location==2?14:28,30,14,14);
        *value=AXValueCreate(kAXValueCGRectType,&box);
    } else if (CFEqual(key,kAXStringForRangeParameterizedAttribute)) {
        stringReads++;
        if (wideCells && span.location==2 && span.length==3) *value=CFBridgingRetain(@"中😀");
        else if (!wideCells && span.location==2 && span.length==4) *value=CFBridgingRetain(@"text");
        else return kAXErrorNoValue;
    } else return kAXErrorNoValue;
    return kAXErrorSuccess;
}
#define AXUIElementCopyParameterizedAttributeValue fixtureParameter
#define AXUIElementCopyAttributeValue fixtureAttribute
// Only the second geometry snapshot contains the competing toolbar.
static NSArray *lateWindows;
static int snapshots;
static CFArrayRef fixtureWindows(CGWindowListOption options, CGWindowID relative) {
    NSCAssert(!NSThread.isMainThread && (options & kCGWindowListOptionOnScreenOnly) &&
              relative == kCGNullWindowID, @"Expected a background geometry query");
    return CFBridgingRetain(++snapshots == 1 ? @[] : lateWindows);
}
// Ignore real pointer activity while the hidden panel is being tested.
static NSUInteger fixtureButtons;
@interface NSEvent (MeshFixture)
@property(class,readonly) NSUInteger meshFixtureButtons;
@end
@implementation NSEvent (MeshFixture)
+ (NSUInteger)meshFixtureButtons {return fixtureButtons;}
@end
#define pressedMouseButtons meshFixtureButtons
#define CGWindowListCopyWindowInfo fixtureWindows
#import "SelectionOverlay.m"
static NSString *rexDragText(id focus, CGPoint start, CGPoint end) {
    CFRange span;
    return rexDragRange(focus,start,end,&span);
}
static int guides;
bool mesh_open_accessibility_guide(void) { guides++; return true; }
#include <assert.h>
bool mesh_selection_unlocked(void){return true;}
static int requests, replacements, terminalRequests;
static dispatch_semaphore_t saved;
bool mesh_selection_remember(const char *value) {
    assert(strstr(value,"relay2") && strstr(value,"rev2") && !strstr(value,"等等等"));
    dispatch_semaphore_signal(saved);
    return true;
}
void mesh_selection_translate(uint64_t request, const char *value, const char *target, uint8_t mode, const char *service){
 if(mockCells) {
    assert(request==translationID && !strcmp(value,"text") && !strcmp(target,"zh-Hans") && mode==0);
    terminalRequests++;
    return;
 }
 if(service) assert(strstr(service,"relay2") || strstr(service,"google"));
 assert(request==translationID && !strcmp(value,"等等等") && (!strcmp(target,"en") || !strcmp(target,"de")) && mode==0);
 requests++;
}
// Use only the test process for AX reads. The bubble records presentation
// without putting a window on the desktop or sending keyboard events.
@interface OpaqueEditor : NSObject
@end
@implementation OpaqueEditor
- (BOOL)isActive {return YES;}
- (BOOL)isTerminated {return NO;}
- (pid_t)processIdentifier {return getpid();}
- (NSString *)bundleIdentifier {return @"com.tencent.xinWeChat";}
@end
@interface DelayedEditor : OpaqueEditor
@end
@implementation DelayedEditor
- (NSString *)bundleIdentifier {return @"fixture.editor";}
@end
@interface RexEditor : OpaqueEditor
@end
@implementation RexEditor
- (NSString *)bundleIdentifier {return @"com.superlogical.rex";}
@end
@interface RemoteTerminal : OpaqueEditor
@end
@implementation RemoteTerminal
- (NSString *)bundleIdentifier {return @"com.mitchellh.ghostty";}
@end

static NSEvent *terminalKey(unsigned short code, NSUInteger flags, NSTimeInterval time) {
    NSString *letter = code == 8 ? @"c" : @"\r";
    return [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:flags
        timestamp:time windowNumber:0 context:nil characters:letter charactersIgnoringModifiers:letter
        isARepeat:NO keyCode:code];
}
static int offers;
static BOOL simulateVisible;
@interface HiddenBubble : NSPanel
@end
@implementation HiddenBubble
- (void)orderFrontRegardless {offers++;}
- (BOOL)isVisible {return simulateVisible;}
@end
@interface HiddenPanel : MeshSelectionPanel
@end
@implementation HiddenPanel
- (void)orderFrontRegardless {}
- (void)makeKeyWindow {}
// Intercept the paste boundary so the test never posts input on the desktop.
- (void)replace:(id)sender {
    assert(self.applyButton.enabled && self.resultView.string.length);
    if (rexDraft) { [super replace:sender]; return; }
    replacements++;
}
- (BOOL)isVisible {return YES;}
@end
// Wait for the main-queue callback itself, independent of machine speed.
static void drainReplies(void) {
    __block BOOL complete = NO;
    dispatch_async(dispatch_get_main_queue(), ^{ complete = YES; });
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:3];
    while (!complete && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(complete);
}
static NSDictionary *fixtureBar(NSRect rect, pid_t pid, CGFloat alpha) {
    return @{(id)kCGWindowBounds:CFBridgingRelease(CGRectCreateDictionaryRepresentation(rect)),
             (id)kCGWindowLayer:@0, (id)kCGWindowOwnerPID:@(pid), (id)kCGWindowAlpha:@(alpha)};
}

static void testBubblePlacement(void) {
    // A 90 by 27 point toolbar centered above the end of the selection.
    NSRect screen = NSMakeRect(-1440,120,1440,860);
    NSPoint point = NSMakePoint(-900,700);
    NSRect initial = NSMakeRect(-928,715,32,32);
    NSRect quartz = NSMakeRect(-945,156,90,27);
    NSArray *windows = @[fixtureBar(quartz,getpid(),1),fixtureBar(quartz,42,0),
        fixtureBar(NSMakeRect(-1440,0,1440,860),42,1), fixtureBar(quartz,42,1)];
    NSArray *bars = nearbyBars(windows,point,900);
    assert(bars.count==1 && coveredArea(initial,bars)>0);
    assert(NSEqualRects(bubbleFrame(point,screen,initial,@[]),initial));
    NSRect clear = bubbleFrame(point,screen,initial,bars);
    assert(!coveredArea(clear,bars) && NSMaxY(clear)<point.y);
    assert(NSEqualRects(bubbleFrame(point,screen,clear,@[]),clear));
    // A second, delayed popup covers the first alternative.
    bars = [bars arrayByAddingObject:[NSValue valueWithRect:NSInsetRect(clear,-6,-6)]];
    NSRect next = bubbleFrame(point,screen,clear,bars);
    assert(!coveredArea(next,bars) && NSContainsRect(screen,next));
    for (int x=-1440;x<=0;x+=120) {
        for (int y=120;y<=980;y+=20) {
            NSPoint p = NSMakePoint(x,y);
            NSRect proposed = NSMakeRect(x-28,y+15,32,32);
            NSRect first = bubbleFrame(p,screen,proposed,@[]);
            assert(NSContainsRect(screen,first));
            NSArray *block = @[[NSValue valueWithRect:NSInsetRect(first,-40,-6)]];
            NSRect result = bubbleFrame(p,screen,first,block);
            assert(NSContainsRect(screen,result) && !coveredArea(result,block));
            assert(NSMinY(result)>y || NSMaxY(result)<y);
        }
    }
}

static void testDelayedPlacement(void) {
    NSRect screen = NSScreen.mainScreen.visibleFrame;
    NSPoint point = NSMakePoint(floor(NSMidX(screen)),floor(NSMidY(screen)));
    NSRect initial = NSMakeRect(point.x-28,point.y+15,32,32);
    [bubble setFrameOrigin:initial.origin];
    CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    lateWindows = @[fixtureBar(NSMakeRect(point.x-45,top-point.y-44,90,27),42,1)];
    uint64_t stale = generation;
    dismiss();
    anchor = point;
    simulateVisible = YES;
    assert(!placeBubble(stale,initial,screen,NSOffsetRect(initial,80,0)));
    assert(!placeBubble(generation,initial,NSOffsetRect(screen,10,0),NSOffsetRect(initial,80,0)));
    fixtureButtons = 1;
    assert(placeBubble(generation,initial,screen,NSOffsetRect(initial,80,0)));
    fixtureButtons = 0;
    assert(NSEqualRects(bubble.frame,initial));
    avoidSelectionBars(generation,YES);
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:3];
    while (NSEqualRects(bubble.frame,initial) && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(NSMaxY(bubble.frame)<point.y && snapshots==2 && NSEqualPoints(anchor,point));
    assert(!placeBubble(generation,initial,screen,initial));
    simulateVisible = NO;
    assert(!placeBubble(generation,bubble.frame,screen,initial));
    dismiss();
}

static void testRexReplacement(NSPasteboard *board, id focus) {
    editBoard=board;
    editModel=@"  GPT-5.3-Astra default";
    editKeys=[NSMutableArray array];
    assert(rexProbeDelay(RexErased,YES,0)==25);
    assert(rexProbeDelay(RexErased,YES,1)==75);
    assert(rexProbeDelay(RexErased,YES,5)==0);
    assert(rexProbeDelay(RexErased,NO,0)==100 && rexProbeDelay(RexInserted,YES,0)==100);
    for (int scenario=0;scenario<9;scenario++) {
        [board clearContents];
        [board setString:@"previous" forType:NSPasteboardTypeString];
        delayBackspace=scenario==8;
        BOOL suffix=scenario==1 || delayBackspace;
        source=(NSRunningApplication *)[RexEditor new];
        terminalDrag.rex=YES;
        terminalDrag.pid=getpid();
        copyOnly=YES;
        editLine=suffix ? @"keep 中👩‍💻" : @"之后再单独处理";
        original=suffix ? @"中👩‍💻" : editLine;
        editSelected=scenario==0 ? editLine.length : 0;
        rexDraft=rexSnapshot(focus);
        assert(rexSuffix(rexDraft,original));
        assert(!rexSuffix(rexDraft,@"之后"));
        assert(!rexPlain(@"foo\rbar") && !rexPlain(@"abc\n") && !rexPlain(@"\033[A"));
        [editKeys removeAllObjects];
        if (scenario==2) editLine=@"changed";
        stallEdit=scenario==3;
        changedWindow=scenario==6;
        changeBoard=scenario==7;
        __block BOOL finished=NO,success=NO;
        applyRexDraft(generation,scenario==4 ? @"no\nsubmit" : @"later",^(BOOL ok) {
            finished=YES; success=ok;
        });
        if (scenario==5) dismiss();
        NSDate *deadline=[NSDate dateWithTimeIntervalSinceNow:5];
        while (!finished && deadline.timeIntervalSinceNow>0)
            [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
        assert(finished && !busy && keyDown==-1 && success==(scenario==0 || suffix));
        if (scenario==0) {
            assert(([editKeys isEqual:@[@14,@32,@9]]) && [editLine isEqual:@"later"]);
        } else if (suffix) {
            assert(([editKeys isEqual:@[@51,@51,@9]]) && [editLine isEqual:@"keep later"]);
        } else if (scenario==3 || scenario==7) assert(([editKeys isEqual:@[@32]]));
        else assert(!editKeys.count);
        assert([[board stringForType:NSPasteboardTypeString] isEqual:(scenario==7 ? @"new" : @"previous")]);
        dismiss();
        changedWindow=NO;
    }
    delayBackspace=NO;
    changeBoard=NO;
    editModel=@"ordinary shell";
    assert(!rexSnapshot(focus));
    editBoard=nil;
    editLine=nil;
    editModel=nil;
    stallEdit=NO;
}

int main(void) {
 @autoreleasepool {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    pid_t front=NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
    // Construct events without posting them to any application.
    for (NSEventType type = NSEventTypeKeyDown; type <= NSEventTypeKeyUp; type++) {
        NSEvent *(^key)(NSString *, NSUInteger) = ^NSEvent *(NSString *letter, NSUInteger flags) {
            return [NSEvent keyEventWithType:type location:NSZeroPoint modifierFlags:flags
                timestamp:0 windowNumber:0 context:nil characters:letter charactersIgnoringModifiers:letter
                isARepeat:NO keyCode:0];
        };
        assert(copyKey(key(@"c",NSEventModifierFlagCommand)));
        assert(!copyKey(key(@"c",0)) && !copyKey(key(@"c",NSEventModifierFlagControl)));
        assert(!copyKey(key(@"c",NSEventModifierFlagCommand|NSEventModifierFlagShift)));
        assert(selectAllKey(key(@"a",NSEventModifierFlagCommand)));
        assert(!selectAllKey(key(@"a",0)));
        assert(!selectAllKey(key(@"a",NSEventModifierFlagCommand | NSEventModifierFlagShift)));
        assert(!selectAllKey(key(@"z",NSEventModifierFlagCommand)));
    }
    observe([NSEvent keyEventWithType:NSEventTypeFlagsChanged location:NSZeroPoint
        modifierFlags:0 timestamp:42 windowNumber:0 context:nil characters:@""
        charactersIgnoringModifiers:@"" isARepeat:NO keyCode:55]);
    assert(recentCommand(42.1) && !recentCommand(41.9) && !recentCommand(42.4));
    assert(selectAllItem(@"全选",nil,nil) && selectAllItem(@"Select All",nil,nil));
    assert(selectAllItem(nil,@"A",@0) && !selectAllItem(@"Copy",@"C",@0));
    assert(!selectAllItem(nil,@"A",@1));
    assert(fullRange(CFRangeMake(0,8),@8) && !fullRange(CFRangeMake(0,0),@0));
    assert(!fullRange(CFRangeMake(1,7),@8) && !fullRange(CFRangeMake(0,3),@8));
    NSPoint fallback = NSMakePoint(70,220);
    assert(NSEqualPoints(selectAllAnchor(CGRectZero,CGRectZero,CGRectZero,900,fallback),fallback));
    CGRect wide = CGRectMake(18,65,736,140);
    CGRect glyph = CGRectMake(101,82,14,23);
    assert(NSEqualPoints(selectAllAnchor(glyph,wide,wide,900,fallback),NSMakePoint(115,818)));
    assert(NSEqualPoints(selectAllAnchor(wide,wide,wide,900,fallback),NSMakePoint(66,835)));
    assert(NSEqualPoints(selectAllAnchor(CGRectZero,CGRectZero,wide,900,fallback),NSMakePoint(66,835)));
    assert(NSEqualPoints(selectAllAnchor(CGRectOffset(glyph,-900,0),CGRectZero,CGRectOffset(wide,-900,0),900,fallback),NSMakePoint(-785,818)));
    assert(NSEqualPoints(selectAllAnchor(CGRectOffset(glyph,0,500),CGRectZero,wide,900,fallback),NSMakePoint(66,835)));
    assert(!requests && !replacements);
    for(int x=-1440;x<=1440;x+=1440){
        NSRect screen=NSMakeRect(x,0,1440,900);
        for(int y=0;y<=900;y+=10){
            NSRect r=panelFrame(NSMakePoint(x+1430,y),screen);
            assert(NSContainsRect(screen,r));
            assert(NSMinY(r)>y || NSMaxY(r)<y);
        }
    }
    testBubblePlacement();
    prepareBubble();
    prepareBubble();
    assert(!bubble.visible && bubble.contentView.subviews.count == 1);
    NSButton *button = (NSButton *)bubble.contentView.subviews.firstObject;
    assert(button.image && button.image == NSApp.applicationIconImage);
    assert(button.imagePosition == NSImageOnly && !button.bordered);
    assert(NSEqualSizes(bubble.frame.size, NSMakeSize(32,32)));
    bubble = [[HiddenBubble alloc] initWithContentRect:NSMakeRect(0,0,32,32)
        styleMask:NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    [bubble.contentView addSubview:button];
    testDelayedPlacement();
    source=(NSRunningApplication *)[OpaqueEditor new];
    lastEditorPID=getpid();
    lastEditorPoint=NSMakePoint(NSMidX(NSScreen.mainScreen.frame),NSMidY(NSScreen.mainScreen.frame));
    offerSelectionAction(nil,YES);
    dismiss(); // retire the first delayed probe before it runs
    source=(NSRunningApplication *)[OpaqueEditor new];
    offerSelectionAction(nil,YES);
    NSDate *deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (!offers && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(offers==1 && NSEqualPoints(anchor,lastEditorPoint));
    assert(!requests && !replacements && !original);
    dismiss();
    reads=0;
    source=(NSRunningApplication *)[DelayedEditor new];
    offerSelectionAction(nil,YES);
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (offers<2 && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(offers==2 && reads==2);
    dismiss();
    source=(NSRunningApplication *)[DelayedEditor new];
    offerSelectionAction(nil,NO);
    offerSelectionAction(nil,NO);
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (offers<3 && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(offers==3 && reads==3 && !requests && !replacements);
    dismiss();
    assert(copyItem(@"拷贝",nil,nil) && copyItem(@"复制",nil,nil) && copyItem(nil,@"C",@0));
    assert(!copyItem(@"Copy Link",nil,nil) && !copyItem(@"Cut",@"X",@0));
    assert(!copyTypes(@[NSPasteboardTypeString,@"org.nspasteboard.ConcealedType"]));
    assert(!copyTypes(@[NSPasteboardTypeString,NSPasteboardTypeFileURL]));
    assert(!copyTypes(@[NSPasteboardTypePNG]));
    NSPasteboard *board=[NSPasteboard pasteboardWithUniqueName];
    source=(NSRunningApplication *)[DelayedEditor new];
    NSInteger baseline=board.changeCount;
    checkCopy(board,baseline,generation,lastEditorPoint,0,NO);
    [board clearContents];
    assert([board setString:@"hello" forType:NSPasteboardTypeString]);
    checkCopy(board,baseline,generation-1,lastEditorPoint,0,NO);
    assert(offers==3 && copiedRevision<0);
    checkCopy(board,baseline,generation,lastEditorPoint,0,NO);
    checkCopy(board,baseline,generation,lastEditorPoint,0,NO);
    assert(offers==4 && !requests && !original && !replacements);
    assert([readCopiedText(board,copiedRevision) isEqual:@"hello"]);
    [board clearContents];
    [board setString:@"changed" forType:NSPasteboardTypeString];
    assert(!readCopiedText(board,copiedRevision));
    dismiss();
    // The remote program draws the highlight itself. Its copy can arrive
    // after both ordinary copy checks, without an accessible selection.
    NSEvent *interrupt=terminalKey(8,NSEventModifierFlagControl,101);
    NSEvent *enter=terminalKey(36,0,101);
    source=(NSRunningApplication *)[DelayedEditor new];
    rememberTerminalDrag(lastEditorPoint,100,board);
    assert(!terminalCopyKey(interrupt) && !terminalCopyKey(enter));
    source=(NSRunningApplication *)[RemoteTerminal new];
    assert(!terminalCopyKey(interrupt) && !terminalCopyKey(enter));
    rememberTerminalDrag(lastEditorPoint,100,board);
    assert(terminalCopyKey(interrupt) && terminalCopyKey(enter));
    assert(terminalCopyKey(terminalKey(76,0,101)));
    assert(!terminalCopyKey(terminalKey(36,NSEventModifierFlagShift,101)));
    assert(!terminalCopyKey(terminalKey(8,NSEventModifierFlagCommand,101)));
    assert(!terminalCopyKey(terminalKey(8,NSEventModifierFlagControl,109)));
    baseline=board.changeCount;
    checkCopy(board,baseline,generation,lastEditorPoint,2,YES);
    assert(offers==4 && copiedRevision<0);
    offerTerminalCopy(board);
    assert(!terminalCopyKey(interrupt));
    dismiss(); // cancel the first delivery before a new gesture
    source=(NSRunningApplication *)[RemoteTerminal new];
    rememberTerminalDrag(lastEditorPoint,100,board);
    offerTerminalCopy(board);
    later(420,^{
        [board clearContents];
        assert([board setString:@"remote text" forType:NSPasteboardTypeString]);
    });
    deadline=[NSDate dateWithTimeIntervalSinceNow:4];
    while (offers<5 && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(offers==5 && copyOnly && NSEqualPoints(anchor,lastEditorPoint));
    assert(copiedRevision==baseline+1 && !requests && !original && !replacements);
    dismiss();
    source=(NSRunningApplication *)[RemoteTerminal new];
    [board clearContents];
    [board setString:@"superseded" forType:NSPasteboardTypeString];
    checkCopy(board,baseline,generation,lastEditorPoint,2,YES);
    assert(offers==5 && copiedRevision<0 && !copyOnly);
    dismiss();
    source=(NSRunningApplication *)[RexEditor new];
    rememberTerminalDrag(lastEditorPoint,100,board);
    assert(offers==6 && copyOnly && !requests && copiedRevision<0);
    assert(rexCopyRevision(board)<0);
    [board clearContents];
    assert([board setString:@"fast copy" forType:NSPasteboardTypeString]);
    observe(interrupt);
    assert(terminalDrag.copyRequested && rexCopyRevision(board)==board.changeCount);
    [board clearContents];
    assert(rexCopyRevision(board)<0);
    dismiss();
    assert(!terminalDrag.rex && !terminalDrag.copyRequested);
    assert(matchesTerminalSelection(@"text",@"text",nil));
    assert(matchesTerminalSelection(@"text",nil,@"text"));
    assert(!matchesTerminalSelection(@"other",nil,@"text"));
    assert(!matchesTerminalSelection(@"other",nil,nil));
    mockCells=YES;
    id focus=CFBridgingRelease(AXUIElementCreateApplication(getpid()));
    CGPoint a=CGPointMake(15,33), b=CGPointMake(38,33);
    assert([rexDragText(focus,a,b) isEqual:@"text"]);
    assert(positionReads==2 && stringReads==1);
    assert([rexDragText(focus,b,a) isEqual:@"text"]);
    CGPoint left=CGPointMake(6,33), right=CGPointMake(50,35);
    assert([rexDragText(focus,a,right) isEqual:@"text"]);
    assert([rexDragText(focus,left,right) isEqual:@"text"]);
    assert([rexDragText(focus,right,left) isEqual:@"text"]);
    wideCells=YES;
    assert([rexDragText(focus,right,left) isEqual:@"中😀"]);
    wideCells=NO;
    int beforeString=stringReads;
    positionReads=0;
    assert(!rexDragText(focus,CGPointMake(43,33),CGPointMake(90,33)));
    assert(positionReads<=8);
    assert(!rexDragText(focus,CGPointMake(3,33),CGPointMake(11,33)));
    secondRow=YES;
    assert(!rexDragText(focus,left,CGPointMake(38,55)));
    assert(!rexDragText(focus,a,CGPointMake(50,55)));
    assert(stringReads==beforeString);
    assert([rexDragText(focus,a,CGPointMake(38,55)) isEqual:@"text"]);
    secondRow=NO;
    beforeString=stringReads;
    failCell=YES;
    positionReads=0;
    assert(!rexDragText(focus,a,b) && positionReads==1);
    failCell=NO;
    assert(stringReads==beforeString);
    assert(!rexDragText(focus,a,CGPointMake(38,65)));
    assert(!rexDragText(focus,a,CGPointMake(50000,33)));
    mockCells=NO;
    // Exercise the icon click with no AXSelectedText and no clipboard copy.
    // A click authorizes one translation, even when only the visible cells resolve.
    mockCells=YES;
    source=(NSRunningApplication *)[RexEditor new];
    assistant=[HiddenPanel new];
    down=NSMakePoint(left.x,NSMaxY(NSScreen.screens.firstObject.frame)-left.y);
    rememberTerminalDrag(NSMakePoint(right.x,down.y),100,board);
    int readsBeforeClick=reads;
    [(MeshSelectionButton *)button openSelection:nil];
    assert(busy && !assistant.inputView.editable && !assistant.runButton.enabled && !terminalRequests);
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (busy && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(!busy && [assistant.inputView.string isEqual:@"text"] && !requests);
    assert(assistant.applyButton.hidden && !assistant.runButton.enabled && !reviewCapture);
    assert(assistant.inputView.editable && terminalRequests==1 && reads==readsBeforeClick);
    dismiss();
    source=(NSRunningApplication *)[RexEditor new];
    rememberTerminalDrag(NSMakePoint(right.x,down.y),100,board);
    [(MeshSelectionButton *)button openSelection:nil];
    dismiss();
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (busy && deadline.timeIntervalSinceNow > 0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(!busy && terminalRequests==1 && !original && !assistant.inputView.string.length);
    dismiss();
    // Exercise a real click through the hidden panel with a mapped prompt,
    // an isolated clipboard and a fake Rex that echoes tagged key pairs.
    editLine=@"text";
    editModel=@"  GPT-5.3-Astra default";
    editKeys=[NSMutableArray array];
    editBoard=board;
    source=(NSRunningApplication *)[RexEditor new];
    rememberTerminalDrag(NSMakePoint(right.x,down.y),100,board);
    [(MeshSelectionButton *)button openSelection:nil];
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (busy && deadline.timeIntervalSinceNow>0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(rexDraft && !assistant.applyButton.hidden && !assistant.applyButton.enabled);
    mesh_selection_translated(translationID,0,"translated");
    drainReplies();
    assert(assistant.applyButton.enabled && !editKeys.count && !replaceRequest);
    [assistant replace:nil];
    deadline=[NSDate dateWithTimeIntervalSinceNow:3];
    while (busy && deadline.timeIntervalSinceNow>0)
        [NSRunLoop.mainRunLoop runMode:NSDefaultRunLoopMode beforeDate:deadline];
    assert(!busy && !rexDraft && [editLine isEqual:@"translated"]);
    assert(([editKeys isEqual:@[@32,@9]]));
    assistant=nil;
    mockCells=NO;
    testRexReplacement(board,focus);
    [board releaseGlobally];
    trusted=false;
    original=@"old selection";
    [(MeshSelectionButton *)button openSelection:nil];
    assert(guides==1 && !assistant && !original && !busy && !requests);
    trusted=true;
    loadPalette(@{@"primary":@"163 42% 61%",@"background":@"176 13% 9%"});
    assert(palette[@"primary"].brightnessComponent > 0.7);
    assert(palette[@"background"].brightnessComponent < 0.11);
    assistant=[HiddenPanel new];
    assert([assistant.inputView.insertionPointColor isEqual:palette[@"primary"]]);
    assert([(MeshTranslationButton *)assistant.applyButton primary]);
    assert(![(MeshTranslationButton *)assistant.clipboardButton primary]);
    assert(assistant.styleMask & NSWindowStyleMaskNonactivatingPanel);
    assert(assistant.canBecomeKeyWindow && !assistant.canBecomeMainWindow);
    anchor=NSMakePoint(400,100);
    original=@"等等等";
    showAssistant(nil, NO);
    assert([replacementText(@"  hello\t",@" 你好 ") isEqual:@"  你好\t"]);
    assert(requests==1 && [assistant.inputView.string isEqual:original]);
    assert(!assistant.applyButton.enabled);
    mesh_selection_translated(translationID,0,"Wait, wait, wait.");
    drainReplies();
    assert([assistant.resultView.string isEqual:@"Wait, wait, wait."] && assistant.applyButton.enabled);
    copyOnly=YES;
    [assistant updateButtons];
    assert(!assistant.applyButton.enabled && assistant.clipboardButton.enabled);
    copyOnly=NO;
    [assistant updateButtons];
    assert(replacements == 0);
    [assistant.applyButton performClick:nil];
    assert(replacements == 1);
    showAssistant(nil, YES);
    mesh_selection_translated(translationID, 3, "");
    drainReplies();
    assert(replacements == 1 && !assistant.applyButton.enabled);
    showAssistant(nil, YES);
    mesh_selection_translated(translationID, 0, "Please wait.");
    drainReplies();
    assert(replacements == 2);
    showAssistant(nil, YES);
    uint64_t apple=translationID;
    saved=dispatch_semaphore_create(0);
    serviceOptions=@{@"choices":@[@{@"label":@"Google",@"host":@"Google",@"request":@{@"owner":@"local",@"account":@"acct",@"online":@{@"purpose":@{@"selection":@{@"provider":@"google"}}}}},
        @{@"label":@"AI",@"host":@"example.test",@"request":@{@"online":@{@"purpose":@{@"selection":@{@"provider":@"relay2"}},@"relay_revision":@"rev2"}}}],@"languages":@{@"de":@"Deutsch"}};
    [assistant loadServices];
    int before=requests;
    [assistant.service selectItemAtIndex:2];
    [assistant changeService:nil];
    assert(dispatch_semaphore_wait(saved,dispatch_time(DISPATCH_TIME_NOW,3*NSEC_PER_SEC))==0);
    assert(assistant.language.numberOfItems==8 && [assistant.statusLine.stringValue containsString:@"example.test"]);
    assert(requests==before+1);
    mesh_selection_translated(apple,0,"obsolete");
    drainReplies();
    assert(!assistant.resultView.string.length && replacements==2);
    uint64_t firstTarget=translationID;
    [assistant.language selectItemAtIndex:7];
    [assistant changeTarget:nil];
    assert(requests==before+1);
    mesh_selection_translated(firstTarget,0,"old target");
    drainReplies();
    assert(requests==before+2 && !assistant.resultView.string.length);
    mesh_selection_translated(translationID,0,"Model output");
    drainReplies();
    assert(assistant.applyButton.enabled && replacements==2);
    showAssistant(nil,NO);
    assert(assistant.service.indexOfSelectedItem==2 && assistant.language.numberOfItems==8 && requests==before+3);
    preferredService=@"google";
    showAssistant(nil,NO);
    assert(assistant.service.indexOfSelectedItem==1 && requests==before+4);
    mesh_selection_translated(translationID,0,"Google result");
    drainReplies();
    assert([assistant.resultView.string isEqual:@"Google result"] && replacements==2);
    showAssistant(nil,YES);
    assert(assistant.service.indexOfSelectedItem==0 && assistant.language.numberOfItems==7);
    showAssistant(nil,NO);
    assert(assistant.service.indexOfSelectedItem==1 && requests==before+6);
    uint64_t google=translationID;
    [assistant changeTarget:nil];
    dismiss();
    mesh_selection_translated(google,0,"closed");
    drainReplies();
    assert(requests==before+6 && replacements==2);
    original=@"等等等";
    preferredService=@"relay10";
    showAssistant(nil,NO);
    assert(assistant.service.indexOfSelectedItem==0);
    uint64_t stale=translationID;
    dismiss();
    mesh_selection_translated(stale,0,"stale");
    drainReplies();
    assert(!assistant.resultView.string.length && !assistant.inputView.string.length && !original);
    assert(replacements == 2);
    assert(front==NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier);
    puts("PASS: verified Codex line and suffix edits, no submit, stale and stalled edits, Rex inward recovery, wide glyphs, exact multi-line drag, reverse selection, early and delayed terminal copy, 273 panel and 572 icon placements, nonactivating style, translate on open, explicit apply, quick replace, failure, stale reply, no foreground change");
 }
}

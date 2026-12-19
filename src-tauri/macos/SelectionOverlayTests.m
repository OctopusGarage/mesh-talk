#import <ApplicationServices/ApplicationServices.h>
static bool trusted = true;
#define AXIsProcessTrusted() trusted
#define AXIsProcessTrustedWithOptions(...) false
#import <AppKit/AppKit.h>
static int reads;
static AXError fixtureAttribute(AXUIElementRef obj, CFStringRef key, CFTypeRef *value) {
    if (CFEqual(key,kAXFocusedUIElementAttribute)) *value=CFRetain(obj);
    else if (CFEqual(key,kAXSelectedTextRangeAttribute)) {
        CFRange selection=CFRangeMake(0,++reads==1?0:5);
        *value=AXValueCreate(kAXValueCFRangeType,&selection);
    } else if (CFEqual(key,kAXNumberOfCharactersAttribute)) *value=CFBridgingRetain(@5);
    else return kAXErrorNoValue;
    return kAXErrorSuccess;
}
#define AXUIElementCopyAttributeValue fixtureAttribute
#import "SelectionOverlay.m"
static int guides;
bool mesh_open_accessibility_guide(void) { guides++; return true; }
#include <assert.h>
bool mesh_selection_unlocked(void){return true;}
static int requests, replacements;
static dispatch_semaphore_t saved;
bool mesh_selection_remember(const char *value) {
    assert(strstr(value,"relay2") && strstr(value,"rev2") && !strstr(value,"等等等"));
    dispatch_semaphore_signal(saved);
    return true;
}
void mesh_selection_translate(uint64_t request, const char *value, const char *target, uint8_t mode, const char *service){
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
static int offers;
@interface HiddenBubble : NSPanel
@end
@implementation HiddenBubble
- (void)orderFrontRegardless {offers++;}
@end
@interface HiddenPanel : MeshSelectionPanel
@end
@implementation HiddenPanel
- (void)orderFrontRegardless {}
- (void)makeKeyWindow {}
// Intercept the paste boundary so the test never posts input on the desktop.
- (void)replace:(id)sender {
    assert(self.applyButton.enabled && self.resultView.string.length);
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
    checkCopy(board,baseline,generation,lastEditorPoint,NO);
    [board clearContents];
    assert([board setString:@"hello" forType:NSPasteboardTypeString]);
    checkCopy(board,baseline,generation-1,lastEditorPoint,NO);
    assert(offers==3 && copiedRevision<0);
    checkCopy(board,baseline,generation,lastEditorPoint,NO);
    checkCopy(board,baseline,generation,lastEditorPoint,NO);
    assert(offers==4 && !requests && !original && !replacements);
    assert([readCopiedText(board,copiedRevision) isEqual:@"hello"]);
    [board clearContents];
    [board setString:@"changed" forType:NSPasteboardTypeString];
    assert(!readCopiedText(board,copiedRevision));
    dismiss();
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
    puts("PASS: 273 placements, nonactivating style, translate on open, explicit apply, quick replace, failure, stale reply, no foreground change");
 }
}

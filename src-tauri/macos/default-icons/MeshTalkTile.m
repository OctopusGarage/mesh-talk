#import <AppKit/AppKit.h>

@interface MeshTalkTile : NSObject <NSDockTilePlugIn>
@property(nonatomic, strong) NSDockTile *tile;
@property(nonatomic, strong) NSURL *preferenceURL;
@property(nonatomic, copy) NSString *currentPreset;
@end

@implementation MeshTalkTile
- (void)setDockTile:(NSDockTile *)tile {
    NSDistributedNotificationCenter *center = NSDistributedNotificationCenter.defaultCenter;
    [center removeObserver:self];
    self.tile = tile;
    self.currentPreset = nil;
    if (!tile) return;

    NSBundle *plugin = [NSBundle bundleForClass:self.class];
    NSString *identifier = [plugin objectForInfoDictionaryKey:@"MeshTalkHostIdentifier"];
    NSURL *support = [NSFileManager.defaultManager URLsForDirectory:NSApplicationSupportDirectory
                                                         inDomains:NSUserDomainMask].firstObject;
    self.preferenceURL = [[support URLByAppendingPathComponent:identifier]
                          URLByAppendingPathComponent:@"default-app-icon.json"];
    [center addObserver:self selector:@selector(refresh:)
                   name:[identifier stringByAppendingString:@".default-icon-changed"]
                 object:nil suspensionBehavior:NSNotificationSuspensionBehaviorDeliverImmediately];
    [self refresh:nil];
}

// The native theme writer normalizes every desktop image into a 512px PNG.
- (NSImage *)customImage {
    NSURL *directory = self.preferenceURL.URLByDeletingLastPathComponent;
    NSURL *marker = [directory URLByAppendingPathComponent:@"launchpad-use-custom"];
    if (![marker checkResourceIsReachableAndReturnError:NULL]) return nil;
    NSURL *theme = [directory URLByAppendingPathComponent:@"custom-app-icon-theme.json"];
    NSNumber *size;
    NSData *png;
    if ([theme getResourceValue:&size forKey:NSURLFileSizeKey error:NULL]) {
        if (size.unsignedLongLongValue > 12 * 1024 * 1024) return nil;
        NSData *data = [NSData dataWithContentsOfURL:theme];
        id fields = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
        id encoded = [fields isKindOfClass:NSDictionary.class] ? fields[@"desktop"] : nil;
        if (![encoded isKindOfClass:NSString.class] || [encoded length] > 3 * 1024 * 1024) return nil;
        png = [[NSData alloc] initWithBase64EncodedString:encoded options:0];
    } else {
        NSURL *legacy = [directory URLByAppendingPathComponent:@"custom-app-icon.png"];
        if (![legacy getResourceValue:&size forKey:NSURLFileSizeKey error:NULL] ||
            size.unsignedLongLongValue > 2 * 1024 * 1024) return nil;
        png = [NSData dataWithContentsOfURL:legacy];
    }
    return png ? [[NSImage alloc] initWithData:png] : nil;
}

- (void)refresh:(NSNotification *)notification {
    NSData *data = [NSData dataWithContentsOfURL:self.preferenceURL];
    id value = data ? [NSJSONSerialization JSONObjectWithData:data
                           options:NSJSONReadingFragmentsAllowed error:NULL] : nil;
    NSString *preset = [@[@"classic", @"glacier", @"aurora", @"graphite"] containsObject:value ?: @""]
        ? value : @"classic";
    NSImage *custom = [self customImage];
    if (!custom && [self.currentPreset isEqual:preset]) return;

    NSBundle *plugin = [NSBundle bundleForClass:self.class];
    NSURL *url = [plugin URLForResource:preset withExtension:@"png"];
    NSImage *image = custom ?: (url ? [[NSImage alloc] initWithContentsOfURL:url] : nil);
    if (!image) return;
    NSImageView *view = [NSImageView imageViewWithImage:image];
    view.imageScaling = NSImageScaleProportionallyUpOrDown;
    self.tile.contentView = view;
    [self.tile display];
    self.currentPreset = custom ? @"custom" : preset;
#ifdef MESH_TILE_TEST
    NSString *host = [plugin objectForInfoDictionaryKey:@"MeshTalkHostIdentifier"];
    [NSDistributedNotificationCenter.defaultCenter postNotificationName:[host stringByAppendingString:@".drawn"]
            object:self.currentPreset userInfo:nil deliverImmediately:YES];
#endif
}
@end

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

- (void)refresh:(NSNotification *)notification {
    NSData *data = [NSData dataWithContentsOfURL:self.preferenceURL];
    id value = data ? [NSJSONSerialization JSONObjectWithData:data
                           options:NSJSONReadingFragmentsAllowed error:NULL] : nil;
    NSString *preset = [@[@"classic", @"glacier", @"aurora", @"graphite"] containsObject:value ?: @""]
        ? value : @"classic";
    if ([self.currentPreset isEqual:preset]) return;

    NSBundle *plugin = [NSBundle bundleForClass:self.class];
    NSURL *url = [plugin URLForResource:preset withExtension:@"png"];
    NSImage *image = url ? [[NSImage alloc] initWithContentsOfURL:url] : nil;
    if (!image) return;
    NSImageView *view = [NSImageView imageViewWithImage:image];
    view.imageScaling = NSImageScaleProportionallyUpOrDown;
    self.tile.contentView = view;
    [self.tile display];
    self.currentPreset = preset;
#ifdef MESH_TILE_TEST
    NSString *host = [plugin objectForInfoDictionaryKey:@"MeshTalkHostIdentifier"];
    [NSDistributedNotificationCenter.defaultCenter postNotificationName:[host stringByAppendingString:@".drawn"]
            object:preset userInfo:nil deliverImmediately:YES];
#endif
}
@end

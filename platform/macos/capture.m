#import <QuartzCore/CATransaction.h>
#import <Metal/Metal.h>
#import <stdatomic.h>
#import <QuartzCore/CAMetalLayer.h>
#import <AppKit/AppKit.h>
#import <CoreImage/CoreImage.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

// Called only on a capture worker. All async closures own their inputs, even
// when the worker times out. Never bind a callback to the Rust stack.
id<MTLTexture> kiri_convert(id<MTLDevice> device, CIImage *image, NSUInteger w, NSUInteger h) {
    static CIContext *context;
    static id<MTLCommandQueue> queue;
    if (queue.device != device) {
        queue = [device newCommandQueue];
        context = [CIContext contextWithMTLDevice:device options:@{kCIContextCacheIntermediates:@NO}];
    }
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm width:w height:h mipmapped:NO];
    desc.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite | MTLTextureUsageRenderTarget;
    desc.storageMode = MTLStorageModeShared;
    id<MTLTexture> target = [device newTextureWithDescriptor:desc];
    if (!target || !context) return nil;
    id<MTLCommandBuffer> commands = [queue commandBuffer];
    CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    // Core Image has a lower-left origin. WGPU sampling and CPU crops start at the top.
    image = [image imageByApplyingTransform:CGAffineTransformMake(1, 0, 0, -1, 0, h)];
    [context render:image toMTLTexture:target commandBuffer:commands bounds:CGRectMake(0,0,w,h) colorSpace:color];
    CGColorSpaceRelease(color);
    [commands commit];
    [commands waitUntilCompleted];
    return commands.status == MTLCommandBufferStatusCompleted ? target : nil;
}

// All access to the filter cache is serialized by the Rust capture worker.
static SCContentFilter *filter;
static CGDirectDisplayID displayID;
static size_t pixelWidth, pixelHeight;
static SCContentFilter *screenFilter(CGDirectDisplayID screen, size_t width, size_t height) API_AVAILABLE(macos(14.0)) {
    if (filter && screen==displayID && pixelWidth==width && pixelHeight==height) return filter;
    __block SCContentFilter *found = nil;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *__unused error) {
        for (SCDisplay *display in content.displays) {
            if (display.displayID != screen) continue;
            found = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
            break;
        }
        dispatch_semaphore_signal(done);
    }];
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC))) return nil;
    filter=found;
    displayID=screen;
    pixelWidth=width;
    pixelHeight=height;
    return filter;
}

static atomic_bool dirty = true;
static void topologyChanged(CGDirectDisplayID __unused screen, CGDisplayChangeSummaryFlags __unused flags, void *__unused context) {
    atomic_store(&dirty, true);
}
// The OS enforces capture permission on every request. Cache only the filter
// and geometry. Rebuild on permission failure, mode change, or hot-plug.
static SCContentFilter *prepareScreen(void) API_AVAILABLE(macos(14.0)) {
    static dispatch_once_t once;
    static bool listening;
    dispatch_once(&once, ^{
        listening = CGDisplayRegisterReconfigurationCallback(topologyChanged, NULL) == kCGErrorSuccess;
    });
    if (atomic_exchange(&dirty, false) || !listening) filter=nil;
    if (filter) return filter;
    if (!CGPreflightScreenCaptureAccess()) return nil;
    CGDirectDisplayID screen = CGMainDisplayID();
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(screen);
    if (!mode) return nil;
    size_t w = CGDisplayModeGetPixelWidth(mode), h = CGDisplayModeGetPixelHeight(mode);
    CGDisplayModeRelease(mode);
    return screenFilter(screen,w,h);
}
void *kiri_grab(void *rawDevice) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
#ifdef KIRI_PROBE
            CFAbsoluteTime start = CFAbsoluteTimeGetCurrent();
#endif
            SCContentFilter *current = prepareScreen();
            size_t w=pixelWidth, h=pixelHeight;
            if (!current) return NULL;
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block CIImage *frame = nil;
            SCStreamConfiguration *config = [SCStreamConfiguration new];
            config.width = w; config.height = h;
            config.showsCursor = NO;
            config.minimumFrameInterval = CMTimeMake(1, 120);
#ifdef KIRI_PROBE
            CFAbsoluteTime ready = CFAbsoluteTimeGetCurrent();
#endif
            config.pixelFormat = kCVPixelFormatType_32BGRA;
            [SCScreenshotManager captureSampleBufferWithFilter:current configuration:config completionHandler:^(CMSampleBufferRef sample, NSError *__unused err) {
                CVPixelBufferRef buf = sample ? CMSampleBufferGetImageBuffer(sample) : NULL;
                if (buf && CVPixelBufferGetIOSurface(buf) && CVPixelBufferGetWidth(buf)==w && CVPixelBufferGetHeight(buf)==h)
                    frame = [CIImage imageWithCVPixelBuffer:buf];
                dispatch_semaphore_signal(done);
            }];
            if (dispatch_semaphore_wait(done,dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC)) || !frame || atomic_load(&dirty)) {
                filter=nil;
                return NULL;
            }
#ifdef KIRI_PROBE
            CFAbsoluteTime got = CFAbsoluteTimeGetCurrent();
#endif
            id<MTLTexture> result=kiri_convert((__bridge id<MTLDevice>)rawDevice,frame,w,h);
#ifdef KIRI_PROBE
            fprintf(stderr,"filter_ms=%.2f sample_ms=%.2f convert_ms=%.2f\n",(ready-start)*1000,(got-ready)*1000,(CFAbsoluteTimeGetCurrent()-got)*1000);
#endif
            return (__bridge_retained void *)result;
        }
        return NULL;
    }
}
void kiri_size(void *texture, uint32_t *w, uint32_t *h) {
    id<MTLTexture> t = (__bridge id<MTLTexture>)texture;
    *w = (uint32_t)t.width; *h = (uint32_t)t.height;
}
void kiri_pixels(void *texture, uint8_t *dest) {
    id<MTLTexture> t = (__bridge id<MTLTexture>)texture;
    [t getBytes:dest bytesPerRow:t.width*4 fromRegion:MTLRegionMake2D(0,0,t.width,t.height) mipmapLevel:0];
}

// Main-thread only. Do not steal focus after the user has switched away.
static NSRunningApplication *origin;
void kiri_remember_origin(void) {
    origin = NSWorkspace.sharedWorkspace.frontmostApplication;
}
void kiri_restore_origin(void) {
    NSRunningApplication *target = origin;
    origin = nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!target || target.terminated || NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier != NSRunningApplication.currentApplication.processIdentifier) return;
        [target activateWithOptions:0];
    });
}

// Match the backing screen without entering or leaving a separate full-screen
// space. AppKit animation would otherwise outlive short capture sessions.
static void reduceQueue(CALayer *layer) {
    if ([layer isKindOfClass:CAMetalLayer.class]) {
        CAMetalLayer *metal = (CAMetalLayer *)layer;
        if (metal.maximumDrawableCount != 2) metal.maximumDrawableCount = 2;
    }
    for (CALayer *child in layer.sublayers) reduceQueue(child);
}
void kiri_setup_overlay(void *rawView) {
    reduceQueue(((__bridge NSView *)rawView).layer);
    NSWindow *window = ((__bridge NSView *)rawView).window;
    window.animationBehavior = NSWindowAnimationBehaviorNone;
    window.hasShadow = NO;
    window.level = NSStatusWindowLevel + 1;
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary |
        NSWindowCollectionBehaviorStationary;
    NSScreen *screen = NSScreen.screens.firstObject;
    if (screen && !NSEqualRects(window.frame, screen.frame))
        [window setFrame:screen.frame display:NO animate:NO];
}

void kiri_prime(void *rawView) {
    NSWindow *window = ((__bridge NSView *)rawView).window;
    if (!window || !window.contentView.layer) return;
    kiri_setup_overlay(rawView);
    window.ignoresMouseEvents = YES;
    window.opaque = NO;
    window.backgroundColor = NSColor.clearColor;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    window.contentView.layer.opacity = 0;
    [CATransaction commit];
    [window orderFrontRegardless];
}
void kiri_reveal(void *rawView) {
    NSWindow *window = ((__bridge NSView *)rawView).window;
    window.ignoresMouseEvents = NO;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    window.contentView.layer.opacity = 1;
    [CATransaction commit];
}

@interface KiriMenu : NSObject
@property(nonatomic, strong) NSStatusItem *item;
@property(nonatomic, assign) void (*action)(int);
@end
@implementation KiriMenu
- (void)invoke:(NSMenuItem *)sender { self.action((int)sender.tag); }
@end

void kiri_tray(void (*callback)(int)) {
    static KiriMenu *owner;
    owner = [KiriMenu new];
    owner.action = callback;
    owner.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSStatusBarButton *button = owner.item.button;
    button.image = [NSImage imageWithSystemSymbolName:@"viewfinder" accessibilityDescription:@"Kiri Slint"];
    if (!button.image) button.title = @"K";
    button.toolTip = @"Kiri Slint";
    NSMenu *menu = [NSMenu new];
    for (NSString *name in @[@"打开素材库", @"截图", @"暂停 / 继续", @"结束并保存", @"取消长图", @"退出 Kiri Slint", @"录屏", @"文字识别"]) {
        NSMenuItem *entry = [[NSMenuItem alloc] initWithTitle:name action:@selector(invoke:) keyEquivalent:@""];
        entry.target = owner;
        entry.tag = menu.numberOfItems;
        [menu addItem:entry];
    }
    owner.item.menu = menu;
}

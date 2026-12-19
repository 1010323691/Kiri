#import <QuartzCore/QuartzCore.h>
#import <Metal/Metal.h>
#import <stdatomic.h>
#import <pthread/qos.h>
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
static SCContentFilter *prepareScreen(CGDirectDisplayID screen) API_AVAILABLE(macos(14.0)) {
    static dispatch_once_t once;
    static bool listening;
    dispatch_once(&once, ^{
        listening = CGDisplayRegisterReconfigurationCallback(topologyChanged, NULL) == kCGErrorSuccess;
    });
    if (atomic_exchange(&dirty, false) || !listening) filter=nil;
    if (filter && displayID==screen) return filter;
    if (!CGPreflightScreenCaptureAccess()) return nil;
    if (!CGDisplayIsActive(screen)) return nil;
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(screen);
    if (!mode) return nil;
    size_t w = CGDisplayModeGetPixelWidth(mode), h = CGDisplayModeGetPixelHeight(mode);
    CGDisplayModeRelease(mode);
    return screenFilter(screen,w,h);
}
void *kiri_grab(void *rawDevice,CGDirectDisplayID screen) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
#ifdef KIRI_PROBE
            CFAbsoluteTime start = CFAbsoluteTimeGetCurrent();
#endif
            // This dedicated capture thread sleeps between user requests.
            pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
            SCContentFilter *current = prepareScreen(screen);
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
// AppKit coordinates include negative screen origins. Freeze the target when
// the shortcut arrives, before the asynchronous capture or cursor motion.
static CGDirectDisplayID targetID;
static NSRect initialFrame;
static CGFloat initialScale;
static CGDirectDisplayID screenNumber(NSScreen *s) {
    return [s.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
}
static NSScreen *selectedScreen(void) {
    for (NSScreen *s in NSScreen.screens) if (screenNumber(s)==targetID) return s;
    return nil;
}
CGDirectDisplayID kiri_target(void) {
    NSScreen *s=selectedScreen();
    if (!s || !NSEqualRects(initialFrame,s.frame) || initialScale!=s.backingScaleFactor) return 0;
    return targetID;
}
void kiri_remember_origin(void) {
    NSPoint cursor=NSEvent.mouseLocation;
    NSScreen *screen=NSScreen.screens.firstObject;
    for (NSScreen *s in NSScreen.screens) {
        if (NSPointInRect(cursor,s.frame)) { screen=s; break; }
    }
    targetID=screenNumber(screen);
    initialFrame=screen.frame;
    initialScale=screen.backingScaleFactor;
    origin = NSWorkspace.sharedWorkspace.frontmostApplication;
}
void kiri_restore_origin(void) {
    NSRunningApplication *target = origin;
    origin = nil;
    NSRunningApplication *selfApp = NSRunningApplication.currentApplication;
    if (!target || target.terminated || target.processIdentifier == selfApp.processIdentifier ||
        NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier != selfApp.processIdentifier) return;
    // Hand off while the frozen frame still covers the library. Never take
    // focus back from an app the user switched to during capture.
    [target activateWithOptions:0];
}

void kiri_focus_capture(void *rawView) {
    NSWindow *window = ((__bridge NSView *)rawView).window;
    if (!window) return;
    [window makeKeyAndOrderFront:nil];
    // Activation raises both the main and key windows. Keep both roles on
    // the overlay so AppKit does not bring the library forward underneath it.
    if (window.canBecomeMainWindow) [window makeMainWindow];
    if (!NSApp.isActive) {
        if (@available(macOS 14.0, *)) {
            [NSRunningApplication.currentApplication activateWithOptions:0];
        } else {
            [NSRunningApplication.currentApplication activateWithOptions:NSApplicationActivateIgnoringOtherApps];
        }
    }
}

void kiri_saved_position(double *x, double *y) {
    NSScreen *screen = selectedScreen() ?: NSScreen.mainScreen;
    NSRect work = screen.visibleFrame;
    *x = NSMinX(work) + MAX(0, (NSWidth(work) - 360) / 2);
    *y = NSMaxY(NSScreen.screens.firstObject.frame) - NSMaxY(work) + 20;
}

void kiri_place_saved(void *rawView, double height) {
    NSWindow *window = ((__bridge NSView *)rawView).window;
    NSScreen *screen = selectedScreen() ?: NSScreen.mainScreen;
    if (!window || !screen) return;
    NSRect work = screen.visibleFrame;
    CGFloat x = NSMinX(work) + MAX(0, (NSWidth(work) - 360) / 2);
    CGFloat scale = MAX(1, screen.backingScaleFactor);
    NSRect frame = NSMakeRect(round(x * scale) / scale, NSMaxY(work) - 20 - height, 360, height);
    window.animationBehavior = NSWindowAnimationBehaviorNone;
    window.hidesOnDeactivate = NO;
    window.level = NSStatusWindowLevel;
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorStationary;
    // Slint applies min/max content sizes during first layout. Anchor the
    // actual top edge, independently of the previous content height.
    NSPoint top = NSMakePoint(NSMinX(frame), NSMaxY(frame));
    if (!NSEqualPoints(top, NSMakePoint(NSMinX(window.frame), NSMaxY(window.frame))))
        [window setFrameTopLeftPoint:top];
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
    NSScreen *screen = targetID ? selectedScreen() : NSScreen.screens.firstObject;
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
    [CATransaction flush];
}

@interface KiriMenu : NSObject <NSMenuDelegate>
@property(nonatomic, assign) unsigned (*visibleCommands)(void);
@property(nonatomic, strong) NSStatusItem *item;
@property(nonatomic, assign) void (*action)(int);
@end
@implementation KiriMenu
- (void)invoke:(NSMenuItem *)sender { self.action((int)sender.tag); }
- (void)menuNeedsUpdate:(NSMenu *)menu {
    unsigned mask = self.visibleCommands();
    for (NSMenuItem *entry in menu.itemArray) {
        if (!entry.isSeparatorItem)
            entry.hidden = !(mask & (1u << entry.tag));
    }
}
@end

static KiriMenu *owner;
void kiri_menu_title(int index,const char *title) {
    if (!title) return;
    NSString *label=[NSString stringWithUTF8String:title];
    if (label) [owner.item.menu itemWithTag:index].title=label;
}
void kiri_tray(void (*callback)(int), unsigned (*visibleCommands)(void)) {
    owner = [KiriMenu new];
    owner.action = callback;
    owner.visibleCommands = visibleCommands;
    owner.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSStatusBarButton *button = owner.item.button;
    button.image = [NSImage imageWithSystemSymbolName:@"viewfinder" accessibilityDescription:@"Kiri Slint"];
    if (!button.image) button.title = @"K";
    button.toolTip = @"Kiri Slint";
    NSMenu *menu = [NSMenu new];
    menu.delegate = owner;
    // Tags are stable command IDs, not visual indices. Titles come from Rust.
    for (NSNumber *command in @[@0, @(-1), @1, @6, @7, @2, @8, @3, @4, @(-1), @5]) {
        if (command.intValue < 0) {
            NSMenuItem *divider = NSMenuItem.separatorItem;
            divider.tag = -1;
            [menu addItem:divider];
            continue;
        }
        NSMenuItem *entry = [[NSMenuItem alloc] initWithTitle:@"" action:@selector(invoke:) keyEquivalent:@""];
        entry.target = owner;
        entry.tag = command.intValue;
        [menu addItem:entry];
    }
    owner.item.menu = menu;
}

// The recording and scroll filters exclude this process. Keep the border
// non-activating so the selected application still receives wheel events.
static NSPanel *regionOutline;
// Only monitor mouse-down while the user has explicitly enabled click highlights.
// No keyboard input or event history is retained.
static id clickObserver;
static NSRect captureRect;
static NSRect captureSafeFrame;
static NSPoint controlPosition;
static void drawClick(NSPoint location) {
    if (!regionOutline || !NSPointInRect(location,captureRect)) return;
    NSPoint p=[regionOutline convertPointFromScreen:location];
    CALayer *root=regionOutline.contentView.layer;
    for(int index=0;index<2;index++){
        CGFloat d=index?4:32;
        CFTimeInterval duration=index?0.24:0.46;
        CALayer *circle=[CALayer layer];
        circle.bounds=CGRectMake(0,0,d,d);
        circle.position=p;
        circle.cornerRadius=d/2;
        CGColorRef red=[NSColor colorWithSRGBRed:216./255 green:35./255 blue:50./255 alpha:1].CGColor;
        if(index) circle.backgroundColor=red;
        else {circle.borderWidth=2.5;circle.borderColor=red;}
        [CATransaction begin];
        [CATransaction setCompletionBlock:^{[circle removeFromSuperlayer];}];
        [root addSublayer:circle];
        CAKeyframeAnimation *alpha=[CAKeyframeAnimation animationWithKeyPath:@"opacity"];
        alpha.values=@[@0,@0.78,@0.78,@0];
        alpha.keyTimes=@[@0,@0.12,@0.68,@1];
        alpha.duration=duration;
        [circle addAnimation:alpha forKey:@"fade"];
        CABasicAnimation *scale=[CABasicAnimation animationWithKeyPath:@"transform.scale"];
        scale.fromValue=index?@0.8:@0.55;scale.toValue=@1;
        scale.duration=duration*0.68;
        scale.timingFunction=[CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
        [circle addAnimation:scale forKey:@"expand"];
        [CATransaction commit];
    }
}
void kiri_show_clicks(bool enabled) {
    if (enabled && !clickObserver && regionOutline) {
        clickObserver=[NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown|NSEventMaskRightMouseDown handler:^(NSEvent *__unused e){
            drawClick(NSEvent.mouseLocation);
        }];
    }else if(!enabled && clickObserver){
        [NSEvent removeMonitor:clickObserver];
        clickObserver=nil;
    }
}
void kiri_countdown_position(void *view,bool countdown) {
    NSWindow *win=((__bridge NSView *)view).window;
    if (!regionOutline || !win) return;
    if (countdown) controlPosition=win.frame.origin;
    NSRect box=NSMakeRect(controlPosition.x,controlPosition.y,countdown?112:270,countdown?112:44);
    if (countdown) {
        box.origin.x=NSMidX(captureRect)-56;
        box.origin.y=NSMidY(captureRect)-56;
    }
    box.origin.x=MAX(NSMinX(captureSafeFrame),MIN(box.origin.x,NSMaxX(captureSafeFrame)-box.size.width));
    box.origin.y=MAX(NSMinY(captureSafeFrame),MIN(box.origin.y,NSMaxY(captureSafeFrame)-box.size.height));
    [win setFrame:box display:YES];
}

void kiri_outline_clear(void) {
    kiri_show_clicks(false);
    [regionOutline orderOut:nil];
    regionOutline=nil;
}
bool kiri_outline(void *view,uint32_t display,int w,int h,int x,int y,int width,int height,bool scroll) {
    kiri_outline_clear();
    if (!display || display!=kiri_target() || w<=0 || h<=0) return false;
    NSScreen *s=selectedScreen();
    NSRect f=s.frame, safe=s.visibleFrame;
    CGFloat sx=f.size.width/w, sy=f.size.height/h;
    NSRect region=NSMakeRect(f.origin.x+x*sx,NSMaxY(f)-(y+height)*sy,width*sx,height*sy);
    captureRect=region;captureSafeFrame=safe;
    regionOutline=[[NSPanel alloc] initWithContentRect:scroll?f:NSInsetRect(region,-2,-2)
        styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    regionOutline.opaque=NO;
    regionOutline.hasShadow=NO;
    regionOutline.backgroundColor=NSColor.clearColor;
    regionOutline.ignoresMouseEvents=YES;
    regionOutline.hidesOnDeactivate=NO;
    regionOutline.level=NSFloatingWindowLevel;
    regionOutline.collectionBehavior=NSWindowCollectionBehaviorCanJoinAllSpaces|NSWindowCollectionBehaviorFullScreenAuxiliary;
    regionOutline.contentView.wantsLayer=YES;
    CALayer *root=regionOutline.contentView.layer;
    NSRect inner=[regionOutline convertRectFromScreen:region];
    if(scroll){
        CAShapeLayer *mask=[CAShapeLayer layer];mask.frame=root.bounds;
        CGMutablePathRef path=CGPathCreateMutable();
        CGPathAddRect(path,NULL,root.bounds);CGPathAddRect(path,NULL,inner);
        mask.path=path;CGPathRelease(path);
        mask.fillColor=[NSColor colorWithWhite:0 alpha:0.45].CGColor;
        mask.fillRule=kCAFillRuleEvenOdd;
        [root addSublayer:mask];
    }
    for(int i=0;i<2;i++){
        CALayer *ring=[CALayer layer];ring.frame=NSInsetRect(inner,i-2,i-2);
        ring.borderColor=(i?NSColor.whiteColor:NSColor.blackColor).CGColor;
        ring.borderWidth=1;[root addSublayer:ring];
    }
    [regionOutline orderFrontRegardless];
    NSWindow *controls=((__bridge NSView *)view).window;
    if (scroll) {
        controls.level=regionOutline.level+1;
        controls.hidesOnDeactivate=NO;
        [controls orderFrontRegardless];
#ifdef KIRI_PROBE
        fprintf(stderr,"scroll levels controls=%ld mask=%ld\n",(long)controls.level,(long)regionOutline.level);
#endif
    }
    NSSize size=controls.frame.size;
    CGFloat left=NSMaxX(region)-size.width;
    CGFloat bottom=NSMinY(region)-size.height-10;
    if (bottom<NSMinY(safe)) bottom=NSMaxY(region)+10;
    if (bottom+size.height>NSMaxY(safe)) {
        bottom=NSMaxY(region)-size.height;
        if (NSMaxX(region)+size.width+10<=NSMaxX(safe)) left=NSMaxX(region)+10;
        else if (NSMinX(region)-size.width-10>=NSMinX(safe)) left=NSMinX(region)-size.width-10;
    }
    [controls setFrameOrigin:NSMakePoint(MAX(NSMinX(safe),MIN(left,NSMaxX(safe)-size.width)),
        MAX(NSMinY(safe),MIN(bottom,NSMaxY(safe)-size.height)))];
    return true;
}

// Return geometry only, front to back. Never copy titles into Rust or logs.
size_t kiri_windows(CGDirectDisplayID display,int w,int h,int32_t *out,size_t maxCount) {
    @autoreleasepool {
        CGRect screen=CGDisplayBounds(display);
        if (CGRectIsEmpty(screen)) return 0;
        CGFloat sx=w/screen.size.width, sy=h/screen.size.height;
        NSArray *windows=CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly|kCGWindowListExcludeDesktopElements,kCGNullWindowID));
        size_t count=0;
        for (NSDictionary *win in windows) {
            if (count==maxCount) break;
            if ([win[(id)kCGWindowOwnerPID] intValue]==getpid() || [win[(id)kCGWindowLayer] intValue]!=0 ||
                [win[(id)kCGWindowAlpha] doubleValue]<=0) continue;
            CGRect rect;
            if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)win[(id)kCGWindowBounds],&rect)) continue;
            rect=CGRectIntersection(screen,rect);
            if (CGRectIsEmpty(rect) || rect.size.width<16 || rect.size.height<16) continue;
            out[0]=lround((CGRectGetMinX(rect)-screen.origin.x)*sx);
            out[1]=lround((CGRectGetMinY(rect)-screen.origin.y)*sy);
            out[2]=lround((CGRectGetMaxX(rect)-screen.origin.x)*sx)-out[0];
            out[3]=lround((CGRectGetMaxY(rect)-screen.origin.y)*sy)-out[1];
            out+=4; count++;
        }
        return count;
    }
}
bool kiri_copy_file(const char *path) {
    @autoreleasepool {
        NSURL *url=[NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
        NSPasteboard *pb=NSPasteboard.generalPasteboard;
        [pb clearContents];
        return [pb writeObjects:@[url]];
    }
}
void kiri_dock(bool show) { [NSApp setActivationPolicy:show ? NSApplicationActivationPolicyRegular : NSApplicationActivationPolicyAccessory]; }
const char *kiri_locale(void) { return NSLocale.currentLocale.localeIdentifier.UTF8String; }
bool kiri_record_supported(void) { if (@available(macOS 15.0,*)) return true; return false; }

// Used only by the canvas diagnostic. Never replace methods in the app.
#import <QuartzCore/CAMetalLayer.h>
#import <Metal/Metal.h>
#import <objc/runtime.h>
@interface KiriDraw : NSObject
@property(atomic) uint64_t content;
@end
@implementation KiriDraw
@end
static KiriDraw *current;
void probe_content(uint64_t content) { current.content = content; }
static id<CAMetalDrawable> (*nextDrawable)(id, SEL);
static id<CAMetalDrawable> measuredNext(id layer, SEL sel) {
    id<CAMetalDrawable> drawable = nextDrawable(layer, sel);
    KiriDraw *draw = [KiriDraw new];
    current = draw;
    [drawable addPresentedHandler:^(id<MTLDrawable> d) {
        fprintf(stdout, "present,%llu,%.9f,%llu\n", (unsigned long long)d.drawableID, d.presentedTime,(unsigned long long)draw.content);
    }];
    return drawable;
}
void install_probe(void) {
    Method method = class_getInstanceMethod(CAMetalLayer.class, @selector(nextDrawable));
    nextDrawable = (void *)method_setImplementation(method, (IMP)measuredNext);
}

#import <CoreImage/CoreImage.h>
extern id<MTLTexture> kiri_convert(id<MTLDevice>,CIImage *,NSUInteger,NSUInteger);
void *kiri_test_texture(void *device) {
    @autoreleasepool {
        CIImage *blue = [[CIImage imageWithColor:[CIColor colorWithRed:0 green:0 blue:1]] imageByCroppingToRect:CGRectMake(0,0,3840,2160)];
        CIImage *red = [[CIImage imageWithColor:[CIColor colorWithRed:1 green:0 blue:0]] imageByCroppingToRect:CGRectMake(0,1080,3840,1080)];
        return (__bridge_retained void *)kiri_convert((__bridge id<MTLDevice>)device,[red imageByCompositingOverImage:blue],3840,2160);
    }
}

double probe_clock(void) { return CACurrentMediaTime(); }

#import <mach/mach.h>
uint64_t probe_rss(void) {
    mach_task_basic_info_data_t value = {0};
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&value, &count) != KERN_SUCCESS) return 0;
    return value.resident_size;
}

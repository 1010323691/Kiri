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

// One low-priority sampler for diagnostic executables only. All events use the
// same monotonic clock as MTLDrawable.presentedTime. Never spawn top per frame.
#import <sys/resource.h>
#import <sys/sysctl.h>
#import <IOKit/IOKitLib.h>
static double processSeconds(void) {
    struct rusage usage = {0};
    getrusage(RUSAGE_SELF, &usage);
    return usage.ru_utime.tv_sec + usage.ru_stime.tv_sec +
        (usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) * 1e-6;
}
static bool cpuTicks(host_cpu_load_info_data_t *ticks) {
    mach_msg_type_number_t n = HOST_CPU_LOAD_INFO_COUNT;
    mach_port_t host = mach_host_self();
    bool ok = host_statistics(host, HOST_CPU_LOAD_INFO, (host_info_t)ticks, &n) == KERN_SUCCESS;
    mach_port_deallocate(mach_task_self(),host);
    return ok;
}
static uint64_t swapouts(void) {
    vm_statistics64_data_t vm = {0};
    mach_msg_type_number_t n = HOST_VM_INFO64_COUNT;
    mach_port_t host = mach_host_self();
    kern_return_t kr=host_statistics64(host,HOST_VM_INFO64,(host_info64_t)&vm,&n);
    mach_port_deallocate(mach_task_self(),host);
    return kr==KERN_SUCCESS ? vm.swapouts : UINT64_MAX;
}
static int gpuLoad(void) {
    io_service_t device=IOServiceGetMatchingService(kIOMainPortDefault,IOServiceMatching("IOAccelerator"));
    if (!device) return -1;
    NSDictionary *stats=CFBridgingRelease(IORegistryEntryCreateCFProperty(device,CFSTR("PerformanceStatistics"),kCFAllocatorDefault,0));
    IOObjectRelease(device);
    NSNumber *busy=stats[@"Device Utilization %"];
    return busy ? busy.intValue : -1;
}
#import <stdatomic.h>
static atomic_bool stop_test;
bool probe_overloaded(void) { return atomic_load(&stop_test); }
void probe_system(void) {
    static dispatch_source_t timer;
    static host_cpu_load_info_data_t prev;
    static double lastTime, lastCPU;
    if (timer || !cpuTicks(&prev)) return;
    lastTime=CACurrentMediaTime();
    lastCPU=processSeconds();
    timer=dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER,0,0,dispatch_get_global_queue(QOS_CLASS_UTILITY,0));
    dispatch_source_set_timer(timer,dispatch_time(DISPATCH_TIME_NOW,NSEC_PER_SEC),NSEC_PER_SEC,NSEC_PER_MSEC*30);
    dispatch_source_set_event_handler(timer,^{
        @autoreleasepool {
            host_cpu_load_info_data_t now;
            if (!cpuTicks(&now)) return;
            double t=CACurrentMediaTime(),cpu=processSeconds();
            uint64_t sum=0;
            for (int i=0;i<CPU_STATE_MAX;i++) sum+=(uint32_t)(now.cpu_ticks[i]-prev.cpu_ticks[i]);
            uint32_t idle=now.cpu_ticks[CPU_STATE_IDLE]-prev.cpu_ticks[CPU_STATE_IDLE];
            int pressure=-1;
            size_t size=sizeof(pressure);
            if (sysctlbyname("kern.memorystatus_vm_pressure_level",&pressure,&size,NULL,0)) pressure=-1;
            struct xsw_usage swap={0};
            size=sizeof(swap);
            if (sysctlbyname("vm.swapusage",&swap,&size,NULL,0)) swap.xsu_used=UINT64_MAX;
            static unsigned saturated;
            double hostCPU=sum ? 100.*(sum-idle)/sum : -1.;
            saturated = hostCPU>=95. ? saturated+1 : 0;
            if (pressure>=4 || NSProcessInfo.processInfo.thermalState>=NSProcessInfoThermalStateSerious || saturated>=5)
                atomic_store(&stop_test,true);
            fprintf(stderr,"system,%.9f,%.2f,%.2f,%d,%llu,%d,%llu,%llu,%ld\n",t,
                sum ? 100.*(sum-idle)/sum : -1.,100.*(cpu-lastCPU)/(t-lastTime),
                gpuLoad(),(unsigned long long)probe_rss(),pressure,(unsigned long long)swap.xsu_used,
                (unsigned long long)swapouts(),(long)NSProcessInfo.processInfo.thermalState);
            prev=now;lastTime=t;lastCPU=cpu;
        }
    });
    dispatch_resume(timer);
}

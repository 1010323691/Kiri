#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <unistd.h>

// These waits run exclusively on the session thread. No callback owns Rust memory.
static BOOL waitFor(dispatch_semaphore_t event, int seconds) {
    return dispatch_semaphore_wait(event,dispatch_time(DISPATCH_TIME_NOW,(int64_t)seconds*NSEC_PER_SEC)) == 0;
}
static BOOL unchanged(CGDirectDisplayID display,int w,int h) {
    CGDisplayModeRef mode=CGDisplayCopyDisplayMode(display);
    if (!mode) return NO;
    BOOL match=CGDisplayIsActive(display) && (size_t)w==CGDisplayModeGetPixelWidth(mode) && (size_t)h==CGDisplayModeGetPixelHeight(mode);
    CGDisplayModeRelease(mode);
    return match;
}
API_AVAILABLE(macos(14.0))
@interface KiriRegion : NSObject
@property(nonatomic,strong) SCContentFilter *filter;
@property(nonatomic,strong) SCStreamConfiguration *config;
@property CGDirectDisplayID display;
@property int width,height;
@property(nonatomic,strong) SCStreamConfiguration *scrollConfig;
@property CGRect crop;
@end
@implementation KiriRegion
@end
void *kiri_region(CGDirectDisplayID display,int w,int h,int x,int y,int width,int height) {
    @autoreleasepool {
        if (@available(macOS 14.0,*)) {
#ifdef KIRI_PROBE
            if (!display) display=CGMainDisplayID();
#endif
            if (!unchanged(display,w,h) || !CGPreflightScreenCaptureAccess()) {fprintf(stderr,"mode=%d capture=%d\n",unchanged(display,w,h),CGPreflightScreenCaptureAccess());return NULL;}
            dispatch_semaphore_t done=dispatch_semaphore_create(0);
            __block KiriRegion *region=nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content,NSError *__unused error){
                NSMutableArray *excluded=[NSMutableArray array];
                for (SCRunningApplication *app in content.applications)
                    if (app.processID==getpid()) [excluded addObject:app];
                if (!excluded.count) fprintf(stderr,"no own application in display list\n");
                for (SCDisplay *screen in content.displays) {
                    if (screen.displayID!=display || !excluded.count) continue;
                    region=[KiriRegion new];
                    region.display=display; region.width=w; region.height=h;
                    region.filter=[[SCContentFilter alloc] initWithDisplay:screen excludingApplications:excluded exceptingWindows:@[]];
                    SCStreamConfiguration *cfg=[SCStreamConfiguration new];
                    CGFloat sx=(CGFloat)screen.width/w, sy=(CGFloat)screen.height/h;
                    cfg.sourceRect=CGRectMake(x*sx,y*sy,width*sx,height*sy);
                    cfg.width=width; cfg.height=height;
                    cfg.showsCursor=NO;
                    region.config=cfg;
                    // Keep fractional Retina points out of the screenshot scaler.
                    // Recording uses its own, unchanged configuration.
                    int left=x&~1, top=y&~1;
                    int right=MIN(w,(x+width+1)&~1), bottom=MIN(h,(y+height+1)&~1);
                    SCStreamConfiguration *scroll=[SCStreamConfiguration new];
                    scroll.width=right-left; scroll.height=bottom-top;
                    scroll.sourceRect=CGRectMake(left*sx,top*sy,scroll.width*sx,scroll.height*sy);
                    scroll.showsCursor=NO;
                    scroll.pixelFormat=kCVPixelFormatType_32BGRA;
                    scroll.colorSpaceName=kCGColorSpaceSRGB;
                    region.scrollConfig=scroll;
                    region.crop=CGRectMake(x-left,y-top,width,height);
                    break;
                }
                dispatch_semaphore_signal(done);
            }];
            if (waitFor(done,4)) return (__bridge_retained void *)region;
        }
        return NULL;
    }
}
void kiri_region_drop(void *handle) { if (handle) CFRelease(handle); }
bool kiri_scroll_frame(void *handle,void *buffer,size_t length) {
    @autoreleasepool {
        if (@available(macOS 14.0,*)) {
            KiriRegion *r=(__bridge KiriRegion *)handle;
            if (!unchanged(r.display,r.width,r.height)) return false;
            size_t w=r.config.width,h=r.config.height;
            if (length!=w*h*4) return false;
            dispatch_semaphore_t done=dispatch_semaphore_create(0);
            __block id result=nil;
            // Match native rows without a second, position-dependent Quartz conversion.
            [SCScreenshotManager captureSampleBufferWithFilter:r.filter configuration:r.scrollConfig completionHandler:^(CMSampleBufferRef sample,NSError *__unused error){
                CVPixelBufferRef frame=sample ? CMSampleBufferGetImageBuffer(sample) : NULL;
                if (frame) result=(__bridge id)frame;
                dispatch_semaphore_signal(done);
            }];
            if (!waitFor(done,3) || !result) return false;
            CVPixelBufferRef frame=(__bridge CVPixelBufferRef)result;
            if (CVPixelBufferGetWidth(frame)!=r.scrollConfig.width ||
                CVPixelBufferGetHeight(frame)!=r.scrollConfig.height ||
                CVPixelBufferGetPixelFormatType(frame)!=kCVPixelFormatType_32BGRA ||
                CVPixelBufferLockBaseAddress(frame,kCVPixelBufferLock_ReadOnly)!=kCVReturnSuccess) return false;
            size_t stride=CVPixelBufferGetBytesPerRow(frame);
            const uint8_t *base=CVPixelBufferGetBaseAddress(frame);
            if (!base || stride<4*r.scrollConfig.width) {
                CVPixelBufferUnlockBaseAddress(frame,kCVPixelBufferLock_ReadOnly);
                return false;
            }
            for (size_t y=0;y<h;y++) {
                const uint8_t *src=base+(y+(size_t)r.crop.origin.y)*stride+4*(size_t)r.crop.origin.x;
                uint8_t *dst=(uint8_t *)buffer+y*w*4;
                for(size_t x=0;x<w;x++,src+=4,dst+=4) {
                    dst[0]=src[2]; dst[1]=src[1]; dst[2]=src[0]; dst[3]=src[3];
                }
            }
            CVPixelBufferUnlockBaseAddress(frame,kCVPixelBufferLock_ReadOnly);
            return true;
        }
        return false;
    }
}
API_AVAILABLE(macos(15.0))
@interface KiriRecorder : NSObject<SCRecordingOutputDelegate,SCStreamDelegate>
@property(nonatomic,strong) SCStream *stream;
@property(nonatomic,strong) dispatch_semaphore_t ready,finished;
@property(atomic) BOOL failed,ended;
@end
@implementation KiriRecorder
-(void)recordingOutputDidStartRecording:(SCRecordingOutput *)output {
    dispatch_semaphore_signal(self.ready);
}
-(void)recordingOutputDidFinishRecording:(SCRecordingOutput *)output {
    self.ended=YES;
    dispatch_semaphore_signal(self.finished);
}
-(void)fail {
    self.failed=YES;
    dispatch_semaphore_signal(self.ready);
    dispatch_semaphore_signal(self.finished);
}
-(void)recordingOutput:(SCRecordingOutput *)output didFailWithError:(NSError *)error { [self fail]; }
-(void)stream:(SCStream *)stream didStopWithError:(NSError *)error { [self fail]; }
@end
void *kiri_record_begin(void *handle,const char *filename,bool system,bool mic,bool cursor,bool clicks,const char *uid) {
    @autoreleasepool {
        if (@available(macOS 15.0,*)) {
            KiriRegion *r=(__bridge KiriRegion *)handle;
            if (!unchanged(r.display,r.width,r.height)) return NULL;
            if (mic) {
                dispatch_semaphore_t permission=dispatch_semaphore_create(0);
                __block BOOL allowed=NO;
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted){
                    allowed=granted;
                    dispatch_semaphore_signal(permission);
                }];
                if (!waitFor(permission,30) || !allowed) return NULL;
            }
            SCStreamConfiguration *cfg=r.config;
            if(mic && uid && *uid){
                NSString *deviceID=[NSString stringWithUTF8String:uid];
                AVCaptureDevice *device=[AVCaptureDevice deviceWithUniqueID:deviceID];
                if (!device.connected || ![device hasMediaType:AVMediaTypeAudio]) return NULL;
                cfg.microphoneCaptureDeviceID=deviceID;
            }
            cfg.showMouseClicks=clicks;
            if (clicks) cfg.pixelFormat=kCVPixelFormatType_32BGRA;
            cfg.showsCursor=cursor; cfg.capturesAudio=system; cfg.captureMicrophone=mic;
            cfg.excludesCurrentProcessAudio=YES;
            cfg.minimumFrameInterval=CMTimeMake(1,60);
            SCRecordingOutputConfiguration *out=[SCRecordingOutputConfiguration new];
            out.outputURL=[NSURL fileURLWithPath:[NSString stringWithUTF8String:filename]];
            out.outputFileType=AVFileTypeMPEG4;
            out.videoCodecType=AVVideoCodecTypeH264;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
            if (@available(macOS 27.0,*)) out.mixesAudioWithMicrophone=system && mic;
#endif
            KiriRecorder *rec=[KiriRecorder new];
            rec.ready=dispatch_semaphore_create(0); rec.finished=dispatch_semaphore_create(0);
            rec.stream=[[SCStream alloc] initWithFilter:r.filter configuration:cfg delegate:rec];
            SCRecordingOutput *output=[[SCRecordingOutput alloc] initWithConfiguration:out delegate:rec];
            if (![rec.stream addRecordingOutput:output error:NULL]) return NULL;
            [rec.stream startCaptureWithCompletionHandler:^(NSError *error){if(error) [rec fail];}];
            if (waitFor(rec.ready,8) && !rec.failed) return (__bridge_retained void *)rec;
            [rec.stream stopCaptureWithCompletionHandler:nil];
        }
        return NULL;
    }
}
bool kiri_record_active(void *handle) {
    if (@available(macOS 15.0,*)) {
        KiriRecorder *rec=(__bridge KiriRecorder *)handle;
        return !rec.failed && !rec.ended;
    }
    return false;
}
bool kiri_record_end(void *handle) {
    @autoreleasepool {
        if (@available(macOS 15.0,*)) {
            KiriRecorder *rec=(__bridge_transfer KiriRecorder *)handle;
            [rec.stream stopCaptureWithCompletionHandler:^(NSError *error){ if(error && !rec.ended) [rec fail]; }];
            return waitFor(rec.finished,20) && rec.ended && !rec.failed;
        }
        return false;
    }
}

// Metering is only started by an explicit button. Discard all samples after
// reading their level. The serial owner stops the input before capture starts.
@interface KiriMeter : NSObject<AVCaptureAudioDataOutputSampleBufferDelegate>
@property(nonatomic,strong) AVCaptureSession *session;
@property(atomic) float level;
@end
@implementation KiriMeter
-(void)captureOutput:(AVCaptureOutput *)output didOutputSampleBuffer:(CMSampleBufferRef)buffer fromConnection:(AVCaptureConnection *)connection {
    AVCaptureAudioChannel *channel=connection.audioChannels.firstObject;
    self.level=channel ? MAX(0,MIN(1,(channel.averagePowerLevel+60)/60)) : 0;
}
@end
char *kiri_inputs(void){
    @autoreleasepool{
        NSMutableArray *items=[NSMutableArray array];
        if (@available(macOS 14.0,*)) for (AVCaptureDevice *d in [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:@[AVCaptureDeviceTypeMicrophone,AVCaptureDeviceTypeExternal] mediaType:AVMediaTypeAudio position:AVCaptureDevicePositionUnspecified].devices)
            if (d.connected) [items addObject:@[d.uniqueID,d.localizedName]];
        NSData *data=[NSJSONSerialization dataWithJSONObject:items options:0 error:nil];
        return data ? strndup(data.bytes,data.length) : NULL;
    }
}
void kiri_free_inputs(char *v){ free(v); }
void *kiri_meter_begin(const char *uid){
    @autoreleasepool{
        dispatch_semaphore_t done=dispatch_semaphore_create(0);
        __block BOOL allowed=NO;
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted){
            allowed=granted; dispatch_semaphore_signal(done);
        }];
        if(!waitFor(done,30) || !allowed) return NULL;
        AVCaptureDevice *d=*uid ? [AVCaptureDevice deviceWithUniqueID:[NSString stringWithUTF8String:uid]] : [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeAudio];
        if (!d || !d.connected || ![d hasMediaType:AVMediaTypeAudio]) return NULL;
        AVCaptureDeviceInput *input=[AVCaptureDeviceInput deviceInputWithDevice:d error:nil];
        KiriMeter *m=[KiriMeter new];
        m.session=[AVCaptureSession new];
        if(!input || ![m.session canAddInput:input]) return NULL;
        [m.session addInput:input];
        AVCaptureAudioDataOutput *out=[AVCaptureAudioDataOutput new];
        if(![m.session canAddOutput:out]) return NULL;
        [m.session addOutput:out];
        [out setSampleBufferDelegate:m queue:dispatch_queue_create("kiri.input-level",DISPATCH_QUEUE_SERIAL)];
        [m.session startRunning];
        if (!m.session.running) return NULL;
        return (__bridge_retained void *)m;
    }
}
float kiri_meter_read(void *meter){
    KiriMeter *m=(__bridge KiriMeter *)meter;
    return m.session.running ? m.level : -1;
}
void kiri_meter_stop(void *meter){
    @autoreleasepool{KiriMeter *m=CFBridgingRelease(meter); [m.session stopRunning];}
}

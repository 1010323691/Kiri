#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>

// Main thread only. The layer stays in the Slint library window and AVFoundation
// owns decode surfaces and the audio clock.
extern AVVideoComposition *kiri_preview_composition(AVAsset *,const void *,size_t,const void *,size_t,const size_t *);
@interface KiriVideoHost : NSView
@end
@implementation KiriVideoHost
- (NSView *)hitTest:(NSPoint)point { return nil; }
@end
static AVPlayer *player;
static AVPlayerLayer *layer;
static NSView *host;
static uint64_t seekNumber;
static bool seeking;
static float requestedRate;
void kiri_video_close(void) {
    ++seekNumber;
    seeking = false;
    requestedRate = 0;
    [player pause];
    [player.currentItem cancelPendingSeeks];
    [player replaceCurrentItemWithPlayerItem:nil];
    layer.player = nil;
    [layer removeFromSuperlayer];
    [host removeFromSuperview];
    host = nil;
    layer = nil;
    player = nil;
}
bool kiri_video_open(void *view, const char *source,const void *effects,size_t count,const void *layers,size_t len,const size_t *order) {
    kiri_video_close();
    NSView *parent = (__bridge NSView *)view;
    NSString *path = [[NSFileManager defaultManager] stringWithFileSystemRepresentation:source length:strlen(source)];
    if (!parent || !path) return false;
    AVPlayerItem *item=[AVPlayerItem playerItemWithURL:[NSURL fileURLWithPath:path]];
    if(count || len){
        item.videoComposition=kiri_preview_composition(item.asset,effects,count,layers,len,order);
        if (!item.videoComposition) return false;
    }
    player = [AVPlayer playerWithPlayerItem:item];
    player.actionAtItemEnd = AVPlayerActionAtItemEndPause;
    layer = [AVPlayerLayer playerLayerWithPlayer:player];
    layer.videoGravity = AVLayerVideoGravityResizeAspect;
    host = [[KiriVideoHost alloc] initWithFrame:NSZeroRect];
    host.wantsLayer = YES;
    host.layer = layer;
    [parent addSubview:host];
    return player!=nil;
}
void kiri_video_layout(double x,double y,double w,double h,bool hide) {
    if (!host) return;
    host.hidden=hide;
    NSView *parent=host.superview;
    NSRect frame=NSMakeRect(x,parent.isFlipped?y:NSHeight(parent.bounds)-y-h,w,h);
    if (!NSEqualRects(frame,host.frame)) host.frame=frame;
}
void kiri_video_rate(float rate) {
    requestedRate=rate;
    if (!rate) [player pause];
    else if (!seeking) [player playImmediatelyAtRate:rate];
}
void kiri_video_seek(double position,bool exact) {
    if (!player) return;
    uint64_t id=++seekNumber;
    seeking=true;
    [player pause];
    [player.currentItem cancelPendingSeeks];
    CMTime tolerance=exact?kCMTimeZero:CMTimeMake(1,4);
    [player seekToTime:CMTimeMakeWithSeconds(position,60000) toleranceBefore:tolerance toleranceAfter:tolerance completionHandler:^(BOOL finished){
        dispatch_async(dispatch_get_main_queue(),^{
            if (id!=seekNumber) return;
            seeking=false;
            if (finished && exact && requestedRate>0) [player playImmediatelyAtRate:requestedRate];
        });
    }];
}
double kiri_video_time(void) {
    if (!player || player.status==AVPlayerStatusFailed) return -2;
    if (seeking || player.status!=AVPlayerStatusReadyToPlay) return -1;
    return CMTimeGetSeconds(player.currentTime);
}

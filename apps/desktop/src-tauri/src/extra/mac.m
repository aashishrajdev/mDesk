// An extra screen that isn't there: macOS draws it, this captures it and encodes it. mac.rs is the
// other side.

#import <CoreAudio/CoreAudio.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#import <stdatomic.h>

// Only mdesk_extra_start checks for macOS 12.3: the rest needs what it made. And not with @available, whose
// runtime part Rust doesn't link.
#pragma clang diagnostic ignored "-Wunguarded-availability-new"

// macOS has no public way to add a screen. Every app that does it uses these.
@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(uint32_t)width height:(uint32_t)height refreshRate:(double)rate;
@end
@interface CGVirtualDisplaySettings : NSObject
@property uint32_t hiDPI;
@property(copy) NSArray *modes;
@end
@interface CGVirtualDisplayDescriptor : NSObject
@property(copy) NSString *name;
@property uint32_t maxPixelsWide, maxPixelsHigh, vendorID, productID, serialNum;
@property CGSize sizeInMillimeters;
@property(strong) dispatch_queue_t queue;
@end
@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@property(readonly) uint32_t displayID;
@end

/// Returns the quality that the link takes now, in percent, or 0 when the next picture has to be a key picture.
typedef int (*OnPicture)(void *to, const uint8_t *data, size_t size, bool key, uint64_t micros);
typedef void (*OnEnd)(void *to);
/// What `SoundSender` in the core wants.
typedef void (*OnSound)(void *to, const uint8_t *data, size_t size);

@interface Extra : NSObject <SCStreamOutput, SCStreamDelegate> {
  @public
    void *to;
    OnPicture picture;
    OnEnd ended;
    OnSound sound;
    CGVirtualDisplay *display;
    SCStream *stream;
    SCStreamConfiguration *config;
    bool loud; // the device plays what this Mac plays
    VTCompressionSessionRef encoder;
    /// Everything below is only touched on this queue.
    dispatch_queue_t queue;
    CVPixelBufferRef last;
    bool stopped;
    atomic_bool wantsKey;
    int64_t bits; // a second, at full quality
    int quality; // in percent
    bool busy; // the encoder has a picture
    bool late; // a newer one came meanwhile
}
@end

@implementation Extra

- (void)stream:(SCStream *)from didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (type == SCStreamOutputTypeAudio) return [self hear:sample];
    // Without a picture it only says that nothing changed.
    CVPixelBufferRef pixels = CMSampleBufferGetImageBuffer(sample);
    if (!pixels || stopped) return;
    CVPixelBufferRetain(pixels);
    CVPixelBufferRelease(last);
    last = pixels;
    [self encode];
}

/// From a float for each side to 16 bit, left and right in turns.
- (void)hear:(CMSampleBufferRef)sample {
    struct { AudioBufferList list; AudioBuffer right; } parts;
    CMBlockBufferRef block = NULL;
    if (stopped || CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(sample, NULL, &parts.list, sizeof parts, NULL, NULL, 0, &block) != noErr) return;
    if (parts.list.mNumberBuffers == 2) {
        const float *left = parts.list.mBuffers[0].mData, *right = parts.right.mData;
        size_t count = parts.list.mBuffers[0].mDataByteSize / sizeof(float);
        NSMutableData *data = [NSMutableData dataWithLength:count * 4];
        int16_t *to16 = data.mutableBytes;
        for (size_t i = 0; i < count; i++) {
            to16[i * 2] = (int16_t)(fmaxf(-1, fminf(1, left[i])) * 32767);
            to16[i * 2 + 1] = (int16_t)(fmaxf(-1, fminf(1, right[i])) * 32767);
        }
        sound(to, data.bytes, data.length);
    }
    CFRelease(block);
}

/// On the queue.
- (void)encode {
    if (stopped || !last) return;
    // One at a time: the encoder is slower than a fast screen, and a row of waiting pictures adds up to 75 ms.
    late = busy;
    if (busy) return;
    busy = true;
    NSDictionary *how = atomic_exchange(&wantsKey, false) ? @{(id)kVTEncodeFrameOptionKey_ForceKeyFrame : @YES} : nil;
    CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
    OSStatus failed = VTCompressionSessionEncodeFrameWithOutputHandler(
        encoder, last, now, kCMTimeInvalid, (__bridge CFDictionaryRef)how, NULL,
        ^(OSStatus status, VTEncodeInfoFlags _, CMSampleBufferRef out) {
            int link = status == noErr && out ? [self send:out] : 0;
            dispatch_async(self->queue, ^{ [self done:link]; });
        });
    if (failed != noErr) [self done:0];
}

/// On the queue. `link` is what `OnPicture` returned.
- (void)done:(int)link {
    busy = false;
    if (stopped) return;
    if (link && abs(link - quality) >= 5) {
        // A worse picture in time is better than a good one that is late.
        quality = link;
        VTSessionSetProperty(encoder, kVTCompressionPropertyKey_AverageBitRate, (__bridge CFNumberRef)@(bits * link / 100));
    }
    // Pictures come only when something changes, so without this a lost one could stay lost.
    if (!link && !atomic_exchange(&wantsKey, true)) {
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC), queue, ^{
            if (atomic_load(&self->wantsKey)) [self encode];
        });
    }
    if (late) [self encode];
}

/// With start codes where the encoder puts lengths, and what a decoder needs first in front of key pictures.
- (int)send:(CMSampleBufferRef)out {
    static const uint8_t start[4] = {0, 0, 0, 1};
    NSArray *about = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(out, false);
    bool key = ![about.firstObject[(id)kCMSampleAttachmentKey_NotSync] boolValue];
    NSMutableData *data = [NSMutableData data];
    if (key) {
        CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(out);
        size_t count = 0;
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, 0, NULL, NULL, &count, NULL);
        for (size_t i = 0; i < count; i++) {
            const uint8_t *set;
            size_t size;
            if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, i, &set, &size, NULL, NULL) != noErr) return 0;
            [data appendBytes:start length:4];
            [data appendBytes:set length:size];
        }
    }
    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(out);
    size_t at = data.length, size = block ? CMBlockBufferGetDataLength(block) : 0;
    if (!size) return 0;
    data.length = at + size;
    uint8_t *bytes = data.mutableBytes;
    if (CMBlockBufferCopyDataBytes(block, 0, size, bytes + at) != noErr) return 0;
    while (at + 4 <= data.length) {
        uint32_t length;
        memcpy(&length, bytes + at, 4);
        memcpy(bytes + at, start, 4);
        at += 4 + CFSwapInt32BigToHost(length);
    }
    CMTime time = CMSampleBufferGetPresentationTimeStamp(out);
    return picture(to, bytes, data.length, key, (uint64_t)(CMTimeGetSeconds(time) * 1e6));
}

/// The user can stop it in the menu bar, too.
- (void)stream:(SCStream *)from didStopWithError:(NSError *)error {
    dispatch_async(queue, ^{
        if (!self->stopped) self->ended(self->to);
    });
}

@end

/// The output that mDesk muted. 0 for none.
static AudioObjectID muted;

static bool mute(AudioObjectID device, bool on) {
    AudioObjectPropertyAddress what = {kAudioDevicePropertyMute, kAudioDevicePropertyScopeOutput, kAudioObjectPropertyElementMain};
    UInt32 now, size = sizeof now, want = on;
    // Not when the user did it already: then it stays muted afterwards, too.
    return AudioObjectGetPropertyData(device, &what, 0, NULL, &size, &now) == noErr && now != want &&
           AudioObjectSetPropertyData(device, &what, 0, NULL, sizeof want, &want) == noErr;
}

static void unmute(void) {
    if (muted) mute(muted, false);
    muted = 0;
}

/// Keeps this Mac quiet while a device plays its sound. Always called on the same thread, and at the end.
// shortcut: only the output that is in use now, and some screens can't be muted; follow a change of the output
// when someone asks.
static void hush(bool on) {
    static int devices;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ atexit(unmute); });
    devices += on ? 1 : -1;
    if (!devices) return unmute();
    if (muted) return;
    AudioObjectPropertyAddress what = {kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
    AudioObjectID device = 0;
    UInt32 size = sizeof device;
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &what, 0, NULL, &size, &device) == noErr && mute(device, true)) muted = device;
}

static SCDisplay *find(CGDirectDisplayID id, NSError **error) {
    // It takes a moment until a new screen is known everywhere.
    for (int i = 0; i < 40; i++) {
        __block SCDisplay *found;
        __block NSError *failed;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *content, NSError *e) {
            for (SCDisplay *d in content.displays) if (d.displayID == id) found = d;
            failed = e;
            dispatch_semaphore_signal(done);
        }];
        dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        if (found) return found;
        *error = failed;
        if (failed) return nil;
        usleep(50000);
    }
    return nil;
}

static OSStatus encoder(int32_t width, int32_t height, VTCompressionSessionRef *made) {
    // Low latency: no picture waits for a later one.
    NSDictionary *fast = @{(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl : @YES};
    return VTCompressionSessionCreate(
        NULL, width, height, kCMVideoCodecType_H264, (__bridge CFDictionaryRef)fast, NULL, NULL, NULL, NULL, made);
}

/// The first encoder takes a second or more to come up, the next ones a few milliseconds. This makes the first.
void mdesk_extra_warm(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        VTCompressionSessionRef first = NULL;
        if (encoder(1280, 720, &first) != noErr) return;
        VTCompressionSessionInvalidate(first);
        CFRelease(first);
    });
}

/// macOS starts an upright screen with everything at half the size. This picks the sharp size instead.
static void sharpen(CGDirectDisplayID screen, size_t width, size_t height) {
    NSDictionary *all = [NSDictionary dictionaryWithObject:@YES forKey:(__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes];
    // It takes a moment until the sizes of a new screen are known here.
    for (int i = 0; i < 20; i++) {
        if (CGDisplayBounds(screen).size.width == width / 2) return;
        NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(screen, (__bridge CFDictionaryRef)all));
        for (id each in modes) {
            CGDisplayModeRef mode = (__bridge CGDisplayModeRef)each;
            if (CGDisplayModeGetPixelWidth(mode) == width && CGDisplayModeGetPixelHeight(mode) == height &&
                CGDisplayModeGetWidth(mode) == width / 2) {
                CGDisplaySetDisplayMode(screen, mode, NULL);
                return;
            }
        }
        usleep(50000);
    }
}

static NSString *begin(Extra *e, NSString *name, uint32_t serial, int32_t width, int32_t height, int32_t rate) {
    Class Descriptor = NSClassFromString(@"CGVirtualDisplayDescriptor"), Settings = NSClassFromString(@"CGVirtualDisplaySettings");
    Class Mode = NSClassFromString(@"CGVirtualDisplayMode"), Display = NSClassFromString(@"CGVirtualDisplay");
    if (!Descriptor || !Settings || !Mode || !Display) return @"This version of macOS doesn't let mDesk add a screen.";

    CGVirtualDisplayDescriptor *what = [Descriptor new];
    what.name = name;
    what.maxPixelsWide = width;
    what.maxPixelsHigh = height;
    // macOS remembers by these where the user put the screen.
    what.vendorID = 0x6d44;
    what.productID = 1;
    what.serialNum = serial;
    what.sizeInMillimeters = CGSizeMake(width / 264.0 * 25.4, height / 264.0 * 25.4); // an iPad's pixels per inch
    what.queue = e->queue;
    CGVirtualDisplaySettings *settings = [Settings new];
    settings.hiDPI = 1;
    settings.modes = @[ [[Mode alloc] initWithWidth:width / 2 height:height / 2 refreshRate:rate] ];
    e->display = [[Display alloc] initWithDescriptor:what];
    if (!e->display || ![e->display applySettings:settings]) return @"macOS didn't add the screen.";
    sharpen(e->display.displayID, width, height);

    OSStatus status = encoder(width, height, &e->encoder);
    if (status != noErr) return [NSString stringWithFormat:@"The Mac can't encode a screen of this size (%d).", (int)status];
    // Small text stays readable while it moves. About 25 Mbit/s for an iPad, and next to nothing for a still screen.
    e->bits = (int64_t)width * height * 13 / 2;
    e->quality = 100;
    NSDictionary *how = @{
        (id)kVTCompressionPropertyKey_RealTime : @YES,
        (id)kVTCompressionPropertyKey_AllowFrameReordering : @NO,
        (id)kVTCompressionPropertyKey_ProfileLevel : (id)kVTProfileLevel_H264_High_AutoLevel,
        (id)kVTCompressionPropertyKey_ExpectedFrameRate : @(rate),
        // Only when asked for: the link loses nothing, and a key picture is large.
        (id)kVTCompressionPropertyKey_MaxKeyFrameInterval : @(INT32_MAX),
        (id)kVTCompressionPropertyKey_AverageBitRate : @(e->bits),
        (id)kVTCompressionPropertyKey_ColorPrimaries : (id)kCMFormatDescriptionColorPrimaries_ITU_R_709_2,
        (id)kVTCompressionPropertyKey_TransferFunction : (id)kCMFormatDescriptionTransferFunction_ITU_R_709_2,
        (id)kVTCompressionPropertyKey_YCbCrMatrix : (id)kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2,
    };
    // One by one, because an older encoder may not know all of them.
    for (NSString *key in how) VTSessionSetProperty(e->encoder, (__bridge CFStringRef)key, (__bridge CFTypeRef)how[key]);

    NSError *error;
    SCDisplay *shown = find(e->display.displayID, &error);
    if (!shown) return error.localizedDescription ?: @"macOS didn't show the new screen.";
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    config.width = width;
    config.height = height;
    config.minimumFrameInterval = kCMTimeZero; // with the screen's own rhythm: any other makes the pictures uneven
    config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
    config.colorMatrix = kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
    config.queueDepth = 5;
    SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:shown excludingWindows:@[]];
    e->config = config;
    e->stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:e];
    if (![e->stream addStreamOutput:e type:SCStreamOutputTypeScreen sampleHandlerQueue:e->queue error:&error]) {
        return error.localizedDescription;
    }
    __block NSError *failed;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    [e->stream startCaptureWithCompletionHandler:^(NSError *why) {
        failed = why;
        dispatch_semaphore_signal(done);
    }];
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) return @"macOS didn't start the new screen.";
    return failed.localizedDescription;
}

static void end(Extra *e) {
    if (e->loud) hush(false);
    if (e->stream) {
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [e->stream stopCaptureWithCompletionHandler:^(NSError *_) { dispatch_semaphore_signal(done); }];
        dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    }
    dispatch_sync(e->queue, ^{
        e->stopped = true;
        CVPixelBufferRelease(e->last);
        e->last = NULL;
    });
    if (e->encoder) {
        // Waits for the pictures that are still in there, so that none comes after this.
        VTCompressionSessionCompleteFrames(e->encoder, kCMTimeInvalid);
        VTCompressionSessionInvalidate(e->encoder);
        CFRelease(e->encoder);
        e->encoder = NULL;
    }
    // macOS takes the screen away with it, and puts its windows on another one.
    e->display = nil;
}

/// Blocks for up to a few seconds. Null when it fails: `why` then says why, and goes to `free`.
void *mdesk_extra_start(
    const char *name, uint32_t serial, int32_t width, int32_t height, int32_t rate, OnPicture picture, OnEnd ended, OnSound sound,
    void *to, char **why
) {
    @autoreleasepool {
        NSString *problem = @"An extra screen needs macOS 12.3 or newer.";
        if (NSClassFromString(@"SCStream")) {
            if (CGPreflightScreenCaptureAccess()) {
                Extra *e = [Extra new];
                e->to = to;
                e->picture = picture;
                e->ended = ended;
                e->sound = sound;
                e->queue = dispatch_queue_create("mdesk.extra", DISPATCH_QUEUE_SERIAL);
                problem = begin(e, @(name), serial, width, height, rate);
                if (!problem) return (void *)CFBridgingRetain(e);
                end(e);
            } else {
                CGRequestScreenCaptureAccess(); // also lists mDesk in System Settings
                problem = @"On the Mac, allow mDesk in System Settings, under Privacy & Security, Screen & System Audio "
                           "Recording. Then quit mDesk there and open it again.";
            }
        }
        *why = strdup(problem.UTF8String);
        return NULL;
    }
}

/// Sends a key picture soon, even when nothing changes.
void mdesk_extra_refresh(void *extra) {
    Extra *e = (__bridge Extra *)extra;
    dispatch_async(e->queue, ^{
        atomic_store(&e->wantsKey, true);
        [e encode];
    });
}

/// Whether the device plays what this Mac plays. Returns false before macOS 13, which can't capture it.
bool mdesk_extra_sound(void *extra, bool on) {
    @autoreleasepool {
        Extra *e = (__bridge Extra *)extra;
        if (on == e->loud) return true;
        if (![e->config respondsToSelector:@selector(setCapturesAudio:)]) return false;
        NSError *error;
        if (on && ![e->stream addStreamOutput:e type:SCStreamOutputTypeAudio sampleHandlerQueue:e->queue error:&error]) return false;
        if (!on) [e->stream removeStreamOutput:e type:SCStreamOutputTypeAudio error:&error];
        e->config.capturesAudio = on;
        e->config.sampleRate = 48000;
        e->config.channelCount = 2;
        [e->stream updateConfiguration:e->config completionHandler:^(NSError *_) {}];
        e->loud = on;
        hush(on);
        return true;
    }
}

/// Where it is among the other screens, in points.
CGRect mdesk_extra_bounds(void *extra) {
    return CGDisplayBounds(((__bridge Extra *)extra)->display.displayID);
}

/// Nothing is called any more once this returns.
void mdesk_extra_stop(void *extra) {
    @autoreleasepool {
        end((Extra *)CFBridgingRelease(extra));
    }
}

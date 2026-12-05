#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurface.h>
#import <QuartzCore/QuartzCore.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stdbool.h>

typedef void (*WindowCallback)(void *, uint32_t, uint32_t, const char *, bool);

static NSArray<NSDictionary *> *visibleWindows(void) {
    return CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
}

static NSString *windowTitle(NSDictionary *entry) {
    if ([entry[(__bridge NSString *)kCGWindowLayer] intValue] != 0 ||
        [entry[(__bridge NSString *)kCGWindowAlpha] doubleValue] <= 0) {
        return nil;
    }
    NSString *title = entry[(__bridge NSString *)kCGWindowName];
    return title.length ? title : nil;
}

bool wp_windows(void *context, WindowCallback callback) {
    @autoreleasepool {
        NSArray *windows = visibleWindows();
        if (!windows) return false;
        pid_t foreground = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
        bool seenForeground = false;
        for (NSDictionary *entry in windows) {
            NSString *title = windowTitle(entry);
            pid_t pid = [entry[(__bridge NSString *)kCGWindowOwnerPID] intValue];
            uint32_t number = [entry[(__bridge NSString *)kCGWindowNumber] unsignedIntValue];
            if (!pid || pid == NSProcessInfo.processInfo.processIdentifier || !number) continue;
            bool active = pid == foreground && !seenForeground &&
                [entry[(__bridge NSString *)kCGWindowLayer] intValue] == 0;
            if (active) seenForeground = true;
            if (title.UTF8String) callback(context, number, (uint32_t)pid, title.UTF8String, active);
        }
        return true;
    }
}

static id axAttribute(AXUIElementRef element, CFStringRef attribute) {
    CFTypeRef value = NULL;
    if (AXUIElementCopyAttributeValue(element, attribute, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static bool near(CGRect a, CGRect b) {
    return fabs(a.origin.x - b.origin.x) <= 2 && fabs(a.origin.y - b.origin.y) <= 2 &&
           fabs(a.size.width - b.size.width) <= 2 && fabs(a.size.height - b.size.height) <= 2;
}

static bool boundsOf(NSDictionary *entry, CGRect *bounds) {
    NSDictionary *value = entry[(__bridge NSString *)kCGWindowBounds];
    return value && CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)value, bounds);
}

int wp_focus(uint32_t number, uint32_t pid) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        NSArray *windows = visibleWindows();
        NSString *title = nil;
        CGRect bounds;
        for (NSDictionary *entry in windows) {
            if ([entry[(__bridge NSString *)kCGWindowNumber] unsignedIntValue] == number &&
                [entry[(__bridge NSString *)kCGWindowOwnerPID] unsignedIntValue] == pid &&
                boundsOf(entry, &bounds)) {
                title = windowTitle(entry);
                break;
            }
        }
        if (!title) return 2;
        // There is no public AX window ID. Refuse ambiguous title/bounds matches.
        for (NSDictionary *entry in windows) {
            CGRect other;
            if ([entry[(__bridge NSString *)kCGWindowNumber] unsignedIntValue] != number &&
                [entry[(__bridge NSString *)kCGWindowOwnerPID] unsignedIntValue] == pid &&
                [windowTitle(entry) isEqualToString:title] &&
                boundsOf(entry, &other) && near(other, bounds)) return 2;
        }
        AXUIElementRef app = AXUIElementCreateApplication((pid_t)pid);
        if (!app) return 2;
        AXUIElementSetMessagingTimeout(app, 0.25f);
        NSArray *axWindows = axAttribute(app, kAXWindowsAttribute);
        AXUIElementRef match = NULL;
        if ([axWindows isKindOfClass:NSArray.class]) {
            for (id object in axWindows) {
                AXUIElementRef window = (__bridge AXUIElementRef)object;
                if (CFGetTypeID(window) != AXUIElementGetTypeID() ||
                    ![axAttribute(window, kAXTitleAttribute) isEqual:title]) continue;
                id position = axAttribute(window, kAXPositionAttribute);
                id size = axAttribute(window, kAXSizeAttribute);
                CGRect other;
                if (!position || !size ||
                    CFGetTypeID((__bridge CFTypeRef)position) != AXValueGetTypeID() ||
                    CFGetTypeID((__bridge CFTypeRef)size) != AXValueGetTypeID() ||
                    !AXValueGetValue((__bridge AXValueRef)position, kAXValueCGPointType, &other.origin) ||
                    !AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &other.size) ||
                    !near(other, bounds)) continue;
                if (match) { match = NULL; break; }
                match = window;
            }
        }
        bool raised = false;
        if (match) {
            NSRunningApplication *application =
                [NSRunningApplication runningApplicationWithProcessIdentifier:(pid_t)pid];
            bool activated = application.active || [application activateWithOptions:0];
            raised = activated && AXUIElementPerformAction(match, kAXRaiseAction) == kAXErrorSuccess;
        }
        CFRelease(app);
        return raised ? 0 : 2;
    }
}

bool wp_capture_permission(bool request) {
    return request ? CGRequestScreenCaptureAccess() : CGPreflightScreenCaptureAccess();
}

// The panel leaves the Dock while it is hidden in the menu bar, and returns in front.
// Called from the UI (main) thread.
void wp_set_dock_icon(bool visible) {
    if (!NSThread.isMainThread) return;
    NSApplication *app = NSApplication.sharedApplication;
    [app setActivationPolicy:visible ? NSApplicationActivationPolicyRegular
                                     : NSApplicationActivationPolicyAccessory];
    if (visible) [app activate];
}

// MARK: Live thumbnails
//
// Every function below runs AppKit work on the main thread. Rust coordinates are physical pixels
// with a top-left origin on the primary display; they are scaled by the primary display's backing
// scale factor and flipped into Cocoa's bottom-left point space.

enum { ThumbActivate = 0, ThumbMinimize = 1, ThumbMoved = 2, ThumbResized = 3 };

typedef void (*ThumbCallback)(void *, uint32_t, uint32_t, uint32_t, int32_t, int32_t);

typedef struct {
    uint32_t min_width, min_height, max_width, max_height;
} ThumbConfig;

typedef struct {
    int32_t x, y;
    uint32_t width, height;
    const char *label;
    bool active;
    uint8_t opacity;
    bool show_label;
    bool highlight;
    uint8_t highlight_rgb[3];
    uint8_t highlight_width;
    bool locked;
    uint8_t max_fps;
} ThumbState;

static void *thumbContext;
static ThumbCallback thumbCallback;
static ThumbConfig thumbConfig = {96, 54, 960, 540};

static void onMain(dispatch_block_t block) {
    if (NSThread.isMainThread) block();
    else dispatch_sync(dispatch_get_main_queue(), block);
}

static void primaryScreen(CGFloat *scale, CGFloat *height) {
    NSScreen *screen = NSScreen.screens.firstObject;
    *scale = screen.backingScaleFactor > 0 ? screen.backingScaleFactor : 1;
    *height = screen ? screen.frame.size.height : 0;
}

@interface WPThumbPanel : NSPanel
@end

@implementation WPThumbPanel
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

@class WPThumb;

@interface WPThumbView : NSView
@property (nonatomic, weak) WPThumb *owner;
@end

API_AVAILABLE(macos(14.0))
@interface WPThumb : NSObject <SCStreamOutput, SCStreamDelegate>
- (instancetype)initWithWindow:(uint32_t)number pid:(uint32_t)pid;
- (void)apply:(const ThumbState *)state;
- (void)close;
- (void)leftDown:(NSEvent *)event;
- (void)leftUp;
- (void)rightDown;
- (void)rightUp;
- (void)dragged;
@end

@implementation WPThumbView
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }
- (void)mouseDown:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner leftDown:event];
}
- (void)mouseUp:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner leftUp];
}
- (void)rightMouseDown:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner rightDown];
}
- (void)rightMouseUp:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner rightUp];
}
- (void)mouseDragged:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner dragged];
}
- (void)rightMouseDragged:(NSEvent *)event {
    if (@available(macOS 14.0, *)) [self.owner dragged];
}
@end

typedef enum { DragNone = 0, DragMove, DragResize } DragMode;

@implementation WPThumb {
    uint32_t _number, _pid;
    WPThumbPanel *_panel;
    WPThumbView *_view;
    CALayer *_image;
    CATextLayer *_label;
    dispatch_queue_t _captureQueue;
    // Capture state. `_generation` invalidates in-flight starts after a stop or close.
    SCStream *_stream;
    BOOL _starting;
    NSUInteger _generation;
    size_t _streamWidth, _streamHeight;
    uint8_t _streamFps;
    // Last applied state.
    BOOL _shown, _closed, _active, _highlight, _showLabel, _locked;
    uint8_t _fps, _highlightWidth, _highlightRgb[3];
    CFTimeInterval _lastResizeCapture;
    // Mouse state.
    BOOL _leftHeld, _rightHeld, _moved, _resized, _hasPending;
    DragMode _mode;
    NSPoint _dragMouse;
    NSRect _dragFrame, _pending;
}

- (instancetype)initWithWindow:(uint32_t)number pid:(uint32_t)pid {
    if (!(self = [super init])) return nil;
    _number = number;
    _pid = pid;
    _fps = 1;
    _captureQueue = dispatch_queue_create("wow-preview.thumbnail", DISPATCH_QUEUE_SERIAL);
    _panel = [[WPThumbPanel alloc] initWithContentRect:NSMakeRect(0, 0, 160, 90)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    _panel.releasedWhenClosed = NO;
    _panel.floatingPanel = YES;
    _panel.level = NSStatusWindowLevel;
    _panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    _panel.hidesOnDeactivate = NO;
    _panel.becomesKeyOnlyIfNeeded = YES;
    _panel.worksWhenModal = YES;
    _panel.opaque = YES;
    _panel.backgroundColor = NSColor.blackColor;
    _panel.hasShadow = NO;
    _panel.excludedFromWindowsMenu = YES;
    _panel.movableByWindowBackground = NO;
    _panel.animationBehavior = NSWindowAnimationBehaviorNone;

    CALayer *root = [CALayer layer];
    root.backgroundColor = NSColor.blackColor.CGColor;
    _image = [CALayer layer];
    _image.contentsGravity = kCAGravityResizeAspect;
    _image.backgroundColor = NSColor.blackColor.CGColor;
    [root addSublayer:_image];
    _label = [CATextLayer layer];
    _label.font = (__bridge CFTypeRef)[NSFont boldSystemFontOfSize:12];
    _label.fontSize = 12;
    _label.foregroundColor = NSColor.whiteColor.CGColor;
    _label.truncationMode = kCATruncationEnd;
    _label.wrapped = NO;
    _label.shadowColor = NSColor.blackColor.CGColor;
    _label.shadowOpacity = 1;
    _label.shadowRadius = 1.5;
    _label.shadowOffset = CGSizeMake(1, -1);
    _label.hidden = YES;
    [root addSublayer:_label];

    _view = [[WPThumbView alloc] initWithFrame:NSMakeRect(0, 0, 160, 90)];
    _view.owner = self;
    // Layer-hosting view: we own the layer tree.
    _view.layer = root;
    _view.wantsLayer = YES;
    _panel.contentView = _view;
    return self;
}

- (void)layoutLayers {
    NSSize size = _view.bounds.size;
    CGFloat scale = _panel.backingScaleFactor > 0 ? _panel.backingScaleFactor : 1;
    // Highlight width is in physical pixels like the rest of the interface.
    CGFloat border = _highlight && _active && _highlightWidth ? _highlightWidth / scale : 0;
    CGFloat labelHeight = 16;
    CALayer *root = _view.layer;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    root.borderWidth = border;
    root.borderColor = [NSColor colorWithSRGBRed:_highlightRgb[0] / 255.0
        green:_highlightRgb[1] / 255.0 blue:_highlightRgb[2] / 255.0 alpha:1].CGColor;
    _image.frame = CGRectInset(CGRectMake(0, 0, size.width, size.height), border, border);
    _label.hidden = !_showLabel;
    _label.contentsScale = scale;
    CGFloat top = root.geometryFlipped ? border + 2 : size.height - border - 2 - labelHeight;
    _label.frame = CGRectMake(border + 4, top, fmax(0, size.width - 2 * border - 8), labelHeight);
    [CATransaction commit];
}

- (void)apply:(const ThumbState *)state {
    if (_closed) return;
    _active = state->active;
    _highlight = state->highlight;
    _highlightWidth = state->highlight_width > 10 ? 10 : state->highlight_width;
    memcpy(_highlightRgb, state->highlight_rgb, sizeof _highlightRgb);
    _showLabel = state->show_label;
    _locked = state->locked;
    _fps = state->max_fps ? state->max_fps : 1;
    NSString *label = state->label ? [NSString stringWithUTF8String:state->label] : nil;
    if (![_label.string isEqual:label ?: @""]) _label.string = label ?: @"";
    CGFloat alpha = fmin(100, fmax(1, state->opacity)) / 100.0;
    // A non-opaque window lets the window server blend it with what is behind it.
    _panel.opaque = alpha >= 1;
    _panel.alphaValue = alpha;

    CGFloat scale, screenHeight;
    primaryScreen(&scale, &screenHeight);
    CGFloat width = fmax(1, state->width) / scale, height = fmax(1, state->height) / scale;
    NSRect frame = NSMakeRect(state->x / scale, screenHeight - state->y / scale - height, width, height);
    if (_mode != DragNone) {
        _pending = frame;
        _hasPending = YES;
    } else if (!NSEqualRects(_panel.frame, frame)) {
        [_panel setFrame:frame display:NO];
    }
    [self layoutLayers];
    if (!_shown) {
        _shown = YES;
        [_panel orderFrontRegardless];
    }
    [self syncStream];
}

// MARK: Capture

- (SCStreamConfiguration *)configuration {
    CGFloat scale = _panel.backingScaleFactor > 0 ? _panel.backingScaleFactor : 1;
    NSSize size = _panel.frame.size;
    _streamWidth = (size_t)fmax(2, round(size.width * scale));
    _streamHeight = (size_t)fmax(2, round(size.height * scale));
    _streamFps = _fps;
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    config.width = _streamWidth;
    config.height = _streamHeight;
    config.minimumFrameInterval = CMTimeMake(1, _streamFps);
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.showsCursor = NO;
    config.queueDepth = 3;
    config.scalesToFit = YES;
    config.preservesAspectRatio = YES;
    config.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
    return config;
}

- (void)syncStream {
    if (_closed || _starting) return;
    if (!_stream) {
        [self startStream];
        return;
    }
    CGFloat scale = _panel.backingScaleFactor > 0 ? _panel.backingScaleFactor : 1;
    NSSize size = _panel.frame.size;
    if ((size_t)fmax(2, round(size.width * scale)) != _streamWidth ||
        (size_t)fmax(2, round(size.height * scale)) != _streamHeight || _fps != _streamFps) {
        [_stream updateConfiguration:[self configuration] completionHandler:^(NSError *error) {}];
    }
}

- (void)startStream {
    _starting = YES;
    NSUInteger generation = ++_generation;
    uint32_t number = _number, pid = _pid;
    __weak WPThumb *weakSelf = self;
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:NO
        completionHandler:^(SCShareableContent *content, NSError *error) {
        SCWindow *match = nil;
        for (SCWindow *window in content.windows) {
            if (window.windowID == number && (uint32_t)window.owningApplication.processID == pid) {
                match = window;
                break;
            }
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            [weakSelf beginCapture:match generation:generation];
        });
    }];
}

- (void)beginCapture:(SCWindow *)window generation:(NSUInteger)generation {
    if (_closed || generation != _generation) return;
    if (!window) {
        // Unavailable window or no Screen Recording permission: stay black until the spec changes.
        _starting = NO;
        return;
    }
    SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
    SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:[self configuration]
        delegate:self];
    NSError *error = nil;
    if (![stream addStreamOutput:self type:SCStreamOutputTypeScreen
        sampleHandlerQueue:_captureQueue error:&error]) {
        _starting = NO;
        return;
    }
    _stream = stream;
    __weak WPThumb *weakSelf = self;
    [stream startCaptureWithCompletionHandler:^(NSError *startError) {
        dispatch_async(dispatch_get_main_queue(), ^{
            WPThumb *strongSelf = weakSelf;
            if (strongSelf) {
                [strongSelf captureStarted:stream error:startError];
            } else if (!startError) {
                [stream stopCaptureWithCompletionHandler:^(NSError *stopError) {}];
            }
        });
    }];
}

- (void)captureStarted:(SCStream *)stream error:(NSError *)error {
    if (stream != _stream) {
        // Stopped or replaced while starting; make sure it does not keep running.
        if (!error) [self retire:stream];
        return;
    }
    _starting = NO;
    if (error) {
        [stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:nil];
        _stream = nil;
        [self clearImage];
        return;
    }
    [self syncStream];
}

- (void)retire:(SCStream *)stream {
    [stream stopCaptureWithCompletionHandler:^(NSError *error) {
        // Hop back so the last references to the stream and this object drop on the main thread.
        dispatch_async(dispatch_get_main_queue(), ^{
            [stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:nil];
        });
    }];
}

- (void)stopStream {
    _generation++;
    _starting = NO;
    SCStream *stream = _stream;
    _stream = nil;
    if (stream) [self retire:stream];
}

- (void)clearImage {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _image.contents = nil;
    [CATransaction commit];
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sampleBuffer)) return;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (!attachments || CFArrayGetCount(attachments) < 1) return;
    NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0);
    NSNumber *status = info[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    CVImageBufferRef buffer = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!buffer) return;
    IOSurfaceRef surface = CVPixelBufferGetIOSurface(buffer);
    if (!surface) return;
    // The strong reference keeps the IOSurface alive until the layer retains it on the main queue.
    id contents = (__bridge id)surface;
    __weak WPThumb *weakSelf = self;
    dispatch_async(dispatch_get_main_queue(), ^{
        [weakSelf showSurface:contents from:stream];
    });
}

- (void)showSurface:(id)contents from:(SCStream *)stream {
    if (_closed || stream != _stream) return;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _image.contents = contents;
    [CATransaction commit];
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    __weak WPThumb *weakSelf = self;
    dispatch_async(dispatch_get_main_queue(), ^{
        [weakSelf streamStopped:stream];
    });
}

- (void)streamStopped:(SCStream *)stream {
    if (stream != _stream) return;
    [stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:nil];
    _stream = nil;
    _starting = NO;
    [self clearImage];
}

// MARK: Mouse

static void emitThumb(uint32_t kind, uint32_t number, uint32_t pid, int32_t a, int32_t b) {
    if (thumbCallback) thumbCallback(thumbContext, kind, number, pid, a, b);
}

- (DragMode)wantedMode {
    if (_locked || !_rightHeld) return DragNone;
    return _leftHeld ? DragResize : DragMove;
}

- (void)updateMode {
    DragMode mode = [self wantedMode];
    if (mode != _mode) {
        _mode = mode;
        _dragMouse = NSEvent.mouseLocation;
        _dragFrame = _panel.frame;
    }
    if (!_leftHeld && !_rightHeld) [self endDrag];
}

- (void)endDrag {
    _mode = DragNone;
    CGFloat scale, screenHeight;
    primaryScreen(&scale, &screenHeight);
    NSRect frame = _panel.frame;
    if (_moved) {
        emitThumb(ThumbMoved, _number, _pid, (int32_t)lround(frame.origin.x * scale),
            (int32_t)lround((screenHeight - NSMaxY(frame)) * scale));
    }
    if (_resized) {
        [self syncStream];
        emitThumb(ThumbResized, _number, _pid, (int32_t)lround(frame.size.width * scale),
            (int32_t)lround(frame.size.height * scale));
    }
    if (!_moved && !_resized && _hasPending && !NSEqualRects(_pending, frame)) {
        [_panel setFrame:_pending display:NO];
        [self layoutLayers];
        [self syncStream];
    }
    _moved = _resized = _hasPending = NO;
}

- (void)leftDown:(NSEvent *)event {
    _leftHeld = YES;
    if (_rightHeld) {
        [self updateMode];
        return;
    }
    bool control = (event.modifierFlags & NSEventModifierFlagControl) != 0;
    emitThumb(control ? ThumbMinimize : ThumbActivate, _number, _pid, 0, 0);
}

- (void)leftUp {
    _leftHeld = NO;
    [self updateMode];
}

- (void)rightDown {
    _rightHeld = YES;
    [self updateMode];
}

- (void)rightUp {
    _rightHeld = NO;
    // EVE-O leaves move/resize mode when the right button is released.
    _leftHeld = _leftHeld && (NSEvent.pressedMouseButtons & 1) != 0;
    [self updateMode];
    if (_leftHeld) [self endDrag];
}

- (void)dragged {
    if ([self wantedMode] != _mode) [self updateMode];
    if (_mode == DragNone) return;
    NSPoint mouse = NSEvent.mouseLocation;
    CGFloat dx = mouse.x - _dragMouse.x, dy = mouse.y - _dragMouse.y;
    if (_mode == DragMove) {
        if (dx == 0 && dy == 0 && !_moved) return;
        _moved = YES;
        [_panel setFrameOrigin:NSMakePoint(_dragFrame.origin.x + dx, _dragFrame.origin.y + dy)];
        return;
    }
    CGFloat scale, screenHeight;
    primaryScreen(&scale, &screenHeight);
    CGFloat width = fmin(fmax(_dragFrame.size.width + dx, thumbConfig.min_width / scale),
        thumbConfig.max_width / scale);
    CGFloat height = fmin(fmax(_dragFrame.size.height - dy, thumbConfig.min_height / scale),
        thumbConfig.max_height / scale);
    if (width == _panel.frame.size.width && height == _panel.frame.size.height) return;
    _resized = YES;
    // Keep the top-left corner fixed; Cocoa's origin is bottom-left. The image layer scales the
    // last frame immediately, and the stream is resized at most ten times a second.
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    [_panel setFrame:NSMakeRect(_dragFrame.origin.x, NSMaxY(_dragFrame) - height, width, height)
        display:YES];
    [self layoutLayers];
    [CATransaction commit];
    CFTimeInterval now = CACurrentMediaTime();
    if (now - _lastResizeCapture >= 0.1) {
        _lastResizeCapture = now;
        [self syncStream];
    }
}

- (void)close {
    if (_closed) return;
    [self stopStream];
    _closed = YES;
    _view.owner = nil;
    [self clearImage];
    [_panel orderOut:nil];
    [_panel close];
}
@end

void wp_thumbs_set_callback(void *context, ThumbCallback callback, const ThumbConfig *config) {
    ThumbConfig copy = config ? *config : thumbConfig;
    onMain(^{
        thumbContext = context;
        thumbCallback = callback;
        thumbConfig = copy;
    });
}

void *wp_thumb_create(uint32_t number, uint32_t pid) {
    __block void *handle = NULL;
    if (@available(macOS 14.0, *)) {
        onMain(^{
            @autoreleasepool {
                WPThumb *thumb = [[WPThumb alloc] initWithWindow:number pid:pid];
                handle = (__bridge_retained void *)thumb;
            }
        });
    }
    return handle;
}

void wp_thumb_update(void *handle, const ThumbState *state) {
    if (!handle || !state) return;
    if (@available(macOS 14.0, *)) {
        // Copy the label now: Rust frees it as soon as this call returns.
        ThumbState copy = *state;
        NSString *label = state->label ? [NSString stringWithUTF8String:state->label] : @"";
        onMain(^{
            @autoreleasepool {
                ThumbState local = copy;
                local.label = label.UTF8String;
                [(__bridge WPThumb *)handle apply:&local];
            }
        });
    }
}

void wp_thumb_destroy(void *handle) {
    if (!handle) return;
    if (@available(macOS 14.0, *)) {
        onMain(^{
            @autoreleasepool {
                WPThumb *thumb = (__bridge_transfer WPThumb *)handle;
                [thumb close];
            }
        });
    }
}

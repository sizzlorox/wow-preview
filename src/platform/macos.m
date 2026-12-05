#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stdbool.h>
#include <stdatomic.h>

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
        NSArray *axWindows = axAttribute(app, CFSTR(kAXWindowsAttribute));
        AXUIElementRef match = NULL;
        if ([axWindows isKindOfClass:NSArray.class]) {
            for (id object in axWindows) {
                AXUIElementRef window = (__bridge AXUIElementRef)object;
                if (CFGetTypeID(window) != AXUIElementGetTypeID() ||
                    ![axAttribute(window, CFSTR(kAXTitleAttribute)) isEqual:title]) continue;
                id position = axAttribute(window, CFSTR(kAXPositionAttribute));
                id size = axAttribute(window, CFSTR(kAXSizeAttribute));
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
            raised = activated && AXUIElementPerformAction(match, CFSTR(kAXRaiseAction)) == kAXErrorSuccess;
        }
        CFRelease(app);
        return raised ? 0 : 2;
    }
}

bool wp_capture_permission(bool request) {
    return request ? CGRequestScreenCaptureAccess() : CGPreflightScreenCaptureAccess();
}

bool wp_preview(uint32_t number, uint32_t pid, const char *title, uint8_t *rgba, size_t *width, size_t *height) {
    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            static atomic_bool busy;
            if (atomic_exchange(&busy, true)) return false;
            NSString *expectedTitle = [NSString stringWithUTF8String:title];
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block NSData *pixels = nil;
            __block size_t w = 0, h = 0;
            void (^finish)(void) = ^{
                atomic_store(&busy, false);
                dispatch_semaphore_signal(done);
            };
            [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
                SCWindow *match = nil;
                for (SCWindow *window in content.windows) {
                    if (window.windowID == number && (uint32_t)window.owningApplication.processID == pid &&
                        [window.title isEqualToString:expectedTitle]) {
                        match = window;
                        break;
                    }
                }
                if (error || !match || match.frame.size.width < 1 || match.frame.size.height < 1) {
                    finish();
                    return;
                }
                double scale = fmin(1.0, 512.0 / fmax(match.frame.size.width, match.frame.size.height));
                SCStreamConfiguration *config = [SCStreamConfiguration new];
                config.width = (size_t)fmax(1.0, floor(match.frame.size.width * scale));
                config.height = (size_t)fmax(1.0, floor(match.frame.size.height * scale));
                config.showsCursor = NO;
                SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:match];
                [SCScreenshotManager captureImageWithFilter:filter configuration:config
                    completionHandler:^(CGImageRef image, NSError *captureError) {
                    if (!image || captureError) { finish(); return; }
                    size_t iw = CGImageGetWidth(image), ih = CGImageGetHeight(image);
                    if (!iw || iw > 512 || !ih || ih > 512) { finish(); return; }
                    NSMutableData *data = [NSMutableData dataWithLength:iw * ih * 4];
                    CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
                    CGContextRef bitmap = CGBitmapContextCreate(data.mutableBytes, iw, ih, 8, iw * 4,
                        rgb, kCGImageAlphaNoneSkipLast | kCGBitmapByteOrder32Big);
                    CGColorSpaceRelease(rgb);
                    if (bitmap) {
                        CGContextDrawImage(bitmap, CGRectMake(0, 0, iw, ih), image);
                        CGContextRelease(bitmap);
                        uint8_t *bytes = data.mutableBytes;
                        for (size_t i = 3; i < data.length; i += 4) bytes[i] = 255;
                        pixels = data;
                        w = iw;
                        h = ih;
                    }
                    finish();
                }];
            }];
            // After timeout, callbacks only touch their retained storage, never Rust's buffer.
            if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) != 0 ||
                !pixels) return false;
            memcpy(rgba, pixels.bytes, pixels.length);
            *width = w;
            *height = h;
            return true;
        }
    }
    return false;
}

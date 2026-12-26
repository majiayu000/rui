// This process owns one click-through panel. Only its own window number is queried.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#include <stdatomic.h>

#define FRAMES 140
static NSPanel *panel;
static unsigned current;
static double acquire[FRAMES], acquired[FRAMES];
static _Atomic(double) presented[FRAMES], drawn[FRAMES];
static _Atomic(unsigned) callbacks[FRAMES];

// wgpu asks the layer for a drawable. Keep its frame tag across the async callback.
@interface GridLayer : CAMetalLayer @end
@implementation GridLayer
- (id<CAMetalDrawable>)nextDrawable {
    unsigned tag = current;
    acquire[tag] = CACurrentMediaTime();
    id<CAMetalDrawable> drawable = [super nextDrawable];
    acquired[tag] = CACurrentMediaTime();
    [drawable addPresentedHandler:^(id<MTLDrawable> item) {
        atomic_store(&presented[tag], item.presentedTime);
        atomic_fetch_add(&callbacks[tag], 1);
    }];
    return drawable;
}
@end
static GridLayer *layer;

double probe_now(void) { return CACurrentMediaTime(); }
void probe_tag(unsigned i) {
    assert(i < FRAMES);
    current = i;
}
unsigned probe_frame(void) { return current; }
void probe_drawn(unsigned i) { atomic_store(&drawn[i], CACurrentMediaTime()); }
double probe_draw_time(unsigned i) { return atomic_load(&drawn[i]); }
double probe_acquire(unsigned i) { return acquire[i]; }
double probe_acquired(unsigned i) { return acquired[i]; }
unsigned probe_count(unsigned i) { return atomic_load(&callbacks[i]); }
double probe_presented(unsigned i) { return atomic_load(&presented[i]); }

static bool display_ready(void) {
    CGDirectDisplayID display = CGMainDisplayID();
    NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
    return CGDisplayIsActive(display) && !CGDisplayIsAsleep(display)
        && session && ![session[@"CGSSessionScreenIsLocked"] boolValue];
}

bool probe_visible(void) {
    return panel.visible && (panel.occlusionState & NSWindowOcclusionStateVisible)
        && panel.screen && !panel.isKeyWindow && !NSApp.active;
}

void probe_pump(void) {
    NSEvent *event;
    while ((event = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:NSDate.distantPast
                                          inMode:NSDefaultRunLoopMode dequeue:YES])) {
        [NSApp sendEvent:event];
    }
    [NSApp updateWindows];
    [CATransaction flush];
}

bool probe_verify(void) {
    CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow,
                                                 (CGWindowID)panel.windowNumber);
    NSArray *windows = CFBridgingRelease(list);
    BOOL onScreen = [windows.firstObject[(__bridge NSString *)kCGWindowIsOnscreen] boolValue];
    fprintf(stderr, "window=%ld on_screen=%d visible=%d occlusion=%lu key=%d active=%d "
                    "window_pt=%.0fx%.0f drawable_px=%.0fx%.0f drawable_count=%lu synced=%d max_hz=%ld\n",
            (long)panel.windowNumber, onScreen, panel.visible, (unsigned long)panel.occlusionState,
            panel.keyWindow, NSApp.active, panel.frame.size.width, panel.frame.size.height,
            layer.drawableSize.width, layer.drawableSize.height, (unsigned long)layer.maximumDrawableCount,
            layer.displaySyncEnabled, (long)panel.screen.maximumFramesPerSecond);
    return onScreen && probe_visible() && display_ready();
}

void probe_close(void) {
    [panel orderOut:nil];
    [panel close];
    panel = nil;
    layer = nil;
    probe_pump();
}

void *probe_open(void) {
    if (!display_ready()) return NULL;
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    [NSApp finishLaunching];
    NSScreen *screen = NSScreen.mainScreen;
    if (!screen) return NULL;
    NSRect area = screen.visibleFrame;
    NSRect frame = NSMakeRect(NSMaxX(area) - 300, NSMinY(area) + 12, 288, 180);
    panel = [[NSPanel alloc] initWithContentRect:frame
             styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
             backing:NSBackingStoreBuffered defer:NO screen:screen];
    panel.releasedWhenClosed = NO;
    panel.hidesOnDeactivate = NO;
    panel.ignoresMouseEvents = YES;
    panel.hasShadow = NO;
    panel.animationBehavior = NSWindowAnimationBehaviorNone;
    panel.title = @"RUI cached grid presentation probe";
    NSView *view = panel.contentView;
    view.wantsLayer = YES;
    layer = [GridLayer layer];
    layer.frame = view.bounds;
    // Keep the full 2880 x 1800 render target inside a small panel.
    layer.contentsScale = 10;
    layer.drawableSize = CGSizeMake(2880, 1800);
    [view.layer addSublayer:layer];
    [panel orderFrontRegardless];
    double end = CACurrentMediaTime() + 1.5;
    do {
        probe_pump();
        [NSThread sleepForTimeInterval:0.005];
    } while (!probe_visible() && CACurrentMediaTime() < end);
    if (!probe_verify()) {
        probe_close();
        return NULL;
    }
    return (__bridge void *)layer;
}

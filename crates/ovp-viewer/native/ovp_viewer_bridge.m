#import "ovp_viewer_bridge.h"
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#include <stdlib.h>

@interface OvpMetalHostView : NSView
@property (nonatomic, strong) CAMetalLayer *metalLayer;
@end

@implementation OvpMetalHostView
- (instancetype)initWithFrame:(NSRect)frameRect {
    self = [super initWithFrame:frameRect];
    if (self) {
        self.wantsLayer = YES;
        CAMetalLayer *ml = [CAMetalLayer layer];
        ml.device = MTLCreateSystemDefaultDevice();
        ml.pixelFormat = MTLPixelFormatBGRA8Unorm;
        ml.framebufferOnly = NO; // allow compute shaders to write drawable directly
        ml.displaySyncEnabled = YES;
        ml.allowsNextDrawableTimeout = YES;
        ml.opaque = YES;
        self.layer = ml;
        self.metalLayer = ml;
    }
    return self;
}
- (CALayer *)makeBackingLayer {
    return self.metalLayer ?: [CAMetalLayer layer];
}
- (BOOL)wantsUpdateLayer {
    return YES;
}
@end

struct OvpNativeViewer {
    OvpHostMode mode;
    __weak NSWindow *parent_window;
    NSWindow *detached_window;
    OvpMetalHostView *metal_view;
    CAMetalLayer *offscreen_layer;
};

static void run_on_main(dispatch_block_t block) {
    if ([NSThread isMainThread]) {
        block();
    } else {
        dispatch_sync(dispatch_get_main_queue(), block);
    }
}

static void make_webview_transparent(NSView *root) {
    if (!root) return;
    NSString *cls = NSStringFromClass([root class]);
    if ([cls containsString:@"WebView"]) {
        @try {
            [root setValue:@NO forKey:@"drawsBackground"];
        } @catch (NSException *ex) {
            (void)ex;
        }
        if (root.layer) {
            root.layer.opaque = NO;
            root.layer.backgroundColor = [NSColor clearColor].CGColor;
        }
    }
    for (NSView *sub in root.subviews) {
        make_webview_transparent(sub);
    }
}

static NSRect css_to_appkit(NSView *container, double x, double y, double w, double h) {
    CGFloat ch = container ? container.bounds.size.height : h;
    CGFloat flipped_y = ch - (CGFloat)(y + h);
    if (flipped_y < 0) flipped_y = 0;
    return NSMakeRect((CGFloat)x, flipped_y, MAX(1.0, (CGFloat)w), MAX(1.0, (CGFloat)h));
}

OvpNativeViewer *ovp_viewer_attach(
    void *ns_window,
    int mode,
    double css_x,
    double css_y,
    double css_w,
    double css_h,
    double scale
) {
    OvpNativeViewer *v = (OvpNativeViewer *)calloc(1, sizeof(OvpNativeViewer));
    v->mode = (OvpHostMode)mode;
    CGFloat eff_scale = scale > 0.0 ? (CGFloat)scale : 2.0;
    if (v->mode == OVP_HOST_OFFSCREEN_LAYER) {
        CAMetalLayer *ml = [CAMetalLayer layer];
        ml.device = MTLCreateSystemDefaultDevice();
        ml.pixelFormat = MTLPixelFormatBGRA8Unorm;
        ml.framebufferOnly = NO;
        ml.displaySyncEnabled = NO;
        ml.allowsNextDrawableTimeout = YES;
        ml.contentsScale = eff_scale;
        ml.drawableSize = CGSizeMake(MAX(16.0, css_w) * eff_scale, MAX(16.0, css_h) * eff_scale);
        v->offscreen_layer = ml;
        return v;
    }
    run_on_main(^{
        if (v->mode == OVP_HOST_DETACHED || ns_window == NULL) {
            [NSApplication sharedApplication];
            NSRect r = NSMakeRect(120, 120, MAX(320.0, css_w), MAX(180.0, css_h));
            NSWindow *win = [[NSWindow alloc]
                initWithContentRect:r
                          styleMask:(NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable)
                            backing:NSBackingStoreBuffered
                              defer:NO];
            win.title = @"OVP Native Program Monitor (Metal)";
            win.backgroundColor = [NSColor blackColor];
            OvpMetalHostView *mv = [[OvpMetalHostView alloc] initWithFrame:win.contentView.bounds];
            mv.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            mv.metalLayer.contentsScale = eff_scale;
            mv.metalLayer.drawableSize = CGSizeMake(r.size.width * eff_scale, r.size.height * eff_scale);
            [win.contentView addSubview:mv];
            [win makeKeyAndOrderFront:nil];
            v->detached_window = win;
            v->metal_view = mv;
        } else {
            NSWindow *win = (__bridge NSWindow *)ns_window;
            v->parent_window = win;
            NSView *content = win.contentView;
            content.wantsLayer = YES;
            NSRect frame = css_to_appkit(content, css_x, css_y, css_w, css_h);
            OvpMetalHostView *mv = [[OvpMetalHostView alloc] initWithFrame:frame];
            mv.metalLayer.contentsScale = eff_scale;
            mv.metalLayer.drawableSize = CGSizeMake(frame.size.width * eff_scale, frame.size.height * eff_scale);
            if (v->mode == OVP_HOST_UNDERLAY) {
                // Mount behind transparent WKWebView so React menus/modals never clip behind video!
                win.opaque = NO;
                win.backgroundColor = [NSColor colorWithRed:0.063 green:0.071 blue:0.086 alpha:1.0];
                make_webview_transparent(content);
                NSView *first = content.subviews.firstObject;
                if (first) {
                    [content addSubview:mv positioned:NSWindowBelow relativeTo:first];
                } else {
                    [content addSubview:mv];
                }
            } else {
                [content addSubview:mv positioned:NSWindowAbove relativeTo:nil];
            }
            v->metal_view = mv;
        }
    });
    return v;
}

void ovp_viewer_set_rect(
    OvpNativeViewer *v,
    double css_x,
    double css_y,
    double css_w,
    double css_h,
    double scale,
    int visible
) {
    if (!v) return;
    CGFloat eff_scale = scale > 0.0 ? (CGFloat)scale : 2.0;
    if (v->mode == OVP_HOST_OFFSCREEN_LAYER && v->offscreen_layer) {
        v->offscreen_layer.contentsScale = eff_scale;
        v->offscreen_layer.drawableSize = CGSizeMake(MAX(16.0, css_w) * eff_scale, MAX(16.0, css_h) * eff_scale);
        return;
    }
    run_on_main(^{
        if (!v->metal_view) return;
        v->metal_view.hidden = (visible == 0);
        if (v->mode != OVP_HOST_DETACHED && v->parent_window) {
            NSRect frame = css_to_appkit(v->parent_window.contentView, css_x, css_y, css_w, css_h);
            v->metal_view.frame = frame;
            v->metal_view.metalLayer.contentsScale = eff_scale;
            v->metal_view.metalLayer.drawableSize = CGSizeMake(frame.size.width * eff_scale, frame.size.height * eff_scale);
        }
    });
}

void *ovp_viewer_metal_layer(OvpNativeViewer *v) {
    if (!v) return NULL;
    if (v->offscreen_layer) return (__bridge void *)v->offscreen_layer;
    if (!v->metal_view) return NULL;
    return (__bridge void *)v->metal_view.metalLayer;
}

void ovp_viewer_destroy(OvpNativeViewer *v) {
    if (!v) return;
    if (v->mode == OVP_HOST_OFFSCREEN_LAYER) {
        v->offscreen_layer = nil;
        v->parent_window = nil;
        free(v);
        return;
    }
    run_on_main(^{
        [v->metal_view removeFromSuperview];
        if (v->detached_window) {
            [v->detached_window close];
            v->detached_window = nil;
        }
        v->metal_view = nil;
        v->parent_window = nil;
        v->offscreen_layer = nil;
    });
    free(v);
}

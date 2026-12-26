#ifndef OVP_VIEWER_BRIDGE_H
#define OVP_VIEWER_BRIDGE_H

#include <stdint.h>

typedef struct OvpNativeViewer OvpNativeViewer;

typedef enum {
    OVP_HOST_UNDERLAY       = 0, // CAMetalLayer behind transparent WKWebView (zero React popover clipping)
    OVP_HOST_FRONT_CHILD    = 1, // Child NSView above WKWebView
    OVP_HOST_DETACHED       = 2, // Separate native NSWindow monitor fallback
    OVP_HOST_OFFSCREEN_LAYER = 3 // Direct CAMetalLayer without NSWindow (for headless GPU bench & CI)
} OvpHostMode;

OvpNativeViewer *ovp_viewer_attach(
    void *ns_window,
    int mode,
    double css_x,
    double css_y,
    double css_w,
    double css_h,
    double scale
);

void ovp_viewer_set_rect(
    OvpNativeViewer *viewer,
    double css_x,
    double css_y,
    double css_w,
    double css_h,
    double scale,
    int visible
);

void *ovp_viewer_metal_layer(OvpNativeViewer *viewer);
void ovp_viewer_destroy(OvpNativeViewer *viewer);

#endif

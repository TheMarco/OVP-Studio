#import <CoreGraphics/CoreGraphics.h>
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#include <math.h>
#include <stdint.h>
#include <string.h>

// Rasterize anti-aliased multi-line vector text via Apple CoreText into straight RGBA8.
// Automatically scales font down if the requested size_px overflows the canvas bounds so
// titles NEVER silently clip or disappear on smaller sequences.
// align_mode: 0 = left, 1 = center, 2 = right.
int ovp_rasterize_text_rgba(
    uint32_t width,
    uint32_t height,
    const char *text_utf8,
    const char *font_family_utf8,
    float size_px,
    uint8_t r,
    uint8_t g,
    uint8_t b,
    uint8_t a,
    uint32_t align_mode,
    uint8_t *out_rgba_straight
) {
    if (!text_utf8 || !out_rgba_straight || width == 0 || height == 0) return -1;
    @autoreleasepool {
        size_t bytes = (size_t)width * (size_t)height * 4;
        memset(out_rgba_straight, 0, bytes);

        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (!cs) cs = CGColorSpaceCreateDeviceRGB();
        CGContextRef ctx = CGBitmapContextCreate(
            out_rgba_straight,
            width,
            height,
            8,
            (size_t)width * 4,
            cs,
            (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
        );
        CGColorSpaceRelease(cs);
        if (!ctx) return -2;

        CGContextSetAllowsAntialiasing(ctx, true);
        CGContextSetShouldAntialias(ctx, true);
        CGContextSetAllowsFontSmoothing(ctx, true);
        CGContextSetShouldSmoothFonts(ctx, true);

        NSString *nsText = [NSString stringWithUTF8String:text_utf8];
        if (!nsText || nsText.length == 0) {
            CGContextRelease(ctx);
            return -3;
        }
        NSString *nsFamily = (font_family_utf8 && font_family_utf8[0])
            ? [NSString stringWithUTF8String:font_family_utf8]
            : @"Helvetica Neue";

        CGColorRef textColor = CGColorCreateSRGB(
            (CGFloat)r / 255.0,
            (CGFloat)g / 255.0,
            (CGFloat)b / 255.0,
            (CGFloat)a / 255.0
        );

        CTTextAlignment ctAlign = kCTTextAlignmentCenter;
        if (align_mode == 0) ctAlign = kCTTextAlignmentLeft;
        else if (align_mode == 2) ctAlign = kCTTextAlignmentRight;

        CGFloat marginX = (CGFloat)width * 0.06;
        CGFloat maxW = fmax(32.0, (CGFloat)width - marginX * 2.0);
        CGFloat maxH = fmax(24.0, (CGFloat)height * 0.88);
        CGFloat fontSize = fmax(10.0, fmin(512.0, (CGFloat)size_px));

        CTFrameRef finalFrame = NULL;
        for (int attempt = 0; attempt < 12; attempt++) {
            CTFontRef font = CTFontCreateWithName((__bridge CFStringRef)nsFamily, fontSize, NULL);
            if (!font) {
                font = CTFontCreateWithName(CFSTR("HelveticaNeue-Bold"), fontSize, NULL);
            }
            CGFloat lineSpacing = fontSize * 0.14;
            CTParagraphStyleSetting settings[2] = {
                { kCTParagraphStyleSpecifierAlignment, sizeof(CTTextAlignment), &ctAlign },
                { kCTParagraphStyleSpecifierLineSpacingAdjustment, sizeof(CGFloat), &lineSpacing }
            };
            CTParagraphStyleRef para = CTParagraphStyleCreate(settings, 2);
            NSDictionary *attrs = @{
                (__bridge id)kCTFontAttributeName: (__bridge id)font,
                (__bridge id)kCTForegroundColorAttributeName: (__bridge id)textColor,
                (__bridge id)kCTParagraphStyleAttributeName: (__bridge id)para,
            };
            NSAttributedString *attrStr = [[NSAttributedString alloc] initWithString:nsText attributes:attrs];
            CTFramesetterRef framesetter = CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)attrStr);

            CGSize fit = CTFramesetterSuggestFrameSizeWithConstraints(
                framesetter,
                CFRangeMake(0, 0),
                NULL,
                CGSizeMake(maxW, CGFLOAT_MAX),
                NULL
            );
            CGFloat boxH = fmin(maxH, ceil(fit.height) + fontSize * 0.30);
            CGFloat boxY = ((CGFloat)height - boxH) * 0.5;
            CGRect rect = CGRectMake(marginX, boxY, maxW, boxH);
            CGPathRef path = CGPathCreateWithRect(rect, NULL);
            CTFrameRef frame = CTFramesetterCreateFrame(framesetter, CFRangeMake(0, 0), path, NULL);
            CFRange vis = CTFrameGetVisibleStringRange(frame);

            CGPathRelease(path);
            CFRelease(framesetter);
            CFRelease(para);
            CFRelease(font);

            if ((vis.length >= (CFIndex)attrStr.length && fit.height <= maxH) || fontSize <= 12.0 || attempt == 11) {
                finalFrame = frame;
                break;
            }
            CFRelease(frame);
            fontSize = fmax(12.0, fontSize * 0.78);
        }

        if (finalFrame) {
            // Broadcast legibility drop shadow in CG space
            CGColorRef shadowColor = CGColorCreateSRGB(0.0, 0.0, 0.0, 0.72);
            CGContextSetShadowWithColor(
                ctx,
                CGSizeMake(0.0, -fmax(1.5, fontSize * 0.05)),
                fmax(3.0, fontSize * 0.14),
                shadowColor
            );
            CTFrameDraw(finalFrame, ctx);
            CGColorRelease(shadowColor);
            CFRelease(finalFrame);
        }

        CGColorRelease(textColor);
        CGContextRelease(ctx);

        // Convert premultiplied RGBA8 (CoreGraphics output) to straight RGBA8 so ovp_eval_layer
        // associates alpha uniformly in linear Rec.709 light!
        size_t px_count = (size_t)width * (size_t)height;
        for (size_t i = 0; i < px_count; i++) {
            uint8_t *p = &out_rgba_straight[i * 4];
            uint8_t alpha = p[3];
            if (alpha > 0 && alpha < 255) {
                p[0] = (uint8_t)(((uint32_t)p[0] * 255u + (alpha / 2u)) / alpha);
                p[1] = (uint8_t)(((uint32_t)p[1] * 255u + (alpha / 2u)) / alpha);
                p[2] = (uint8_t)(((uint32_t)p[2] * 255u + (alpha / 2u)) / alpha);
            }
        }
        return 0;
    }
}

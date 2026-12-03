#include "macos_lock_controls.h"
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

// Work in a small, fixed corner bitmap at the scale of a 600-pixel editor.
// Keep the original aspect ratio when sampling fractional guest pixels.
enum { width = 270, height = 152 };
typedef struct { uint8_t r, g, b, pad; } Pixel;
typedef struct { int8_t x, y; } Sample;
typedef struct {
    uint8_t luminance[height][width];
    uint8_t contrast[height][width];
    uint8_t stroke[height][width];
} Corner;

// Sample the interior and exterior of each outline as well as its strokes.
// Coordinates are relative to the center of the 32-pixel reference glyph.
static const Sample powerRing[] = {
    {-8, -11}, {8, -11}, {-13, -6}, {13, -6}, {-14, 1}, {14, 1},
    {-12, 8}, {12, 8}, {-7, 13}, {7, 13}, {0, 15}
};
static const Sample powerStem[] = {{0, -14}, {0, -10}, {0, -5}};
static const Sample powerClear[] = {
    {-4, -14}, {4, -14}, {-7, -4}, {7, -4}, {0, 2}, {-6, 7}, {6, 7}, {0, 10},
    {-15, -12}, {15, -12}
};
static const Sample personHeadArms[] = {
    {-2, -15}, {2, -15}, {-4, -11}, {4, -11}, {0, -7},
    {-12, -10}, {12, -10}, {-13, -7}, {13, -7}, {-8, -5}, {8, -5}
};
static const Sample personBodyLegs[] = {
    {-5, -2}, {5, -2}, {-5, 2}, {5, 2}, {-6, 7}, {6, 7},
    {0, 5}, {-3, 10}, {3, 10}, {-6, 14}, {6, 14}
};
static const Sample personClear[] = {
    {0, -11}, {-8, -14}, {8, -14}, {-10, 0}, {10, 0}, {0, -1}, {0, 2}, {0, 12},
    {-12, 11}, {12, 11}
};

#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

static unsigned hits(const Corner *corner, int x, int y, double scale, const Sample *points,
                     unsigned count, bool checkInk) {
    unsigned matched = 0;
    for (unsigned i = 0; i < count; i++) {
        int xx = x + (int)lround(points[i].x * scale);
        int yy = y + (int)lround(points[i].y * scale);
        if (xx < 0 || yy < 0 || xx >= width || yy >= height) continue;
        matched += checkInk ? corner->stroke[yy][xx] != 0 : corner->contrast[yy][xx] < 38;
    }
    return matched;
}

// Normalize the glyph outline to 32 pixels high and sample the distance d
// to the nearest stroke centerline every two pixels. Each digit is
// round(8 * exp(-0.5 * (d / 1.45)^2)), with rows ordered top to bottom.
// The accessibility outline uses a circular head and a symmetric body.
// The power outline combines an open circular arc with a vertical stem.
static const char personReference[][18] = {
    "00000036763000000",
    "00110277677201100",
    "02552383138325520",
    "16888583138588861",
    "16625887678852661",
    "15874256765247851",
    "01368721112786310",
    "00014851015841000",
    "00001661016610000",
    "00001661116610000",
    "00002852625820000",
    "00015835853851000",
    "00027627672672000",
    "00048348384384000",
    "00167276167276100",
    "00048784048784000",
    "00026641014662000",
};

static const char powerReference[][18] = {
    "00000002620000000",
    "00001003830010000",
    "00136303830363100",
    "00377303830377300",
    "02772003830027720",
    "15830003830003851",
    "27510003830001572",
    "38300003830000383",
    "48200001310000284",
    "48200000000000284",
    "38300000000000383",
    "27510000000001572",
    "15830000000003851",
    "02772000000027720",
    "00377421112477300",
    "00136876567863100",
    "00001467776410000",
};

typedef struct {
    int light, lightSquared;
    int weight, weightSquared;
    int product;
} PatchSums;

// Pearson correlation checks the whole silhouette, including clear space.
// A few bright dots on wallpaper cannot independently stand in for strokes.
static bool correlated(PatchSums sums, double count, double minimum) {
    double covariance = count * sums.product - (double)sums.weight * sums.light;
    double lightVariance = count * sums.lightSquared - (double)sums.light * sums.light;
    double shapeVariance = count * sums.weightSquared - (double)sums.weight * sums.weight;
    return covariance > 0 && covariance * covariance >= minimum * minimum * lightVariance * shapeVariance;
}

static bool resembles(const Corner *corner, int x, int y, double scale, const char reference[][18], bool isPower) {
    int offset[17];
    for (int i = 0; i < 17; i++) offset[i] = (int)lround((2 * i - 16) * scale);
    if (x + offset[0] < 0 || y + offset[0] < 0 || x + offset[16] >= width || y + offset[16] >= height)
        return false;
    PatchSums sums = {0};
    for (int j = 0; j < 17; j++) {
        for (int i = 0; i < 17; i++) {
            int value = corner->luminance[y + offset[j]][x + offset[i]];
            int weight = reference[j][i] - '0';
            sums.light += value;
            sums.lightSquared += value * value;
            sums.weight += weight;
            sums.weightSquared += weight * weight;
            sums.product += value * weight;
        }
        // The break and stem distinguish a power button from a circle.
        if (isPower && j == 6 && !correlated(sums, 7 * 17, .45)) return false;
    }
    return correlated(sums, 17 * 17, isPower ? .52 : .45);
}

static bool powerGap(const Corner *corner, int x, int y, double scale) {
    // At each side of the stem there must be a dark break in the upper
    // ring. Compare whole columns so a translated closed circle cannot
    // mimic the break by shifting its top by one or two pixels.
    int first = x - (int)lround(12 * scale), last = x + (int)lround(12 * scale);
    int top = y - (int)lround(20 * scale), bottom = y - (int)lround(7 * scale);
    if (first < 1 || last >= width - 1 || top < 1 || bottom >= height - 1) return false;
    int stem = 0, leftArc = 0, rightArc = 0, leftGap = 255, rightGap = 255, background = 0;
    for (int xx = first; xx <= last; xx++) {
        double dx = (xx - x) / scale;
        int peak = 0;
        for (int yy = top; yy <= bottom; yy++) {
            // Average a three by three patch so a speckled background does
            // not close the gap between the stem and the upper ring.
            int light = 0;
            for (int row = yy - 1; row <= yy + 1; row++)
                for (int col = xx - 1; col <= xx + 1; col++) light += corner->luminance[row][col];
            peak = (int)fmax(peak, (light + 4) / 9);
        }
        background += corner->luminance[top][xx];
        if (fabs(dx) <= 2.0) stem = (int)fmax(stem, peak);
        if (dx < -7.5) leftArc = (int)fmax(leftArc, peak);
        if (dx > 7.5) rightArc = (int)fmax(rightArc, peak);
        if (dx >= -7.5 && dx <= -2.0) leftGap = (int)fmin(leftGap, peak);
        if (dx <= 7.5 && dx >= 2.0) rightGap = (int)fmin(rightGap, peak);
    }
    background /= last - first + 1;
    return fmax(leftGap, rightGap) + 6 <= stem &&
           leftGap - background < .62 * (leftArc - background) &&
           rightGap - background < .62 * (rightArc - background);
}

static bool power(const Corner *corner, int x, int y, double scale) {
    // All three stem samples are essential: a complete circle, or an open
    // ring without the independent central stroke, must not establish power.
    return hits(corner, x, y, scale, powerStem, COUNT(powerStem), true) == COUNT(powerStem) &&
           hits(corner, x, y, scale, powerRing, COUNT(powerRing), true) >= COUNT(powerRing) - 1 &&
           hits(corner, x, y, scale, powerClear, COUNT(powerClear), false) >= COUNT(powerClear) - 1 &&
           resembles(corner, x, y, scale, powerReference, true) &&
           powerGap(corner, x, y, scale);
}

static bool person(const Corner *corner, int x, int y, double scale) {
    return hits(corner, x, y, scale, personHeadArms, COUNT(personHeadArms), true) >= COUNT(personHeadArms) - 1 &&
           hits(corner, x, y, scale, personBodyLegs, COUNT(personBodyLegs), true) >= COUNT(personBodyLegs) - 1 &&
           hits(corner, x, y, scale, personClear, COUNT(personClear), false) >= COUNT(personClear) - 1 &&
           resembles(corner, x, y, scale, personReference, false);
}

static WaalLockControls findControls(Corner *corner, const Pixel *pixels, double editorWidthPixels, CGRect *languageSlot) {
    uint8_t (*luminance)[width] = corner->luminance;
    for (int y = 0; y < height; y++) {
        for (int x = 0; x < width; x++) {
            Pixel p = pixels[y * width + x];
            luminance[y][x] = (uint8_t)fmin(p.r, fmin(p.g, p.b));
        }
    }
    // Compare the bright strokes to nearby pixels. This also handles light
    // wallpaper, and narrow strokes dimmed by remote-session scaling. Keep
    // a two-pixel tolerance in the normalized bitmap for positive samples.
    for (int y = 4; y < height - 4; y++) {
        for (int x = 4; x < width - 4; x++) {
            int light = luminance[y][x];
            int background = fmin(fmin(luminance[y][x - 4], luminance[y][x + 4]),
                                  fmin(luminance[y - 4][x], luminance[y + 4][x]));
            int contrast = light - background;
            corner->contrast[y][x] = (uint8_t)fmax(0, contrast);
            if (light < 68 || contrast < 24) continue;
            for (int yy = y - 2; yy <= y + 2; yy++)
                for (int xx = x - 2; xx <= x + 2; xx++) corner->stroke[yy][xx] = 1;
        }
    }
    // Both glyphs share the same scale and baseline. The horizontal gap is
    // about three glyph heights; the right and bottom margins vary with DPI.
    // Below ten native pixels per glyph, a coarse normalized grid can step
    // over the only matching alignment of two resampled strokes.
    int step = editorWidthPixels * 32.0 / 600.0 < 10.0 ? 1 : 2;
    int smallestSizeError = 32;
    for (int size = 25; size <= 39; size += step) {
        double scale = size / 32.0;
        for (int y = height - 119; y <= height - 35; y += step) {
            for (int x = width - 114; x <= width - 34; x += step) {
                // Windows can place Accessibility in the final slot, with the
                // keyboard language one button to its left. Read the label
                // separately; the accessibility glyph alone is insufficient.
                // Several sizes can match the same resampled outline; the
                // one nearest the expected guest DPI best predicts the slot.
                if (abs(size - 32) < smallestSizeError && person(corner, x, y, scale)) {
                    smallestSizeError = abs(size - 32);
                    *languageSlot = CGRectMake(x - 4.3 * size, y - .65 * size,
                                               2.5 * size, 1.3 * size);
                }
                if (!power(corner, x, y, scale)) continue;
                int left = (int)lround(x - 3.35 * size), right = (int)lround(x - 2.7 * size);
                for (int px = left; px <= right; px++)
                    for (int py = y - 3; py <= y + 3; py++)
                        if (person(corner, px, py, scale)) return WaalAccessibilityAndPower;
            }
        }
    }
    return CGRectIsNull(*languageSlot) ? WaalNoLockControls : WaalLanguageAndAccessibility;
}

WaalLockControls waal_find_lock_controls(CGImageRef image, double editorWidthPixels, CGRect *languageSlot) {
    if (!languageSlot) return WaalNoLockControls;
    *languageSlot = CGRectNull;
    if (!image || !isfinite(editorWidthPixels) || editorWidthPixels < 90) return WaalNoLockControls;
    size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
    if (editorWidthPixels > w) return WaalNoLockControls;
    double scale = editorWidthPixels / 600.0;
    size_t cw = (size_t)ceil(width * scale), ch = (size_t)ceil(height * scale);
    if (cw > w || ch > h) return WaalNoLockControls;
    CGImageRef crop = CGImageCreateWithImageInRect(image, CGRectMake(w - cw, h - ch, cw, ch));
    if (!crop) return WaalNoLockControls;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = space ? CGBitmapContextCreate(NULL, width, height, 8, width * sizeof(Pixel),
                        space, kCGImageAlphaNoneSkipLast | kCGBitmapByteOrder32Big) : NULL;
    if (space) CGColorSpaceRelease(space);
    WaalLockControls result = WaalNoLockControls;
    if (ctx) {
        CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
        CGContextDrawImage(ctx, CGRectMake(0, 0, width, height), crop);
        const Pixel *pixels = CGBitmapContextGetData(ctx);
        Corner *corner = pixels ? calloc(1, sizeof(Corner)) : NULL;
        if (corner) {
            CGRect slot = CGRectNull;
            result = findControls(corner, pixels, editorWidthPixels, &slot);
            if (result == WaalLanguageAndAccessibility) {
                double sx = (double)cw / width, sy = (double)ch / height;
                *languageSlot = CGRectMake(w - cw + slot.origin.x * sx, h - ch + slot.origin.y * sy,
                                           slot.size.width * sx, slot.size.height * sy);
            }
            free(corner);
        }
        CGContextRelease(ctx);
    }
    CGImageRelease(crop);
    return result;
}

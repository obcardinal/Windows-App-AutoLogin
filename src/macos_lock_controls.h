#ifndef WAAL_MACOS_LOCK_CONTROLS_H
#define WAAL_MACOS_LOCK_CONTROLS_H

#include <CoreGraphics/CoreGraphics.h>

typedef enum {
    WaalNoLockControls,
    WaalAccessibilityAndPower,
    WaalLanguageAndAccessibility,
} WaalLockControls;

// For WaalLanguageAndAccessibility the caller must verify the language label
// in languageSlot. Its coordinates are guest pixels measured from the top left.
WaalLockControls waal_find_lock_controls(CGImageRef image, double editorWidthPixels, CGRect *languageSlot);

#endif

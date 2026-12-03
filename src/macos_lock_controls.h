#ifndef WAAL_MACOS_LOCK_CONTROLS_H
#define WAAL_MACOS_LOCK_CONTROLS_H

#include <CoreGraphics/CoreGraphics.h>
#include <stdbool.h>

// Check both Windows sign-in controls in the guest viewport. Scale their
// search area using the password editor's width in guest pixels.
bool waal_has_lock_controls(CGImageRef image, double editorWidthPixels);

#endif

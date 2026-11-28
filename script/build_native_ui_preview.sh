#!/usr/bin/env bash
# Build the isolated AppKit duplicate without changing the installed app or launching either copy.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$repo/script/macos_bundle.sh"
source "$repo/script/macos_sparkle.sh"

name="$(waal_macos_bundle_name "$repo")"
binary=windows-app-autologin
identifier=obcardinal.windows-app-autologin
out="$repo/dist/preview"
bundle="$out/$name.app"
version="$(waal_cargo_version "$repo")"
build="$(waal_build_version "$version")"
identity="$(waal_development_codesign_identity)" || {
  echo "Set WAAL_DEVELOPMENT_CODESIGN_IDENTITY to a local Developer ID Application signing identity." >&2
  exit 1
}
if [[ "$identity" == "-" ]]; then
  echo "The preview uses a stable Developer ID Application signature." >&2
  exit 1
fi

cd "$repo"
env -u WAAL_RELEASE_BUNDLE_ID -u WAAL_MACOS_TEAM_ID \
  WAAL_EMBED_DEVELOPMENT_MACOS_BUNDLE_PATH=1 \
  WAAL_DEVELOPMENT_MACOS_BUNDLE_PATH="$bundle" \
  cargo build --locked --target-dir "$repo/target" --features native-ui-preview --bin "$binary"

mkdir -p "$out"
stage="$(mktemp -d "$out/.native-ui.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/$name.app"
waal_assemble_app_bundle "$repo" "$app" "$binary" "$repo/target/debug/$binary" \
  "$identifier" "$name Preview" "$version" "$build"
waal_stage_sparkle "$repo" "$app"
# Leave the public update deep link registered to the installed app.
/usr/bin/plutil -remove CFBundleURLTypes "$app/Contents/Info.plist"
/usr/bin/plutil -replace WAALSupportsCheckForUpdatesURL -bool NO "$app/Contents/Info.plist"
waal_sign_sparkle "$app" "$identity"
waal_codesign_development_bundle "$app" "$identifier" "$identity"
/usr/bin/codesign --verify --deep --strict "$app"

# renamex_np swaps both directory entries atomically, also preserving the previous
# signed preview when the filesystem rejects the operation.
if [[ -e "$bundle" ]]; then
  /usr/bin/python3 - "$app" "$bundle" <<'PY'
import ctypes
import os
import sys

libc = ctypes.CDLL(None, use_errno=True)
rename = libc.renamex_np
rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
rename.restype = ctypes.c_int
RENAME_SWAP = 2
if rename(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), RENAME_SWAP) != 0:
    error = ctypes.get_errno()
    raise OSError(error, os.strerror(error))
PY
else
  mv "$app" "$bundle"
fi
echo "$bundle"

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cargo build --locked --target-dir "$PWD/target" --features native-ui-preview --example native_email_history
history="$PWD/target/debug/examples"
xcrun swiftc -parse-as-library -import-objc-header macos/NativeUI/NativeCore.h \
    -L "$history" -lnative_email_history -Xlinker -rpath -Xlinker "$history" \
    macos/NativeUI/{PhoneWizard,NativeControls,NativeChoicePopup,NativeTheme,NativeLabelSelection}.swift tests/native_accounts/Keyboard.swift tests/macos_native_phone_wizard.swift -o "$stage/phone"
"$stage/phone"

#!/usr/bin/env bash
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
ui="$repo/macos/NativeUI"
cargo build --locked --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" \
    --features native-ui-preview --example native_email_history
history="$repo/target/debug/examples"
xcrun clang -fobjc-arc -c "$ui/Password.m" -o "$stage/password.o"
xcrun swiftc "$stage/password.o" -import-objc-header "$ui/NativeCore.h" \
    -L "$history" -lnative_email_history -Xlinker -rpath -Xlinker "$history" \
    "$ui/NativeCore.swift" "$ui/NativeControls.swift" "$ui/NativeHelp.swift" "$ui/NativeChoicePopup.swift" "$ui/NativeTheme.swift" "$ui/NativeLabelSelection.swift" "$ui/Accounts.swift" "$repo"/tests/native_accounts/*.swift -o "$stage/test-accounts"
"$stage/test-accounts"

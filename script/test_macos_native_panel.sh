#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
stage="$(mktemp -d "${TMPDIR:-/tmp}/waal-panel-test.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT
cargo build --locked --target-dir "$PWD/target" --features native-ui-preview --example native_email_history
history="$PWD/target/debug/examples"
xcrun clang -fobjc-arc -c macos/NativeUI/Password.m -o "$stage/password.o"
run_panel_test() {
    xcrun swiftc "$@" -import-objc-header macos/NativeUI/NativeCore.h \
        -L "$history" -lnative_email_history -Xlinker -rpath -Xlinker "$history" \
        macos/NativeUI/*.swift tests/macos_native_panel.swift tests/macos_native_diagnostics.swift \
        tests/native_accounts/{EditorBridge,Keyboard}.swift "$stage/password.o" -o "$stage/panel-test"
    "$stage/panel-test"
}
run_panel_test
run_panel_test -D WAAL_DIAGNOSTICS

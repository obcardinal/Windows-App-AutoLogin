import Foundation

// These fixtures supply the editor's Rust helpers when linking AppKit alone.
@_cdecl("waal_remote_pc_needs_lookup")
func fixtureNeedsLookup(_ bytes: UnsafePointer<UInt8>?, _ size: Int) -> Bool {
    guard let bytes, size > 0 else { return true }
    return String(decoding: UnsafeBufferPointer(start: bytes, count: size), as: UTF8.self) != "desk.test"
}

@_cdecl("waal_shortcut_key")
func fixtureShortcutKey(_ code: UInt16, _ modifiers: UInt8) -> UInt8 {
    guard modifiers & 11 != 0 else { return 0 }
    return [0: UInt8(65), 11: UInt8(66)][code] ?? 0
}

var canOpenFixtureCapturePreferences = false
private(set) var fixtureCapturePreferencesOpens = 0
@_cdecl("waal_open_capture_preferences")
func fixtureCapturePreferences() -> Bool {
    fixtureCapturePreferencesOpens += 1
    return canOpenFixtureCapturePreferences
}

@_cdecl("waal_main_window_width")
func fixtureWindowWidth(_ emailWidth: Double) -> Double { max(500, (298 + emailWidth).rounded(.up)) }

private let desktopStarted = DispatchSemaphore(value: 0)
private let finishDesktop = DispatchSemaphore(value: 0)

func finishFixtureDesktopLaunch() {
    precondition(desktopStarted.wait(timeout: .now() + 3) == .success)
    finishDesktop.signal()
}

@_cdecl("waal_prepare_desktop")
func fixturePrepareDesktop(_ bytes: UnsafePointer<UInt8>, _ size: Int,
                           _ target: UnsafeMutablePointer<OpaquePointer?>,
                           _ needsEditor: UnsafeMutablePointer<Bool>) -> UnsafeMutablePointer<CChar>? {
    let command = try! JSONSerialization.jsonObject(with: Data(bytes: bytes, count: size)) as! [String: Any]
    precondition(Thread.isMainThread)
    let records = command["accounts"] as! [[String: Any]]
    if command["op"] as? String == "shortcut" { precondition(command["chord"] is [String: Any]) }
    target.pointee = nil
    needsEditor.pointee = false
    switch command["id"] as? String {
    case "removed": return nil
    case "unlinked", "caf\u{e9}":
        needsEditor.pointee = command["op"] as? String == "accounts.enter"
        return nil
    case "duplicate": return strdup("This account cannot be identified uniquely")
    case "write-time-desktop":
        precondition(records.count == 1 && records[0]["id"] as? String == "write-time-desktop")
        precondition(records[0]["vm_target"] as? String == "Visible desktop")
        precondition(records[0]["vm_profile"] as? String == "Fixture profile")
    case "fixture-desktop", "failing-desktop": break
    default: fatalError("Unexpected fixture account")
    }
    let desktop = UnsafeMutablePointer<UInt8>.allocate(capacity: 1)
    desktop.initialize(to: command["id"] as? String == "failing-desktop" ? 8 : 7)
    target.pointee = OpaquePointer(desktop)
    return nil
}

@_cdecl("waal_open_prepared_desktop")
func fixtureOpenDesktop(_ target: OpaquePointer) -> UnsafeMutablePointer<CChar>? {
    let desktop = UnsafeMutablePointer<UInt8>(target)
    defer { desktop.deinitialize(count: 1); desktop.deallocate() }
    precondition(!Thread.isMainThread)
    desktopStarted.signal()
    precondition(finishDesktop.wait(timeout: .now() + 5) == .success)
    if desktop.pointee == 8 { return strdup("The fixture desktop is unavailable.") }
    precondition(desktop.pointee == 7)
    return nil
}

func verifyDesktopQueue() {
    // A removed account has no action for both Enter and shortcut. Opening an
    // existing unlinked account with Enter offers the device picker. Duplicate
    // direct selection is surfaced as an error without opening anything.
    let unlinked = ["id": "unlinked", "username": "unlinked@example.test"]
    let duplicate = ["id": "duplicate", "username": "duplicate@example.test"]
    let linked = ["id": "fixture-desktop", "username": "open@example.test",
                  "vm_target": "Fixture", "vm_device_id": "open-window"]
    let accounts = [linked, unlinked, duplicate, duplicate]
    for (op, id, expected) in [
        ("accounts.enter", "removed", "skipped"), ("shortcut", "removed", "skipped"),
        ("accounts.enter", "unlinked", "edit"), ("shortcut", "unlinked", "skipped"),
        ("accounts.enter", "duplicate", "error")
    ] {
        var outcome: String?
        var command: [String: Any] = ["op": op, "id": id, "accounts": accounts]
        if op == "shortcut" { command["chord"] = ["key": "A", "modifiers": 1] as [String: Any] }
        NativeCore.openDesktop(command) { result in
            switch result {
            case .success(let reply): outcome = reply["edit"] as? Bool == true ? "edit" :
                (reply["skipped"] as? Bool == true ? "skipped" : "open")
            case .failure(let failure):
                precondition(failure.localizedDescription == "This account cannot be identified uniquely")
                outcome = "error"
            }
        }
        precondition(outcome == expected, "Model-only outcomes must be delivered in the click handler")
    }
    var opened = false
    NativeCore.openDesktop(["op": "accounts.enter", "id": "fixture-desktop", "accounts": accounts]) {
        opened = (try? $0.get()["edit"] as? Bool) == false
    }
    precondition(desktopStarted.wait(timeout: .now() + 3) == .success)
    var read = false
    NativeCore.request(["op": "accounts.list"]) { read = (try? $0.get()) != nil }
    let deadline = Date().addingTimeInterval(3)
    while !read && Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
    precondition(read && !opened)
    var drained = false
    NativeCore.drain { drained = true }
    precondition(drained && !opened)
    finishDesktop.signal()
    let finished = Date().addingTimeInterval(3)
    while !opened && Date() < finished { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
    precondition(opened && drained)
    NativeCore.cancelDrain()
}

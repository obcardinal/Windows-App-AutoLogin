// Run with script/test_macos_native_panel.sh.
// This executable constructs the actual AppKit controls offscreen. Its in-process
// bridge serves fixture responses and never requests a permission or opens a desktop.
import AppKit

private let responsesLock = NSLock()
private var trusted = false
private var externalStop = false
private var loseNextAcknowledgement = false
private var rejectNextStartBeforeDispatch = false
private var holdNextStatus = false
private let heldStatusStarted = DispatchSemaphore(value: 0)
private let releaseHeldStatus = DispatchSemaphore(value: 0)
private var holdNextPermission = false
private let heldPermissionStarted = DispatchSemaphore(value: 0)
private let releaseHeldPermission = DispatchSemaphore(value: 0)
private var permissionSample: UInt64 = 0
private var commands: [Bool] = []
private var savedDrafts: [String] = []
private var phonePage = "closed"
private var cleanupTicks = 0
private var finishedPhoneCleanup = false
private var wizardTicks = 0
private var activePhoneWrite = false
private var aboutRequests = 0
private var systemActions: [String] = []
private var phoneSummaryReads = 0
private var telegramGeneration: String?
private var openedTelegram: String?
private let lookupStarted = DispatchSemaphore(value: 0)
private let releaseLookup = DispatchSemaphore(value: 0)
private let releasePermissionWrite = DispatchSemaphore(value: 0)
private let releaseShortcutDelete = DispatchSemaphore(value: 0)
private var selectedLookup: String?

@_cdecl("waal_native_request")
public func fixtureRequest(_ bytes: UnsafePointer<UInt8>, _ length: Int,
                            _ password: UnsafeMutablePointer<UInt8>?, _ count: Int) -> UnsafeMutablePointer<CChar>? {
    let data = Data(bytes: bytes, count: length)
    let command = try! JSONSerialization.jsonObject(with: data) as! [String: Any]
    #if WAAL_DIAGNOSTICS
    if let reply = DiagnosticsFixture.reply(to: command) { return strdup(reply) }
    #endif
    if command["op"] as? String == "accounts.setEnabled", command["id"] as? String == "permission-write" {
        precondition(releasePermissionWrite.wait(timeout: .now() + 10) == .success)
        return strdup("{}")
    }
    if command["op"] as? String == "accounts.delete", command["id"] as? String == "fixture-delete" {
        precondition(releaseShortcutDelete.wait(timeout: .now() + 10) == .success)
        return strdup("{}")
    }
    if command["op"] as? String == "accounts.remotePC" {
        lookupStarted.signal()
        precondition(releaseLookup.wait(timeout: .now() + 10) == .success, "Remote PC fixture never released")
        return strdup(#"{"remote_pc":"stale.example.test","confirm":false}"#)
    }
    if let op = command["op"] as? String, op == "status" || op == "accessibility.request" {
        responsesLock.lock()
        permissionSample += 1
        var reply: [String: Any] = ["accessibility": trusted, "accessibilitySample": permissionSample]
        let hold: Bool
        if op == "status" {
            hold = holdNextStatus
            holdNextStatus = false
            reply["known"] = true
            reply["stop"] = externalStop
            reply["_storageReady"] = true
        } else {
            precondition(!Thread.isMainThread)
            hold = holdNextPermission
            holdNextPermission = false
            systemActions.append(op)
            if !trusted { reply["notice"] = "Fixture request is pending"; reply["duration"] = 8.0 }
        }
        responsesLock.unlock()
        if hold {
            (op == "status" ? heldStatusStarted : heldPermissionStarted).signal()
            let release = op == "status" ? releaseHeldStatus : releaseHeldPermission
            precondition(release.wait(timeout: .now() + 5) == .success)
        }
        return strdup(String(decoding: try! JSONSerialization.data(withJSONObject: reply), as: UTF8.self))
    }
    responsesLock.lock()
    defer { responsesLock.unlock() }
    let reply: [String: Any]
    switch command["op"] as? String {
    case "about":
        precondition(Thread.isMainThread)
        aboutRequests += 1
        reply = [:]
    case let action? where ["accessibility.settings", "updates", "reopen"].contains(action):
        precondition(!Thread.isMainThread)
        systemActions.append(action)
        reply = [:]
    case "monitor":
        let stop = command["stop"] as! Bool
        commands.append(stop)
        if !stop && rejectNextStartBeforeDispatch {
            rejectNextStartBeforeDispatch = false
            reply = ["error": "Password storage recovery is pending."]
        } else if loseNextAcknowledgement {
            loseNextAcknowledgement = false
            reply = ["stop": true, "ambiguous": true, "retryStop": true, "message": "Waiting for Stop"]
        } else {
            reply = ["stop": !stop]
        }
    case "accounts.screenPermission":
        precondition(command["request"] as? Bool == false)
        reply = ["granted": false, "supported": true]
    case "accounts.setEnabled":
        reply = [:]
    case "accounts.save":
        let account = command["account"] as! [String: Any]
        savedDrafts.append(account["username"] as! String)
        reply = ["config": ["accounts": [account], "settings": [:], "_storageReady": true]]
    case "settings.mcpClients":
        reply = ["clients": []]
    case "settings.phone":
        phoneSummaryReads += 1
        reply = ["title": "Fixture iPhone", "detail": "Connected", "action": "Sign-in details…", "page": "details"]
    case "settings.telegram.check", "settings.telegram.refresh":
        reply = telegramGeneration.map { ["state": "pending", "generation": $0] } ?? ["state": "unlinked"]
    case let operation? where operation.hasPrefix("phoneWizard."):
        precondition(Thread.isMainThread)
        switch operation {
        case "phoneWizard.open":
            precondition(command["value"] as? String == "details")
            phonePage = "details"
        case "phoneWizard.back": phonePage = "closed"
        case "phoneWizard.leave":
            phonePage = "closed"
            cleanupTicks = 2
            finishedPhoneCleanup = false
        case "phoneWizard.tick":
            wizardTicks += 1
            if cleanupTicks > 0 {
                cleanupTicks -= 1
                finishedPhoneCleanup = cleanupTicks == 0
            }
        default: fatalError("Unexpected wizard fixture operation")
        }
        reply = ["page": phonePage, "title": "iPhone sign-in", "backTitle": "Back to Settings",
                 "backEnabled": true, "pendingExit": cleanupTicks > 0 || (phonePage != "closed" && activePhoneWrite),
                 "blocks": [["title": "SHARED IPHONE", "rows": [["kind": "text", "text": "Fixture iPhone"]]]]]
    default: fatalError("Unexpected fixture operation")
    }
    return strdup(String(decoding: try! JSONSerialization.data(withJSONObject: reply), as: UTF8.self))
}

@_cdecl("waal_telegram_mutation_timeout_ms")
public func fixtureTelegramTimeout() -> UInt64 { 25_000 }
@_cdecl("waal_telegram_refresh_interval_ms")
public func testTelegramRefreshInterval(_ failed: Bool) -> UInt64 { failed ? 15_000 : 2_000 }
@_cdecl("waal_open_pending_telegram")
public func fixtureTelegram(_ ptr: UnsafePointer<UInt8>?, _ count: Int) -> Bool {
    precondition(Thread.isMainThread)
    openedTelegram = ptr.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) }
    return true
}
@_cdecl("waal_password_capacity")
public func fixturePasswordCapacity() -> Int { 4096 }
@_cdecl("waal_native_start_controls")
public func fixtureControls() -> Bool { fatalError("The fixture must never start a supervised UI") }
@_cdecl("waal_native_free")
public func fixtureFree(_ ptr: UnsafeMutablePointer<CChar>?) { free(ptr) }
@_cdecl("waal_native_bind_shortcuts")
public func fixtureBind(_ enabled: Bool) -> UnsafeMutablePointer<CChar>? {
    precondition(Thread.isMainThread)
    shortcutsRegistered = enabled
    return nil
}
private var shortcutsRegistered = false
@_cdecl("waal_native_select_lookup")
public func fixtureLookup(_ ptr: UnsafePointer<UInt8>?, _ count: Int) {
    precondition(Thread.isMainThread)
    selectedLookup = ptr.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) }
}
@_cdecl("waal_validate_account_input")
public func fixtureValidate(_ ptr: UnsafePointer<UInt8>?, _ count: Int) -> UnsafeMutablePointer<CChar>? {
    guard let ptr,
          let input = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: count)) as? [String: Any],
          input["kind"] as? String == "enable",
          (input["account"] as? [String: Any])?["id"] as? String == "fixture-enable" else { return nil }
    eagerEnableChecks += 1
    return strdup("Fixture account requires a password")
}
private var eagerEnableChecks = 0

private func descendants(of view: NSView) -> [NSView] {
    [view] + view.subviews.flatMap(descendants)
}

private let fixtureTiming = PanelTiming(statusPoll: 0.02, notice: 0.05, accessibilityGrant: 0.2,
                                       initialRetry: 1.5, maximumRetry: 2.0)

private func waitUntil(_ name: String, within seconds: TimeInterval = 5, _ condition: () -> Bool) {
    let deadline = Date().addingTimeInterval(seconds)
    while !condition() && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
    precondition(condition(), name)
}

private func receivedCommands() -> [Bool] {
    responsesLock.lock()
    defer { responsesLock.unlock() }
    return commands
}

private func verifyClickAfterKeyboardFocus(in app: NSApplication) {
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let address = "account@example.test"
    let config: [String: Any] = ["accounts": [["id": "click-focus", "username": address]]]
    let accounts = AccountsController(config: config, pasteboard: board)
    let title = "Offscreen keyboard and pointer fixture"
    let owner = NativePanel(["title": title, "config": config, "status": ["accessibility": true]],
                            timing: fixtureTiming, accountList: accounts)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    window.alphaValue = 0
    window.ignoresMouseEvents = true
    window.orderBack(nil)
    defer { window.orderOut(nil) }
    window.layoutIfNeeded()
    let buttons = descendants(of: accounts.view).compactMap { $0 as? NSButton }
    let delete = buttons.first { $0.accessibilityLabel() == "Delete account" }!
    let copy = buttons.first { $0.accessibilityLabel() == "Copy email" }!
    let point = copy.convert(NSPoint(x: copy.bounds.midX, y: copy.bounds.midY), to: nil)
    func send(_ type: NSEvent.EventType, time: Double, offset: CGFloat = 0) {
        let event = NSEvent.mouseEvent(with: type, location: NSPoint(x: point.x + offset, y: point.y),
            modifierFlags: [], timestamp: time, windowNumber: window.windowNumber, context: nil,
            eventNumber: 1, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1)!
        window.sendEvent(event)
    }
    precondition(window.makeFirstResponder(delete))
    send(.leftMouseDown, time: 1)
    send(.leftMouseDragged, time: 1.1, offset: 12)
    send(.leftMouseUp, time: 1.2)
    precondition(window.firstResponder === delete && board.string(forType: .string) == nil)
    send(.leftMouseDown, time: 2)
    precondition(window.firstResponder === delete)
    send(.leftMouseUp, time: 2.1)
    precondition(board.string(forType: .string) == address)
    precondition(window.firstResponder !== delete, "Clicking Copy left Delete armed for the next Space or Return")
    let space = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 3,
        windowNumber: window.windowNumber, context: nil, characters: " ", charactersIgnoringModifiers: " ",
        isARepeat: false, keyCode: 49)!
    window.sendEvent(space)
    precondition(accounts.canRegisterShortcuts && !window.isKeyWindow && !window.isMainWindow)
}

private func verifySwitchFeedback() {
    final class SwitchWindow: NSWindow {
        override var isKeyWindow: Bool { true }
    }
    let window = SwitchWindow(contentRect: NSRect(x: 0, y: 0, width: 120, height: 50),
                              styleMask: .borderless, backing: .buffered, defer: false)
    let toggle = NativeSwitch(frame: NSRect(x: 10, y: 10, width: 40, height: 30))
    window.contentView!.addSubview(toggle)
    func color(at x: CGFloat) -> [Int] {
        toggle.layoutSubtreeIfNeeded()
        let width = Int(toggle.bounds.width), height = Int(toggle.bounds.height)
        let bitmap = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                               space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        toggle.layer!.render(in: bitmap)
        let pixel = bitmap.data!.assumingMemoryBound(to: UInt8.self) + (height / 2 * width + Int(x)) * 4
        return [Int(pixel[0]), Int(pixel[1]), Int(pixel[2])]
    }
    let hover = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [], timestamp: 1,
                                       windowNumber: window.windowNumber, context: nil, eventNumber: 1,
                                       trackingNumber: 0, userData: nil)!
    for checked in [false, true] {
        toggle.state = checked ? .on : .off
        let track: CGFloat = checked ? 12 : 28
        let thumb: CGFloat = checked ? 27 : 13
        let idle = checked ? [54, 87, 198] : [158, 168, 185]
        let emphasized = checked ? [44, 70, 163] : [128, 141, 159]
        precondition(color(at: track) == idle && color(at: thumb) == [255, 255, 255], "Wrong switch state feedback")
        toggle.mouseEntered(with: hover)
        precondition(color(at: track) == emphasized)
        toggle.mouseExited(with: hover)
        precondition(color(at: track) == idle)
        precondition(window.makeFirstResponder(toggle) && color(at: track) == emphasized)
        precondition(window.makeFirstResponder(nil) && color(at: track) == idle)
        precondition((toggle.accessibilityValue() as? NSNumber)?.boolValue == checked)
    }
    precondition(toggle.accessibilitySubrole() == .switch && toggle.accessibilityPerformPress() && toggle.state == .off)
    toggle.isEnabled = false
    let disabled = color(at: 28)
    toggle.mouseEntered(with: hover)
    precondition(color(at: 28) == disabled && !toggle.accessibilityPerformPress() && toggle.state == .off)
    precondition(!window.isVisible)
}

private func verifyActionCursors() {
    final class Button: NativeActionButton {
        var hand: NSRect?
        override func addCursorRect(_ rect: NSRect, cursor: NSCursor) {
            if cursor == .pointingHand { hand = rect }
            super.addCursorRect(rect, cursor: cursor)
        }
    }
    final class Segments: NativeNavigationControl {
        var hands: [NSRect] = []
        override func addCursorRect(_ rect: NSRect, cursor: NSCursor) {
            if cursor == .pointingHand { hands.append(rect) }
            super.addCursorRect(rect, cursor: cursor)
        }
    }
    let button = Button(title: "Action", target: nil, action: nil)
    let segments = Segments(labels: ["Accounts", "Settings"], trackingMode: .selectOne, target: nil, action: nil)
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 80),
                          styleMask: [.borderless], backing: .buffered, defer: false)
    window.contentView!.addSubview(segments)
    for enabled in [true, false, true] {
        button.hand = nil
        segments.hands.removeAll()
        for control in [button, segments] as [NSControl] {
            control.sizeToFit()
            control.isEnabled = enabled
            control.resetCursorRects()
        }
        precondition(button.hand == (enabled ? button.bounds : nil))
        precondition(segments.hands.count == (enabled ? 2 : 0))
        if enabled { precondition(segments.hands[0].maxX < segments.hands[1].minX) }
    }
    segments.setEnabled(false, forSegment: 1)
    segments.hands.removeAll()
    segments.resetCursorRects()
    precondition(segments.hands.count == 1 && !window.isVisible)
}

private func verifyAccountListDragScrolling(in app: NSApplication) {
    let records = (0..<20).map { ["id": "row-\($0)", "username": "row\($0)@example.test"] }
    let config: [String: Any] = ["accounts": records, "settings": [:], "_storageReady": true]
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let accounts = AccountsController(config: config, pasteboard: board)
    let title = "Invisible account scrolling fixture"
    let owner = NativePanel(["title": title, "mode": "window", "config": config, "status": ["accessibility": true]],
                            timing: fixtureTiming, accountList: accounts)
    owner.prepareContent()
    defer { withExtendedLifetime(owner) {} }
    let window = app.windows.first { $0.title == title }!
    window.alphaValue = 0
    window.ignoresMouseEvents = true
    window.orderBack(nil)
    defer { window.orderOut(nil) }
    window.layoutIfNeeded()
    let views = descendants(of: accounts.view)
    let scroll = views.compactMap { $0 as? NSScrollView }.first!
    let clip = scroll.contentView, rows = scroll.documentView!
    let copy = views.compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "action.1.row-1" }!
    let label = views.compactMap { $0 as? NSTextField }.first { $0.stringValue == "row1@example.test" }!
    func reset() { clip.scroll(to: .zero); scroll.reflectScrolledClipView(clip) }
    func event(_ type: NSEvent.EventType, _ at: NSPoint, _ distance: CGFloat, _ time: Double) -> NSEvent {
        NSEvent.mouseEvent(with: type, location: NSPoint(x: at.x, y: at.y + distance), modifierFlags: [],
            timestamp: time, windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    let blank = rows.convert(NSPoint(x: 70, y: 95), to: nil)
    let button = copy.convert(NSPoint(x: copy.bounds.midX, y: copy.bounds.midY), to: nil)
    for point in [blank, button] {
        reset()
        window.sendEvent(event(.leftMouseDown, point, 0, 1))
        window.sendEvent(event(.leftMouseDragged, point, 16, 1.02))
        window.sendEvent(event(.leftMouseDragged, point, 28, 1.04))
        precondition(abs(clip.bounds.minY - 28) <= 1, "Dragging the overflowing account list must move its content")
        window.sendEvent(event(.leftMouseUp, point, 28, 1.05))
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.08))
        precondition(clip.bounds.minY > 28 && board.string(forType: .string) == nil,
                     "Releasing a drag should coast without opening the action under the press")
    }
    reset()
    window.sendEvent(event(.leftMouseDown, button, 0, 2))
    window.sendEvent(event(.leftMouseUp, button, 0, 2.01))
    precondition(clip.bounds.minY == 0 && board.string(forType: .string) == "row1@example.test")

    // Dispatch to the same responder chain as a wheel over an account row.
    // Synthesized events stay in this hidden fixture and never reach the desktop.
    func wheel(_ flags: CGEventFlags, x: Int32 = 0, y: Int32 = 0,
               unit: CGScrollEventUnit = .pixel, phase: CGScrollPhase? = nil) -> NSEvent {
        let cg = CGEvent(scrollWheelEvent2Source: nil, units: unit, wheelCount: 2,
                         wheel1: y, wheel2: x, wheel3: 0)!
        cg.flags = flags
        if let phase { cg.setIntegerValueField(.scrollWheelEventScrollPhase, value: Int64(phase.rawValue)) }
        return NSEvent(cgEvent: cg)!
    }
    let vertical = scroll as! NativeVerticalScrollView
    func wheelOrigin() -> CGFloat {
        vertical.resetWheel()
        clip.scroll(to: .init(x: 0, y: 180))
        return clip.bounds.minY
    }
    for flags: CGEventFlags in [.maskCommand, .maskControl, .maskShift] {
        let start = wheelOrigin()
        copy.scrollWheel(with: wheel(flags, y: -4))
        precondition(clip.bounds.minY == start)
    }
    let start = wheelOrigin()
    copy.scrollWheel(with: wheel(.maskAlternate, phase: .began))
    copy.scrollWheel(with: wheel([], x: -3, y: -2, phase: .changed))
    precondition(clip.bounds.minY == start + 5, "Option at gesture start must route both axes vertically")
    copy.scrollWheel(with: wheel([], phase: .ended))
    copy.scrollWheel(with: wheel([], x: -3))
    precondition(clip.bounds.minY == start + 5)
    let notchStart = wheelOrigin()
    let notch = wheel([], y: -1, unit: .line)
    copy.scrollWheel(with: notch)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
    precondition(abs(clip.bounds.minY - notchStart + 40 * notch.scrollingDeltaY) < 1,
                 "Discrete scrolling should settle at egui's line distance")
    vertical.resetWheel()
    reset()
    let text = label.convert(NSPoint(x: 8, y: label.bounds.midY), to: nil)
    let drag = NativeScrollDrag()
    drag.track(event(.leftMouseDown, text, 0, 3), in: window)
    drag.track(event(.leftMouseDragged, text, 25, 3.02), in: window)
    drag.track(event(.leftMouseUp, text, 25, 3.04), in: window)
    precondition(clip.bounds.minY == 0, "A selectable label must keep its drag for text selection")
    precondition(NativeLabelTextView().acceptsFirstMouse(for: event(.leftMouseDown, text, 0, 4)))
    let tabs = descendants(of: window.contentView!).compactMap { $0 as? NativeNavigationControl }.first!
    tabs.selectedSegment = 1
    precondition(app.sendAction(tabs.action!, to: tabs.target, from: tabs))
    window.setContentSize(NSSize(width: window.contentView!.bounds.width, height: 145))
    window.layoutIfNeeded()
    let settingsScroll = descendants(of: window.contentView!).compactMap { $0 as? NSScrollView }.first!
    let settingsClip = settingsScroll.contentView
    precondition(settingsScroll.hasVerticalScroller)
    let margin = settingsClip.convert(.init(x: settingsClip.bounds.minX + 2, y: settingsClip.bounds.midY), to: nil)
    let previous = settingsClip.bounds.minY
    window.sendEvent(event(.leftMouseDown, margin, 0, 5))
    window.sendEvent(event(.leftMouseDragged, margin, 18, 5.02))
    window.sendEvent(event(.leftMouseUp, margin, 18, 6))
    precondition(abs(settingsClip.bounds.minY - previous - 18) <= 1, "The narrow Settings page must also drag")
    precondition(!window.isMainWindow && !window.isKeyWindow)
}

private final class PointerActionCounter: NSObject {
    var count = 0
    @objc func pressed(_ sender: NSControl) { count += 1 }
}

private func verifyPointerActivation() {
    final class TestWindow: NSPanel {
        override var canBecomeKey: Bool { false }
        override var canBecomeMain: Bool { false }
    }
    let window = TestWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 160),
                            styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
    // sendEvent discards mouse events for an unordered window. This invisible
    // panel accepts only the fixture's direct calls and cannot take focus.
    window.alphaValue = 0
    window.ignoresMouseEvents = true
    window.orderBack(nil)
    defer { window.orderOut(nil) }
    let target = PointerActionCounter()
    let button = NativeActionButton(title: "Action", target: target, action: #selector(PointerActionCounter.pressed(_:)))
    let toggle = NativeSwitch()
    let segments = NativeNavigationControl(labels: ["Accounts", "Settings"], trackingMode: .selectOne,
                                            target: target, action: #selector(PointerActionCounter.pressed(_:)))
    toggle.target = target
    toggle.action = #selector(PointerActionCounter.pressed(_:))
    button.setButtonType(.toggle)
    for control in [button, toggle, segments] as [NSControl] {
        control.sizeToFit()
        control.setFrameOrigin(NSPoint(x: 50, y: 60))
        window.contentView!.addSubview(control)
        segments.selectedSegment = 0
        let point = control.convert(NSPoint(x: control.bounds.width * 0.75, y: control.bounds.midY), to: nil)
        func send(_ type: NSEvent.EventType, time: Double, offset: CGFloat = 0) {
            let event = NSEvent.mouseEvent(with: type, location: NSPoint(x: point.x + offset, y: point.y),
                modifierFlags: [], timestamp: time, windowNumber: window.windowNumber, context: nil,
                eventNumber: 1, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1)!
            window.sendEvent(event)
        }
        target.count = 0
        send(.leftMouseDown, time: 1)
        send(.leftMouseUp, time: 2)
        send(.leftMouseDown, time: 3)
        send(.leftMouseDragged, time: 3.1, offset: 9)
        send(.leftMouseDragged, time: 3.2)
        send(.leftMouseUp, time: 3.3)
        precondition(target.count == 0, "Press-and-hold or a returned drag activated \(control)")
        send(.leftMouseDown, time: 4)
        send(.leftMouseDragged, time: 4.1, offset: 2)
        send(.leftMouseUp, time: 4.2, offset: 2)
        precondition(target.count == 1, "A short click failed to activate \(control)")
        if control === toggle { precondition(toggle.state == .on) }
        if control === button { precondition(button.state == .on) }
        if control === segments { precondition(segments.selectedSegment == 1) }
        control.removeFromSuperview()
    }
    precondition(window.alphaValue == 0 && !window.isKeyWindow && !window.isMainWindow)
}

private func verifySegmentPointerFeedback(in app: NSApplication) {
    let title = "Offscreen segment feedback"
    let owner = NativePanel(["title": title, "tab": "settings", "status": ["accessibility": true],
                             "config": ["accounts": [], "settings": [:], "_storageReady": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let content = window.contentView!
    content.layoutSubtreeIfNeeded()
    let groups = descendants(of: content).compactMap { $0 as? NativeNavigationControl }
    precondition(groups.count == 2)
    for group in groups.reversed() {
        let selected = group.selectedSegment, target = selected == 0 ? 1 : 0
        let node = group.cell!.accessibilityChildren()![target] as! NSAccessibilityProtocol
        let frame = group.convert(window.convertFromScreen(node.accessibilityFrame()), from: nil)
        let local = NSPoint(x: frame.minX + 6, y: frame.midY)
        let spot = group.convert(local, to: nil)
        func event(_ type: NSEvent.EventType, x: CGFloat = 0) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: NSPoint(x: spot.x + x, y: spot.y), modifierFlags: [],
                timestamp: 1, windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        func brightness() -> CGFloat {
            let bitmap = group.bitmapImageRepForCachingDisplay(in: group.bounds)!
            group.cacheDisplay(in: group.bounds, to: bitmap)
            let pixel = bitmap.colorAt(x: Int(local.x * CGFloat(bitmap.pixelsWide) / group.bounds.width),
                                       y: bitmap.pixelsHigh / 2)!.usingColorSpace(.sRGB)!
            return (pixel.redComponent + pixel.greenComponent + pixel.blueComponent) / 3
        }
        let idle = brightness()
        group.mouseMoved(with: event(.mouseMoved))
        let hover = brightness()
        precondition(hover < idle, "An unselected segment should darken on hover")
        group.mouseDown(with: event(.leftMouseDown))
        precondition(group.selectedSegment == selected && brightness() < hover, "A press needs feedback before it selects the tab")
        group.mouseDragged(with: event(.leftMouseDragged, x: 9))
        group.mouseUp(with: event(.leftMouseUp))
        precondition(group.selectedSegment == selected, "A cancelled drag selected another tab")

        precondition(window.makeFirstResponder(group))
        if target == 1 { window.sendFixtureKey(124, "\u{f703}") }
        precondition(group.focusRingMaskBounds.contains(local))
        group.mouseDown(with: event(.leftMouseDown))
        precondition(window.firstResponder !== group, "Mouse-down on the keyboard-focused segment must surrender focus immediately")
        group.mouseUp(with: event(.leftMouseUp))
        precondition(group.selectedSegment == target)
        let chosen = brightness()
        group.mouseMoved(with: event(.mouseMoved))
        precondition(chosen > idle && brightness() == chosen, "The selected segment stays white under the pointer")
        let repeatClicks = PointerActionCounter()
        group.target = repeatClicks
        group.action = #selector(PointerActionCounter.pressed(_:))
        group.mouseDown(with: event(.leftMouseDown))
        precondition(brightness() == chosen, "Pressing the selected segment changed its appearance")
        group.mouseUp(with: event(.leftMouseUp))
        precondition(brightness() == chosen && group.selectedSegment == target && repeatClicks.count == 0,
                     "Clicking the selected segment must leave it selected without sending another action")
        let bitmap = group.bitmapImageRepForCachingDisplay(in: group.bounds)!
        group.cacheDisplay(in: group.bounds, to: bitmap)
        let scale = CGFloat(bitmap.pixelsWide) / group.bounds.width
        let middle = Int(frame.midX * scale)
        let centerInk = (middle - 10 ... middle + 10).contains { x in
            (bitmap.pixelsHigh / 3 ..< 2 * bitmap.pixelsHigh / 3).contains { y in
                let p = bitmap.colorAt(x: x, y: y)!.usingColorSpace(.sRGB)!
                return p.redComponent < 0.45 && p.greenComponent < 0.5 && p.blueComponent < 0.55
            }
        }
        precondition(centerInk, "The selected segment label must be legible even in an inactive window")
    }
    withExtendedLifetime(owner) { precondition(!window.isVisible && !window.isKeyWindow) }
}

private func verifyToolbarForeground() {
    final class ToolbarWindow: NSWindow {
        var active = false
        override var isKeyWindow: Bool { active }
    }
    let window = ToolbarWindow(contentRect: NSRect(x: 0, y: 0, width: 260, height: 55),
                               styleMask: .borderless, backing: .buffered, defer: false)
    let tabs = NativeNavigationControl(labels: ["Accounts", "Settings"], trackingMode: .selectOne,
                                       target: nil, action: nil)
    tabs.segmentStyle = .rounded
    tabs.iconNames = ["users", "settings"]
    tabs.selectedSegment = 0
    tabs.setFrameSize(tabs.intrinsicContentSize)
    window.contentView!.addSubview(tabs)
    tabs.layoutSubtreeIfNeeded()
    // egui measures the 13pt Inter labels and adds the two 16pt icons, gaps and insets.
    precondition(abs(tabs.bounds.width - 192.2) < 0.1 && tabs.bounds.height == 34)
    let sections = NativeNavigationControl(labels: ["System", "Windows App", "Security", "Integrations", "2FA"],
                                           trackingMode: .selectOne, target: nil, action: nil)
    sections.segmentStyle = .capsule
    let integrationsWidth = ceil(NativeTheme.layoutWidth("Integrations", size: 13)) + 24 + 2
    precondition(sections.intrinsicContentSize == NSSize(width: 316 + integrationsWidth, height: 34))
    let selected = tabs.cell!.accessibilityChildren()![0] as! NSAccessibilityProtocol
    let rect = tabs.convert(window.convertFromScreen(selected.accessibilityFrame()), from: nil)
    for active in [false, true] {
        window.active = active
        tabs.needsDisplay = true
        let image = tabs.bitmapImageRepForCachingDisplay(in: tabs.bounds)!
        tabs.cacheDisplay(in: tabs.bounds, to: image)
        let scale = CGFloat(image.pixelsWide) / tabs.bounds.width
        func hasForeground(_ color: NSColor, from start: CGFloat, to end: CGFloat) -> Bool {
            (Int(start * scale)..<Int(end * scale)).contains { x in
                (image.pixelsHigh / 4 ..< 3 * image.pixelsHigh / 4).contains { y in
                    let pixel = image.colorAt(x: x, y: y)!.usingColorSpace(.sRGB)!
                    // Display-profile conversion and antialiasing can lighten the glyph's edge pixels.
                    return abs(pixel.redComponent - color.redComponent) < 0.09 &&
                        abs(pixel.greenComponent - color.greenComponent) < 0.09 && abs(pixel.blueComponent - color.blueComponent) < 0.09
                }
            }
        }
        precondition(hasForeground(NativeTheme.accent, from: rect.minX + 3, to: rect.minX + rect.width * 0.28),
                     "The selected toolbar icon lost its foreground (active: \(active))")
        precondition(hasForeground(NativeTheme.muted, from: rect.midX, to: rect.maxX - 4),
                     "The selected toolbar label lost its foreground (active: \(active))")
    }
    precondition(!window.isVisible)
}

private extension NSWindow {
    func sendFixtureKey(_ code: UInt16, _ characters: String, _ flags: NSEvent.ModifierFlags = []) {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
            windowNumber: windowNumber, context: nil, characters: characters, charactersIgnoringModifiers: characters,
            isARepeat: false, keyCode: code)!
        sendEvent(event)
    }
}

private func verifyKeyboardNavigation(in app: NSApplication) {
    let title = "Offscreen keyboard navigation"
    let owner = NativePanel(["title": title, "mode": "window", "status": ["accessibility": true],
                             "config": ["accounts": [], "settings": [:], "_storageReady": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let root = window.contentView!
    func groups() -> [NativeNavigationControl] { descendants(of: root).compactMap { $0 as? NativeNavigationControl } }
    let tabs = groups().first!
    precondition(window.makeFirstResponder(nil))
    window.sendFixtureKey(48, "\t")
    precondition(window.firstResponder === tabs, "Tab must reach the first toolbar tab")
    let firstRing = tabs.focusRingMaskBounds
    window.sendFixtureKey(48, "\t")
    precondition(tabs.selectedSegment == 0 && groups().count == 1 && tabs.focusRingMaskBounds.minX > firstRing.minX)
    window.sendFixtureKey(36, "\r")
    precondition(tabs.selectedSegment == 1 && groups().count == 2, "Tab then Return must open Settings")
    let sections = groups().first { $0 !== tabs }!
    precondition(window.makeFirstResponder(sections))
    window.sendFixtureKey(124, "\u{f703}")
    precondition(sections.selectedSegment == 0)
    window.sendFixtureKey(49, " ")
    precondition(sections.selectedSegment == 1, "Right then Space must open Windows App")
    window.sendFixtureKey(48, "\t")
    window.sendFixtureKey(48, "\t")
    window.sendFixtureKey(48, "\u{19}", .shift)
    window.sendFixtureKey(76, "\u{3}")
    precondition(sections.selectedSegment == 2, "Backtab then keypad Enter must open Security")
    window.sendFixtureKey(123, "\u{f702}")
    window.sendFixtureKey(36, "\r")
    precondition(sections.selectedSegment == 1)
    let monitor = descendants(of: root).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    precondition(window.makeFirstResponder(tabs))
    for _ in 0..<tabs.segmentCount { window.sendFixtureKey(48, "\t") }
    precondition(window.firstResponder === monitor, "Tab must leave the last toolbar tab for Monitor")
    window.sendFixtureKey(48, "\u{19}", .shift)
    precondition(window.firstResponder === tabs)
    window.sendFixtureKey(48, "\t")
    precondition(window.firstResponder === monitor, "Backtab must return to the last segment of the preceding group")
    window.sendFixtureKey(48, "\t")
    precondition(window.firstResponder === sections)
    for _ in 0..<sections.segmentCount { window.sendFixtureKey(48, "\t") }
    precondition(window.firstResponder is NativeSwitch, "Tab must leave the last Settings segment for the section controls")
    sections.selectedSegment = 0
    precondition(sections.sendAction(sections.action, to: sections.target))
    precondition(window.makeFirstResponder(tabs))
    for _ in 0..<tabs.segmentCount { window.sendFixtureKey(124, "\u{f703}") }
    precondition(window.firstResponder === sections && sections.selectedSegment == 0)
    window.sendFixtureKey(36, "\r")
    // Adding the Integrations tab changes the section nearest to the toolbar
    // under egui's directional keyboard navigation at the 500-point fixture width.
    #if WAAL_DIAGNOSTICS
    precondition(sections.label(forSegment: sections.selectedSegment) == "Integrations",
                 "Nearest section from Diagnose was \(sections.selectedSegment)")
    #else
    precondition(sections.label(forSegment: sections.selectedSegment) == "Security",
                 "Nearest section from Settings was \(sections.selectedSegment)")
    #endif
    precondition(!window.isVisible && !window.isKeyWindow)
}

private func verifyAccountKeyboardNavigation(in app: NSApplication) {
    let title = "Offscreen account keyboard navigation"
    let accounts = [["id": "one", "username": "one@example.test"], ["id": "empty", "username": ""]]
    func config(ready: Bool) -> [String: Any] { ["accounts": accounts, "settings": [:], "_storageReady": ready] }
    let owner = NativePanel(["title": title, "mode": "window", "status": ["accessibility": true],
                             "config": config(ready: true)], timing: fixtureTiming)
    owner.prepareContent()
    defer { withExtendedLifetime(owner) {} }
    let window = app.windows.first { $0.title == title }!
    let root = window.contentView!
    window.layoutIfNeeded()
    func tab(to control: NSControl, back: Bool = false) {
        window.sendFixtureKey(48, back ? "\u{19}" : "\t", back ? .shift : [])
        precondition(window.firstResponder === control, "Expected \(back ? "Backtab" : "Tab") to focus \(control.toolTip ?? control.accessibilityLabel() ?? control.description), got \(String(describing: window.firstResponder))")
    }
    func action(_ position: Int, account: String = "one") -> NSButton {
        descendants(of: root).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "action.\(position).\(account)" }!
    }
    let enter = action(0), copy = action(1), edit = action(2), remove = action(3)
    precondition(window.makeFirstResponder(enter))
    tab(to: copy)
    tab(to: edit)
    tab(to: copy, back: true)
    window.sendFixtureKey(124, "\u{f703}")
    precondition(window.firstResponder === edit, "Right from Copy must move focus to Edit without opening the editor")
    window.sendFixtureKey(123, "\u{f702}")
    precondition(window.firstResponder === copy, "Left from Edit must return focus to Copy")
    window.sendFixtureKey(53, "\u{1b}")
    precondition(window.firstResponder === window, "Escape must clear keyboard focus on the account list")
    let emptyEnter = action(0, account: "empty"), emptyEdit = action(2, account: "empty")
    precondition(!action(1, account: "empty").isEnabled && window.makeFirstResponder(emptyEnter))
    tab(to: emptyEdit)
    tab(to: emptyEnter, back: true)

    let monitor = descendants(of: root).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    let headerTabs = descendants(of: root).compactMap { $0 as? NativeNavigationControl }.first!
    let settingsTab = headerTabs.cell!.accessibilityChildren()![1] as! NSAccessibilityProtocol
    precondition(remove.sendAction(remove.action, to: remove.target))
    let overlay = descendants(of: root).first { $0.accessibilityLabel() == "Delete account?" }!
    // Accessibility clients can retain toolbar elements from before the modal opened.
    _ = monitor.cell?.accessibilityPerformPress()
    precondition(monitor.title == "Start", "The deletion dialog must block a retained Monitor action")
    _ = settingsTab.accessibilityPerformPress()
    precondition(headerTabs.selectedSegment == 0 && overlay.window === window,
                 "A retained Settings tab must not navigate behind the deletion dialog")
    let buttons = descendants(of: overlay).compactMap { $0 as? NSButton }
    let close = buttons.first { $0.toolTip == "Close dialog" }!
    let delete = buttons.first { $0.title == "Delete" }!
    let cancel = buttons.first { $0.title == "Cancel" }!
    window.layoutIfNeeded()
    for button in [delete, cancel] {
        let outside = NSPoint(x: button.bounds.midX, y: button.bounds.maxY + 1)
        precondition(root.hitTest(button.convert(outside, to: root.superview)) !== button,
                     "The modal's background owns clicks just beyond its buttons")
    }
    window.layoutIfNeeded()
    let cancelFrame = cancel.convert(cancel.bounds, to: overlay)
    let deleteFrame = delete.convert(delete.bounds, to: overlay)
    precondition(cancelFrame.maxX <= deleteFrame.minX && cancelFrame.midY == deleteFrame.midY,
                 "Cancel stays left of Delete while keyboard order starts with the primary action")
    tab(to: close)
    for next in [delete, cancel, close] { tab(to: next) }
    for prior in [cancel, delete, close] { tab(to: prior, back: true) }
    NativeCore.didLoadConfig?(config(ready: false))
    precondition(!delete.isEnabled)
    tab(to: cancel)
    tab(to: close)
    tab(to: cancel, back: true)
    window.sendFixtureKey(53, "\u{1b}")
    precondition(overlay.superview == nil && !window.isVisible && !window.isKeyWindow)
    NativeCore.didLoadConfig?(config(ready: true))
    let escapeCases: [(NSEvent.ModifierFlags, Bool)] = [
        ([], true), (.shift, true), (.option, true), ([.shift, .option], true),
        (.control, false), (.command, false)
    ]
    for focusButton in [false, true] {
        for (flags, shouldDismiss) in escapeCases {
            let remove = action(3)
            precondition(remove.sendAction(remove.action, to: remove.target))
            let dialog = descendants(of: root).first { $0.accessibilityLabel() == "Delete account?" }!
            let buttons = descendants(of: dialog).compactMap { $0 as? NSButton }
            let focus = focusButton ? buttons.first { $0.title == "Delete" }! : dialog
            precondition(window.makeFirstResponder(focus))
            window.sendFixtureKey(53, "\u{1b}", flags)
            precondition((dialog.superview == nil) == shouldDismiss,
                         "Delete dialog Escape \(flags), button focus \(focusButton), expected dismiss \(shouldDismiss)")
            if !shouldDismiss {
                let cancel = buttons.first { $0.title == "Cancel" }!
                precondition(cancel.sendAction(cancel.action, to: cancel.target))
            }
        }
    }
    _ = settingsTab.accessibilityPerformPress()
    precondition(headerTabs.selectedSegment == 1, "Dismissing the dialog must restore toolbar actions")
}

private func verifyWindowSizing(in app: NSApplication) {
    func config(_ email: String) -> [String: Any] {
        ["accounts": [["id": "fixture", "username": email]], "settings": [:], "_storageReady": true]
    }
    let short = "a@example.test"
    let long = String(repeating: "example.", count: 7) + short
    let title = "Offscreen account sizing"
    let controller = NativePanel(["title": title, "mode": "window", "config": config(short),
                                  "status": ["known": true, "accessibility": true]], timing: fixtureTiming)
    controller.prepareContent()
    let panel = app.windows.first { $0.title == title }!
    let root = panel.contentView!
    func checkRow(_ email: String) {
        panel.layoutIfNeeded()
        root.layoutSubtreeIfNeeded()
        let controls = descendants(of: root)
        let labels = controls.compactMap { $0 as? NSTextField }
        let emailField = labels.first { $0.stringValue == email }!
        let enabled = labels.first { $0.stringValue == "ENABLED" }!
        let actions = labels.first { $0.stringValue == "ACTIONS" }!
        let toggle = controls.compactMap { $0 as? NativeSwitch }.first!
        let buttons = controls.compactMap { $0 as? NSButton }
        let first = buttons.first { $0.toolTip == "Choose the Windows App device for this account" }!
        let last = buttons.first { $0.toolTip == "Delete account" }!
        func bounds(_ view: NSView) -> NSRect { view.convert(view.bounds, to: root) }
        precondition(emailField.bounds.width >= emailField.cell!.cellSize.width, "Email was truncated")
        for header in [enabled, actions] {
            precondition(header.bounds.width >= header.cell!.cellSize.width, "\(header.stringValue) header was truncated")
        }
        precondition(abs(bounds(enabled).midX - bounds(toggle).midX) <= 1, "Enabled column is misaligned")
        precondition(abs(bounds(actions).midX - (bounds(first).minX + bounds(last).maxX) / 2) <= 1, "Action column is misaligned")
        precondition(bounds(last).maxX <= root.bounds.maxX)
    }
    precondition(root.bounds.width == 500 && !panel.isVisible)
    checkRow(short)
    let fittedSize = panel.contentRect(forFrameRect: panel.frame).size
    let tallSize = NSSize(width: fittedSize.width, height: fittedSize.height + 80)
    panel.alphaValue = 0
    panel.ignoresMouseEvents = true
    panel.orderBack(nil)
    panel.setContentSize(tallSize)
    precondition(controller.handle(["event": "mode", "mode": "window"]))
    precondition(panel.contentRect(forFrameRect: panel.frame).size == tallSize && !panel.isKeyWindow,
                 "Refreshing the visible window must respect its manually chosen height")
    panel.orderOut(nil)
    let top = panel.frame.maxY
    precondition(controller.handle(["event": "mode", "mode": "window"]))
    precondition(panel.contentRect(forFrameRect: panel.frame).size == fittedSize && panel.frame.maxY == top,
                 "Preparing the hidden window for presentation must refit the page at its current position")
    func zoomKey(_ key: String, modifiers: NSEvent.ModifierFlags = .command, code: UInt16 = 0) -> Bool {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
                                    windowNumber: panel.windowNumber, context: nil, characters: key,
                                    charactersIgnoringModifiers: key, isARepeat: false, keyCode: code)!
        return panel.performKeyEquivalent(with: event)
    }
    func accountTextSize() -> NSSize {
        panel.layoutIfNeeded()
        root.layoutSubtreeIfNeeded()
        let field = descendants(of: root).compactMap { $0 as? NSTextField }.first { $0.stringValue == short }!
        return field.convert(field.bounds, to: root).size
    }
    let naturalText = accountTextSize()
    let naturalPanel = root.bounds.size
    precondition(zoomKey("=") && abs(NativeZoom.factor - 1.1) < 0.001)
    let scaledText = accountTextSize()
    precondition(abs(root.bounds.width - naturalPanel.width * 1.1) < 1 &&
                 abs(root.bounds.height - naturalPanel.height * 1.1) < 1)
    precondition(abs(scaledText.height - naturalText.height * 1.1) < 1 && scaledText.height > naturalText.height,
                 "Zoom must scale the controls inside the window")
    func pressFocusedReturn(_ button: NSButton, keypad: Bool) {
        precondition(panel.makeFirstResponder(button) && panel.firstResponder === button)
        let ch = keypad ? "\u{3}" : "\r"
        let key = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                                   windowNumber: panel.windowNumber, context: nil, characters: ch,
                                   charactersIgnoringModifiers: ch, isARepeat: false, keyCode: keypad ? 76 : 36)!
        panel.sendEvent(key)
    }
    let remove = descendants(of: root).compactMap { $0 as? NSButton }.first { $0.toolTip == "Delete account" }!
    pressFocusedReturn(remove, keypad: true)
    let overlay = descendants(of: root).first { $0.accessibilityLabel() == "Delete account?" }!
    let cancel = descendants(of: overlay).compactMap { $0 as? NSButton }.first { $0.title == "Cancel" }!
    panel.layoutIfNeeded()
    precondition(abs(cancel.convert(cancel.bounds, to: root).width - cancel.bounds.width * 1.1) < 1)
    pressFocusedReturn(cancel, keypad: false)
    precondition(overlay.superview == nil && !panel.isVisible)
    precondition(zoomKey("-") && NativeZoom.factor == 1)
    precondition(zoomKey("+", modifiers: [.command, .shift]) && zoomKey("0") && NativeZoom.factor == 1)
    precondition(zoomKey("=", modifiers: [.command, .option]) && NativeZoom.factor == 1.1)
    precondition(zoomKey("−") && NativeZoom.factor == 1)
    precondition(zoomKey("=", modifiers: [.command, .control]) && NativeZoom.factor == 1.1)
    precondition(zoomKey(")", modifiers: [.command, .shift], code: 29) && NativeZoom.factor == 1)
    checkRow(short)
    NativeCore.didLoadConfig?(config(long))
    let wide = root.bounds.width
    precondition(wide > 500)
    checkRow(long)
    func select(_ tab: Int) {
        let tabs = descendants(of: root).compactMap { $0 as? NSSegmentedControl }.first { $0.label(forSegment: 0) == "Accounts" }!
        tabs.selectedSegment = tab
        precondition(app.sendAction(tabs.action!, to: tabs.target, from: tabs))
        panel.layoutIfNeeded()
        root.layoutSubtreeIfNeeded()
    }
    select(1)
    precondition(root.bounds.width == wide, "Settings changed the shared window width from \(wide) to \(root.bounds.width), frame \(panel.frame), constraints \(panel.contentMinSize) and \(panel.contentMaxSize)")
    NativeCore.didLoadConfig?(config(short))
    precondition(root.bounds.width == 500, "A shorter email did not resize Settings")
    precondition(controller.handle(["event": "mode", "mode": "panel:100,200,22,20,0,0,460,400"]))
    select(0)
    precondition(panel.frame.width == 448 && !panel.isVisible, "Anchored width should respect the visible screen")

    // Even fewer than five accounts must scroll when the screen clips the panel.
    let accounts = (1...3).map { ["id": "short-\($0)", "username": "\($0)@example.test"] }
    NativeCore.didLoadConfig?(["accounts": accounts, "settings": [:], "_storageReady": true])
    precondition(controller.handle(["event": "mode", "mode": "panel:100,170,22,20,0,0,460,170"]))
    panel.layoutIfNeeded()
    root.layoutSubtreeIfNeeded()
    let scroll = descendants(of: root).compactMap { $0 as? NSScrollView }.first!
    let rows = scroll.documentView!
    let last = descendants(of: rows).compactMap { $0 as? NSTextField }.first { $0.stringValue == "3@example.test" }!
    let lastFrame = last.convert(last.bounds, to: rows)
    precondition(scroll.hasVerticalScroller && scroll.documentVisibleRect.height < rows.bounds.height,
                 "Expected scrollable rows in short panel: window \(panel.frame), root \(root.bounds), clip \(scroll.documentVisibleRect), table \(rows.bounds), scroller \(scroll.hasVerticalScroller)")
    last.scrollToVisible(last.bounds)
    precondition(scroll.documentVisibleRect.contains(lastFrame), "The last account is unreachable on a short screen")
    precondition(root.bounds.contains(scroll.convert(scroll.bounds, to: root)), "The scrolling area extends outside the window")
    precondition(controller.handle(["event": "mode", "mode": "panel:100,600,22,20,0,0,460,600"]))
    select(0)
    precondition(!scroll.hasVerticalScroller && scroll.documentVisibleRect.contains(lastFrame))
    let reason = "Account changes are unavailable because the monitor could not confirm the current configuration. Restart the app before changing accounts again."
    NativeCore.didLoadConfig?(["accounts": accounts, "settings": [:], "_storageReady": false, "_storageReason": reason])
    for screenWidth in [340, 680, 350] {
        precondition(controller.handle(["event": "mode", "mode": "panel:100,600,22,20,0,0,\(screenWidth),600"]))
        select(0)
        let notice = descendants(of: root).compactMap { $0 as? NSTextField }.first { $0.stringValue == reason }!
        let textHeight = notice.cell!.cellSize(forBounds: NSRect(x: 0, y: 0, width: notice.bounds.width, height: 1000)).height
        precondition(notice.bounds.height >= textHeight,
                     "The storage recovery instructions need \(textHeight) points at width \(notice.bounds.width), got \(notice.bounds.height)")
        precondition(!scroll.hasVerticalScroller && root.bounds.contains(notice.convert(notice.bounds, to: root)))
    }
    NativeCore.didLoadConfig?(["accounts": accounts, "settings": [:], "_storageReady": true])
    controller.installMenu()
    let about = app.mainMenu!.items[0].submenu!.items[0]
    precondition(about.target === controller && about.action != nil, "About must open the same product panel as the tray")
    precondition(app.sendAction(about.action!, to: about.target, from: about) && aboutRequests == 1)
}

private func verifyCloseDuringCancelledLookup(in app: NSApplication) {
    let record: [String: Any] = ["id": "lookup-fixture", "username": "lookup@example.test",
                                 "vm_target": "Desk", "vm_profile": "Work", "vm_device_id": "workspace:test",
                                 "reconnect_locked_vm": false, "has_saved_password": true]
    let config: [String: Any] = ["accounts": [record], "settings": [:], "_storageReady": true]
    var presentedEditor: NSWindowController?
    let accounts = AccountsController(config: config) { presentedEditor = $0 }
    let title = "Offscreen close during Remote PC lookup"
    let controller = NativePanel(["title": title, "mode": "window", "config": config,
                                 "status": ["known": true, "accessibility": true]],
                                 timing: fixtureTiming, accountList: accounts)
    controller.prepareContent()
    let panel = app.windows.first { $0.title == title }!
    let edit = descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.toolTip == "Edit account" }!
    precondition(app.sendAction(edit.action!, to: edit.target, from: edit))
    precondition(lookupStarted.wait(timeout: .now() + 3) == .success && selectedLookup != nil)
    let editor = presentedEditor!.window!
    let address = descendants(of: editor.contentView!).compactMap { $0 as? NSTextField }.first { $0.stringValue == "No address" }!
    precondition(!editor.isVisible && !panel.isVisible)
    editor.close()
    precondition(selectedLookup == nil && accounts.canLaunchShortcut, "Closing the editor must cancel its lookup")
    precondition(!controller.windowShouldClose(panel))
    // A still-draining Close can be cancelled by a mode request. A completed Close rejects it.
    precondition(!controller.handle(["event": "mode", "mode": "window"]),
                 "A cancelled Remote PC lookup kept the normal window alive")
    var callbackFinished = false
    let originalShortcutUpdate = NativeCore.shortcutsChanged
    NativeCore.shortcutsChanged = { originalShortcutUpdate(); callbackFinished = true }
    releaseLookup.signal()
    waitUntil("The cancelled lookup returned on the main thread") { callbackFinished }
    NativeCore.shortcutsChanged = originalShortcutUpdate
    precondition(address.stringValue == "No address" && !editor.isVisible && !panel.isVisible)
    NativeCore.cancelDrain()
}

private func verifyQuitClosesDraftWhileWriteDrains(in app: NSApplication) {
    let record: [String: Any] = ["id": "quit-fixture", "username": "quit@example.test",
                                 "vm_target": "Desk", "vm_profile": "Work", "vm_device_id": "workspace:test",
                                 "reconnect_locked_vm": false]
    let config: [String: Any] = ["accounts": [record], "settings": [:], "_storageReady": true]
    for requestFromMenu in [true, false] {
        var draft: NSWindowController?
        let accounts = AccountsController(config: config) { draft = $0 }
        let title = "Offscreen Quit during editor lookup \(requestFromMenu)"
        let owner = NativePanel(["title": title, "mode": "panel:100,850,22,20,0,0,900,850",
                                 "config": config, "status": ["accessibility": true]],
                                timing: fixtureTiming, accountList: accounts)
        owner.prepareContent()
        let panel = app.windows.first { $0.title == title }!
        let edit = descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.toolTip == "Edit account" }!
        precondition(app.sendAction(edit.action!, to: edit.target, from: edit))
        precondition(lookupStarted.wait(timeout: .now() + 3) == .success)
        let editor = draft!.window!
        let password = descendants(of: editor.contentView!).compactMap { $0 as? NSSecureTextField }.first!
        password.stringValue = "fixture"
        precondition(selectedLookup != nil && !accounts.canRegisterShortcuts)
        precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write"]) { _ in })
        panel.alphaValue = 0
        panel.orderBack(nil)
        precondition(panel.isVisible && !panel.isKeyWindow)
        let blur = Notification(name: NSWindow.didResignKeyNotification, object: panel)
        if requestFromMenu {
            owner.windowDidResignKey(blur)
            precondition(owner.applicationShouldTerminate(app) == .terminateLater)
        } else {
            precondition(owner.handle(["event": "exit"]))
            owner.windowDidResignKey(blur)
        }
        precondition(NativeCore.pendingConfigWrites == 1 && NativeCore.closing)
        precondition(selectedLookup == nil && accounts.canRegisterShortcuts && !shortcutsRegistered
                     && waal_native_password_length(password) == 0,
                     "Quit must dispose of the draft and its lookup while accepted writes finish")
        let update = NativeCore.shortcutsChanged
        var lookupFinished = false
        NativeCore.shortcutsChanged = { update(); lookupFinished = true }
        releaseLookup.signal()
        waitUntil("Cancelled lookup returned during Quit") { lookupFinished }
        precondition(panel.isVisible, "Focus loss must leave the panel visible while Quit finishes its write")
        NativeCore.shortcutsChanged = update
        releasePermissionWrite.signal()
        waitUntil("Quit waited for the already accepted write") { NativeCore.pending == 0 }
        precondition(!panel.isVisible && !editor.isVisible)
        NativeCore.cancelDrain()
    }
}

private func verifyDraftAndPhoneNavigation(in app: NSApplication) {
    var editorWindows: [NSWindow] = []
    let config: [String: Any] = ["accounts": [], "settings": [:], "_storageReady": true]
    let accounts = AccountsController(config: config) { editor in
        let window = editor.window!
        precondition(!window.isVisible)
        editorWindows.append(window)
    }
    let controller = NativePanel(["title": "Offscreen draft and phone", "mode": "window", "config": config,
                                  "status": ["known": true, "stop": false, "accessibility": true]],
                                 timing: fixtureTiming, accountList: accounts)
    controller.prepareContent()
    let panel = app.windows.first { $0.title == "Offscreen draft and phone" }!
    func panelViews() -> [NSView] { descendants(of: panel.contentView!) }
    func button(_ title: String, in views: [NSView]) -> NSButton? {
        views.compactMap { $0 as? NSButton }.first { $0.title == title }
    }
    func act(_ control: NSControl) {
        precondition(control.isEnabled)
        precondition(app.sendAction(control.action!, to: control.target, from: control))
    }
    func segments(_ label: String) -> NSSegmentedControl {
        panelViews().compactMap { $0 as? NSSegmentedControl }.first {
            (0..<$0.segmentCount).map($0.label(forSegment:)).contains(label)
        }!
    }
    func select(_ title: String) {
        let picker = segments(title)
        let index = (0..<picker.segmentCount).first { picker.label(forSegment: $0) == title }!
        picker.selectedSegment = index
        act(picker)
    }
    func selectPhoneSettings() {
        select("Settings")
        let sections = segments("2FA")
        if sections.label(forSegment: sections.selectedSegment) != "2FA" { select("2FA") }
        waitUntil("2FA device row refreshed") { button("Sign-in details…", in: panelViews()) != nil }
    }
    func openWizard() {
        selectPhoneSettings()
        act(button("Sign-in details…", in: panelViews())!)
        precondition(panelViews().compactMap { $0 as? NSTextField }.contains { $0.stringValue == "iPhone sign-in" })
    }

    selectPhoneSettings()
    // A click detaches the whole page. Its button receives no mouseExited before
    // we return from the other page with the pointer still on that page's action.
    for title in ["Sign-in details…", "Back to Settings", "Sign-in details…", "Back to Settings"] {
        panel.contentView!.layoutSubtreeIfNeeded()
        let action = button(title, in: panelViews())!
        func fillBrightness() -> CGFloat {
            let bitmap = action.bitmapImageRepForCachingDisplay(in: action.bounds)!
            action.cacheDisplay(in: action.bounds, to: bitmap)
            let color = bitmap.colorAt(x: 5, y: bitmap.pixelsHigh / 2)!.usingColorSpace(.sRGB)!
            return (color.redComponent + color.greenComponent + color.blueComponent) / 3
        }
        let idle = fillBrightness()
        precondition(idle > 0.99, "\(title) retained its highlight after navigation")
        let point = action.convert(NSPoint(x: action.bounds.midX, y: action.bounds.midY), to: nil)
        let entered = NSEvent.enterExitEvent(with: .mouseEntered, location: point, modifierFlags: [], timestamp: 1,
            windowNumber: panel.windowNumber, context: nil, eventNumber: 1, trackingNumber: 0, userData: nil)!
        action.mouseEntered(with: entered)
        precondition(fillBrightness() == idle, "A queued enter must not highlight \(title) in an inactive panel")
        func click(_ type: NSEvent.EventType, at time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
                windowNumber: panel.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        action.mouseDown(with: click(.leftMouseDown, at: 1))
        let pressed = fillBrightness()
        precondition(pressed != idle, "\(title) should show press feedback")
        action.mouseUp(with: click(.leftMouseUp, at: 1.1))
        precondition(action.window == nil && !panel.isVisible && !panel.isKeyWindow)
    }
    select("Accounts")

    for (index, action) in ["Save", "Cancel"].enumerated() {
        let add = panelViews().compactMap { $0 as? NSButton }.first {
            $0.identifier?.rawValue == "addAccount"
        }!
        act(add)
        precondition(editorWindows.count == index + 1 && !accounts.canLaunchShortcut)
        let editor = editorWindows[index]
        let fields = descendants(of: editor.contentView!)
        let email = fields.compactMap { $0 as? NSTextField }.first { $0.accessibilityLabel() == "Email" }!
        let address = "draft-\(index)@example.test"
        email.stringValue = address
        openWizard()
        precondition(editor.contentView != nil && email.stringValue == address && !accounts.canLaunchShortcut)
        act(button("Back to Settings", in: panelViews())!)
        let sections = segments("2FA")
        precondition(sections.label(forSegment: sections.selectedSegment) == "2FA")
        select("Accounts")
        precondition(editorWindows.count == index + 1 && email.stringValue == address)
        act(button(action, in: fields)!)
        waitUntil("The original account draft closed") { accounts.canLaunchShortcut && NativeCore.pending == 0 }
        precondition(!panel.isVisible && !editor.isVisible)
    }
    responsesLock.lock()
    precondition(savedDrafts == ["draft-0@example.test"])
    responsesLock.unlock()

    openWizard()
    precondition(!controller.windowShouldClose(panel))
    precondition(NativeCore.closing)
    responsesLock.lock()
    precondition(cleanupTicks == 2 && !finishedPhoneCleanup)
    responsesLock.unlock()
    waitUntil("Window close kept the wizard timer alive through pending phone cleanup") {
        responsesLock.lock()
        defer { responsesLock.unlock() }
        return finishedPhoneCleanup
    }
    precondition(!panel.isVisible && editorWindows.allSatisfy { !$0.isVisible })
}

private func verifyStatusItemAfterRepeatedBlur(in app: NSApplication) {
    let title = "Offscreen status item after focus changes"
    let owner = NativePanel(["title": title, "mode": "panel:100,700,24,22,0,0,900,700",
                             "config": ["accounts": [], "_storageReady": true],
                             "status": ["accessibility": true]], timing: fixtureTiming)
    owner.prepareContent()
    let panel = app.windows.first { $0.title == title }!
    panel.alphaValue = 0
    panel.ignoresMouseEvents = true
    panel.orderBack(nil)
    precondition(panel.isVisible && !panel.isKeyWindow)
    // Reproduce AppKit notifications locally. The last press hit the status item,
    // so its release must be the one event that dismisses the panel.
    owner.dismissPanelOnBlur(press: 810, leftPressLocation: nil)
    owner.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification, object: panel))
    owner.dismissPanelOnBlur(press: 811, leftPressLocation: NSPoint(x: 110, y: 705))
    var handled = false
    DispatchQueue.main.async { handled = true }
    waitUntil("Queued focus-loss handlers finished") { handled }
    precondition(panel.isVisible, "The earlier blur hid the panel before the latest status-item release")
    precondition(owner.handle(["event": "toggle", "press": UInt64(811)]))
    precondition(!panel.isVisible && !panel.isKeyWindow)

    // A supervisor mode refresh updates the icon's coordinates without requesting
    // that the panel become visible. Preserve the earlier outside press.
    panel.orderBack(nil)
    owner.dismissPanelOnBlur(press: 812, leftPressLocation: NSPoint(x: 80, y: 630))
    precondition(owner.handle(["event": "mode", "mode": "panel:130,700,24,22,0,0,900,700"]))
    handled = false
    DispatchQueue.main.async { handled = true }
    waitUntil("The blur pending during the geometry refresh was processed") { handled }
    precondition(!panel.isVisible && !panel.isKeyWindow, "Updating the anchor kept an unfocused panel visible")
    precondition(owner.handle(["event": "toggle", "press": UInt64(812)]) && !panel.isVisible,
                 "The release of the outside press must be consumed exactly once")
}

private func verifyCloseCommands(in app: NSApplication) {
    func window(_ title: String) -> (NativePanel, NSWindow) {
        let owner = NativePanel(["title": title, "mode": "window", "config": ["accounts": [], "_storageReady": true],
                                 "status": ["known": true, "stop": false, "accessibility": true]], timing: fixtureTiming)
        owner.prepareContent()
        return (owner, app.windows.first { $0.title == title }!)
    }
    func startWrite() {
        // The bridge can reply on its worker, but completion needs the main run loop.
        precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "fixture", "enabled": true]) { _ in })
    }
    let (converting, convertingWindow) = window("Offscreen Close during full-screen exit")
    var exits = 0
    for x in [100, 200] {
        // Hold the Space transition entirely inside the fixture.
        converting.deferPanelUntilFullScreenExit("panel:\(x),700,22,20,0,0,900,700") { exits += 1 }
    }
    precondition(exits == 1 && !convertingWindow.isVisible)
    precondition(!converting.windowShouldClose(convertingWindow) && !NativeCore.closing,
                 "Closing a pending menu-bar panel must keep the UI process alive")
    converting.windowDidExitFullScreen(Notification(name: NSWindow.didExitFullScreenNotification, object: convertingWindow))
    precondition(!convertingWindow.isVisible && !convertingWindow.styleMask.contains(.titled))

    let (reopener, reopenPanel) = window("Offscreen Finder reopen")
    reopener.installMenu()
    let file = app.mainMenu!.item(withTitle: "File")!.submenu!
    let close = file.item(withTitle: "Close Window")!
    precondition(app.keyWindow == nil && !reopenPanel.isVisible)
    file.update()
    precondition(!close.isEnabled, "Close Window needs an active window to receive the command")
    _ = app.sendAction(close.action!, to: close.target, from: close)
    precondition(!NativeCore.closing, "A stale Close Window action must not shut down a hidden account window")
    for visible in [false, true] {
        precondition(!reopener.applicationShouldHandleReopen(app, hasVisibleWindows: visible),
                     "The supervisor owns this activation, so AppKit must skip its default reopen")
    }
    waitUntil("Finder reopen forwarded both activations exactly once") {
        responsesLock.lock()
        defer { responsesLock.unlock() }
        return systemActions.filter { $0 == "reopen" }.count == 2 && NativeCore.pending == 0
    }
    responsesLock.lock()
    systemActions.removeAll { $0 == "reopen" }
    responsesLock.unlock()
    precondition(!reopenPanel.isVisible && !reopenPanel.isKeyWindow)
    let (menu, panel) = window("Offscreen deferred Close and menu click")
    panel.alphaValue = 0
    panel.setFrameOrigin(NSPoint(x: -10000, y: -10000))
    panel.orderBack(nil)
    precondition(panel.isVisible && !panel.isKeyWindow)
    startWrite()
    precondition(!menu.windowShouldClose(panel) && NativeCore.closing)
    precondition(menu.handle(["event": "toggle", "press": UInt64(84)]))
    precondition(!panel.isVisible && !NativeCore.closing, "The status item should dismiss the window and cancel its pending Close")
    waitUntil("The accepted write completed after the panel was hidden") { NativeCore.pending == 0 }
    precondition(!NativeCore.closing)

    startWrite()
    precondition(!menu.windowShouldClose(panel) && NativeCore.closing)
    precondition(menu.handle(["event": "exit"]))
    precondition(!menu.handle(["event": "toggle", "press": UInt64(85)]), "A status-item click cancelled Quit")
    waitUntil("Quit drained its accepted write") { NativeCore.pending == 0 }
    NativeCore.cancelDrain()

    let (waiting, waitingWindow) = window("Offscreen Stop while Close drains a write")
    let control = descendants(of: waitingWindow.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    precondition(app.sendAction(control.action!, to: control.target, from: control))
    waitUntil("Monitor started before closing") { NativeCore.pending == 0 && control.title == "Stop" }
    precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write", "enabled": true]) { _ in })
    precondition(!waiting.windowShouldClose(waitingWindow) && NativeCore.closing)
    let beforeStop = receivedCommands().count
    precondition(control.isEnabled && app.sendAction(control.action!, to: control.target, from: control))
    waitUntil("Stop reached Monitor while the account write was still pending") {
        let issued = receivedCommands()
        return issued.count == beforeStop + 1 && issued.last == true && control.title == "Start"
    }
    precondition(NativeCore.closing)
    releasePermissionWrite.signal()
    waitUntil("Close finished after its write") { NativeCore.pending == 0 }
    NativeCore.cancelDrain()

    for waitForRetry in [false, true] {
        let (owner, window) = window("Offscreen Close during Monitor \(waitForRetry)")
        let button = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
        responsesLock.lock()
        loseNextAcknowledgement = waitForRetry
        responsesLock.unlock()
        precondition(app.sendAction(button.action!, to: button.target, from: button))
        if waitForRetry {
            waitUntil("The standalone safety retry was scheduled") {
                NativeCore.pending == 0 && descendants(of: window.contentView!).compactMap { $0 as? NSTextField }
                    .contains { $0.stringValue == "Waiting for Stop" }
            }
        } else {
            precondition(NativeCore.pending > 0)
        }
        precondition(!owner.windowShouldClose(window))
        precondition(!owner.handle(["event": "mode", "mode": "window"]), "Monitor control kept the normal window alive")
        waitUntil("The Monitor bridge completed") { NativeCore.pending == 0 }
        precondition(!window.isVisible)
        NativeCore.cancelDrain()
    }
}

private func verifyDesktopFailurePresentation(in app: NSApplication) {
    for retryShortcut in [false, true] {
        let title = "Offscreen desktop result \(retryShortcut)"
        let chord: [String: Any] = ["key": "D", "modifiers": 2]
        let account: [String: Any] = ["id": "failing-desktop", "username": "desktop@example.test",
            "vm_target": "Fixture", "vm_profile": "Work", "desktop_shortcut": chord]
        let config: [String: Any] = ["accounts": [account], "settings": [:], "_storageReady": true]
        var exposed = true
        let accounts = AccountsController(config: config)
        let owner = NativePanel(["title": title, "mode": "window", "config": config,
                                 "status": ["known": true, "accessibility": true]],
                                timing: fixtureTiming, accountList: accounts, windowIsExposed: { _ in exposed })
        owner.prepareContent()
        let window = app.windows.first { $0.title == title }!
        let root = window.contentView!
        window.alphaValue = 0
        window.setFrameOrigin(NSPoint(x: -10000, y: -10000))
        window.orderBack(nil)
        defer { window.orderOut(nil) }
        let tabs = descendants(of: root).compactMap { $0 as? NSSegmentedControl }
            .first { $0.label(forSegment: 0) == "Accounts" }!
        func select(_ tab: Int) {
            tabs.selectedSegment = tab
            precondition(app.sendAction(tabs.action!, to: tabs.target, from: tabs))
        }
        func hasFailure() -> Bool {
            descendants(of: root).compactMap { $0 as? NSTextField }.contains {
                $0.stringValue == "The fixture desktop is unavailable." && !$0.isHiddenOrHasHiddenAncestor
            }
        }
        let enter = descendants(of: root).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == "Open desktop" }!
        precondition(app.sendAction(enter.action!, to: enter.target, from: enter))
        select(1)
        finishFixtureDesktopLaunch()
        waitUntil("The failed desktop launch finished in Settings") { accounts.canLaunchShortcut }
        precondition(!hasFailure(), "A desktop failure was consumed by Settings before Accounts could show it")
        RunLoop.main.run(until: Date().addingTimeInterval(fixtureTiming.notice * 1.5))
        if retryShortcut {
            precondition(owner.handle(["event": "shortcut", "id": "removed", "chord": chord]))
            precondition(!hasFailure(), "A stale shortcut cannot consume a desktop result")
            precondition(owner.handle(["event": "shortcut", "id": "fixture-desktop", "chord": chord]))
            precondition(hasFailure(), "An accepted shortcut must surface the previous failure")
            finishFixtureDesktopLaunch()
            waitUntil("The desktop retry completed") { accounts.canLaunchShortcut }
        } else {
            exposed = false
            select(0)
            precondition(!hasFailure())
            exposed = true
            owner.windowDidChangeOcclusionState(Notification(name: NSWindow.didChangeOcclusionStateNotification, object: window))
            precondition(hasFailure(), "Returning to Accounts must reveal the deferred desktop error")
        }
        precondition(!window.isKeyWindow)
    }
}

private func verifyShortcutOwnership(in app: NSApplication) {
    let title = "Offscreen shortcut ownership"
    let chord: [String: Any] = ["key": "A", "modifiers": 1]
    let account: [String: Any] = ["id": "fixture-desktop", "username": "shortcut@example.test", "enabled": true,
                                   "vm_target": "Fixture desktop", "vm_profile": "Fixture profile", "desktop_shortcut": chord]
    let other: [String: Any] = ["id": "fixture-delete", "username": "other@example.test", "enabled": false]
    let disabled: [String: Any] = ["id": "fixture-enable", "username": "enable@example.test", "enabled": false]
    let config: [String: Any] = ["accounts": [account, other, disabled], "settings": [:], "_storageReady": true]
    let accounts = AccountsController(config: config)
    let owner = NativePanel(["title": title, "mode": "window", "config": config,
                             "status": ["accessibility": false]], timing: fixtureTiming, accountList: accounts)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let shortcut: [String: Any] = ["event": "shortcut", "id": "fixture-desktop", "chord": chord]
    precondition(shortcutsRegistered && !owner.handle(shortcut), "Onboarding owns the configured chord without launching")
    responsesLock.lock()
    let wasTrusted = trusted
    trusted = true
    responsesLock.unlock()
    owner.pollStatus()
    waitUntil("Fixture permission granted") {
        descendants(of: window.contentView!).compactMap { $0 as? NSTextField }.contains { $0.stringValue == "shortcut@example.test" }
    }
    precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write"]) { _ in })
    let deleteRow = descendants(of: window.contentView!).compactMap { $0 as? NSButton }
        .first { $0.identifier?.rawValue == "action.3.fixture-delete" }!
    precondition(app.sendAction(deleteRow.action!, to: deleteRow.target, from: deleteRow))
    precondition(!shortcutsRegistered && !owner.handle(shortcut))
    let confirm = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Delete" }!
    precondition(app.sendAction(confirm.action!, to: confirm.target, from: confirm))
    precondition(NativeCore.pendingConfigWrites == 2 && shortcutsRegistered && owner.handle(shortcut),
                 "A Delete queued behind a toggle must leave the account shortcut usable")
    finishFixtureDesktopLaunch()
    waitUntil("Mock desktop launch finished during the toggle") { accounts.canLaunchShortcut }
    func enableAccount() {
        let toggle = descendants(of: window.contentView!).compactMap { $0 as? NativeSwitch }
            .first { $0.identifier?.rawValue == "fixture-enable" }!
        toggle.state = .on
        precondition(app.sendAction(toggle.action!, to: toggle.target, from: toggle))
        NativeCore.flushAccountToggles()
    }
    enableAccount()
    precondition(eagerEnableChecks == 0 && NativeCore.pendingConfigWrites == 3,
                 "A preceding queued Delete defers enable validation to the worker")
    releasePermissionWrite.signal()
    waitUntil("Active Delete reserved the shortcuts") { NativeCore.pendingConfigWrites == 2 && !shortcutsRegistered }
    precondition(!accounts.canRegisterShortcuts && !owner.handle(shortcut))
    releaseShortcutDelete.signal()
    waitUntil("Delete released the shortcut") { NativeCore.pendingConfigWrites == 0 && shortcutsRegistered }
    enableAccount()
    precondition(eagerEnableChecks == 1 && NativeCore.pendingConfigWrites == 0,
                 "After the Delete and toggle finish, enable validation must run before dispatch")
    var readOnly = config
    readOnly["_storageReady"] = false
    readOnly["_automationReady"] = true
    readOnly["_storageReason"] = "Cannot save changes."
    NativeCore.didLoadConfig?(readOnly)
    precondition(owner.handle(shortcut))
    precondition(shortcutsRegistered && !owner.handle(shortcut), "A second key press must not escape to another app or launch twice")
    finishFixtureDesktopLaunch()
    waitUntil("Double-click suppression ended") { accounts.canLaunchShortcut }
    precondition(shortcutsRegistered)
    precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write", "enabled": true]) { _ in })
    precondition(!owner.windowShouldClose(window) && NativeCore.closing && shortcutsRegistered)
    precondition(owner.handle(shortcut))
    precondition(NativeCore.closing && !accounts.canLaunchShortcut, "A key press cannot cancel Close")
    finishFixtureDesktopLaunch()
    precondition(owner.handle(["event": "exit"]) && !shortcutsRegistered && !owner.handle(shortcut))
    releasePermissionWrite.signal()
    waitUntil("Quit drained the accepted write and desktop launch completed") {
        NativeCore.pending == 0 && accounts.canLaunchShortcut
    }
    NativeCore.cancelDrain()
    responsesLock.lock()
    trusted = wasTrusted
    responsesLock.unlock()
    precondition(!window.isVisible)
}

private func verifyManualStopPreservesRetry(in app: NSApplication) {
    let timing = PanelTiming(statusPoll: 30, notice: 3, accessibilityGrant: 5, initialRetry: 1, maximumRetry: 4)
    let title = "Offscreen manual Stop during recovery"
    let owner = NativePanel(["title": title, "status": ["accessibility": false],
                             "config": ["accounts": [], "_storageReady": true]], timing: timing)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let monitor = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    let previousCount = receivedCommands().count
    for count in 1...2 {
        responsesLock.lock(); loseNextAcknowledgement = true; responsesLock.unlock()
        precondition(app.sendAction(monitor.action!, to: monitor.target, from: monitor))
        waitUntil("A failed command left a Stop request available") {
            NativeCore.pending == 0 && receivedCommands().count == previousCount + count && monitor.title == "Stop"
        }
    }
    waitUntil("An explicit Stop postponed the already scheduled safety retry", within: 1.6) {
        NativeCore.pending == 0 && receivedCommands().count == previousCount + 3
    }
    precondition(Array(receivedCommands().suffix(3)) == [false, true, true] && monitor.title == "Start")
    withExtendedLifetime(owner) { precondition(!window.isVisible) }
}

private func verifyStopAfterRejectedStart(in app: NSApplication) {
    let title = "Offscreen Monitor Start rejected during storage recovery"
    let owner = NativePanel(["title": title, "status": ["accessibility": true],
                             "config": ["accounts": [], "_storageReady": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let button = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    let previousCount = receivedCommands().count
    responsesLock.lock()
    rejectNextStartBeforeDispatch = true
    responsesLock.unlock()
    precondition(app.sendAction(button.action!, to: button.target, from: button) && button.title == "Stop")
    precondition(app.sendAction(button.action!, to: button.target, from: button) && button.title == "Start")
    waitUntil("Both Monitor requests finished") { NativeCore.pending == 0 }
    precondition(Array(receivedCommands().dropFirst(previousCount)) == [false, true],
                 "Rejecting Start during its final storage check discarded the subsequent explicit Stop")
    precondition(button.title == "Start" && !window.isVisible)
}

private func verifyReadOnlySettingsAndMonitor(in app: NSApplication) {
    let title = "Offscreen read-only settings and Monitor"
    var config: [String: Any] = ["accounts": [], "settings": [:], "_storageReady": false,
                                  "_storageReason": "Saving is unavailable.", "_automationReady": true]
    let owner = NativePanel(["title": title, "config": config, "status": ["accessibility": true]],
                            timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let buttons = descendants(of: window.contentView!).compactMap { $0 as? NSButton }
    let monitor = buttons.first { $0.title == "Start" }!
    let add = buttons.first { $0.title == "Add Account" }!
    precondition(!add.isEnabled && shortcutsRegistered,
                 "A failed settings acknowledgement blocks edits while existing shortcuts remain registered")
    let before = receivedCommands().count
    for expected in ["Stop", "Start"] {
        precondition(app.sendAction(monitor.action!, to: monitor.target, from: monitor))
        waitUntil("Read-only settings allow Monitor control") { NativeCore.pending == 0 && monitor.title == expected }
    }
    config["_automationReady"] = false
    NativeCore.didLoadConfig?(config)
    precondition(!shortcutsRegistered)
    precondition(app.sendAction(monitor.action!, to: monitor.target, from: monitor))
    precondition(monitor.title == "Start" && NativeCore.pending == 0 && receivedCommands().count == before + 2,
                 "Storage recovery prevents the Start request")
    precondition(!window.isVisible)
    responsesLock.lock()
    commands.removeLast(2)
    responsesLock.unlock()
}

private func verifyStaleStatusAfterMonitorChange(in app: NSApplication) {
    let title = "Offscreen status superseded by a Monitor command"
    let owner = NativePanel(["title": title, "mode": "window", "config": ["accounts": [], "_storageReady": true],
                             "status": ["known": true, "stop": false, "accessibility": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    func buttons() -> [NSButton] { descendants(of: window.contentView!).compactMap { $0 as? NSButton } }
    let start = buttons().first { $0.title == "Start" }!
    responsesLock.lock()
    holdNextStatus = true
    responsesLock.unlock()
    owner.pollStatus()
    precondition(heldStatusStarted.wait(timeout: .now() + 3) == .success)
    precondition(app.sendAction(start.action!, to: start.target, from: start))
    waitUntil("Start acknowledgement arrived before the old status") { NativeCore.pending == 0 && start.title == "Stop" }
    releaseHeldStatus.signal()
    // This barrier is on the same queue as the suspended status request.
    var drained = false
    NativeCore.request(["op": "status"]) { _ in drained = true }
    waitUntil("The superseded reply was delivered") { drained }
    precondition(buttons().contains { $0.title == "Add Account" },
                 "A pre-acknowledgement status must not take the user back to Accessibility onboarding")
    owner.pollStatus()
    waitUntil("A fresh permission revocation is still applied") {
        buttons().contains { $0.title == "Request Accessibility Access" }
    }
    precondition(!window.isVisible)
    responsesLock.lock()
    commands.removeAll()
    responsesLock.unlock()
}

private func verifyFirstMonitorPoll(in app: NSApplication) {
    responsesLock.lock()
    let previous = externalStop
    externalStop = true
    responsesLock.unlock()
    defer { responsesLock.lock(); externalStop = previous; responsesLock.unlock() }
    let timing = PanelTiming(statusPoll: 30, notice: 3, accessibilityGrant: 5, initialRetry: 1, maximumRetry: 4)
    let title = "Offscreen first Monitor read"
    let owner = NativePanel(["title": title, "status": ["accessibility": false],
                             "config": ["accounts": [], "settings": [:], "_storageReady": true]], timing: timing)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let monitor = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    owner.startStatusPolling()
    waitUntil("The first Monitor read waited for the repeat interval", within: 1) { monitor.title == "Stop" }
    precondition(!window.isVisible)
}

private func verifyNearbyPanelActions(in app: NSApplication) {
    let config: [String: Any] = ["accounts": [], "settings": [:], "_storageReady": true]
    var editor: NSWindowController?
    let accounts = AccountsController(config: config) { editor = $0 }
    let owner = NativePanel(["title": "Offscreen nearby controls", "status": ["accessibility": true],
                             "config": config], timing: fixtureTiming, accountList: accounts)
    owner.prepareContent()
    let window = app.windows.first { $0.title == "Offscreen nearby controls" }!
    window.layoutIfNeeded()
    func hit(_ control: NSControl, _ local: NSPoint) -> NSView? {
        let root = control.window!.contentView!
        root.layoutSubtreeIfNeeded()
        return root.hitTest(control.convert(local, to: root.superview))
    }
    func right(_ button: NSControl, _ offset: CGFloat) -> NSPoint {
        NSPoint(x: button.bounds.maxX + offset, y: button.bounds.midY)
    }
    let root = window.contentView!
    let monitor = descendants(of: root).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    precondition(hit(monitor, right(monitor, 5)) === monitor && hit(monitor, right(monitor, 6)) !== monitor,
                 "Monitor must accept a click up to five logical points beyond its tile")
    let add = descendants(of: root).compactMap { $0 as? NSButton }.first { $0.title == "Add Account" }!
    precondition(hit(add, right(add, 3)) === add)
    add.isEnabled = false
    precondition(hit(add, right(add, 3)) !== add)
    add.isEnabled = true
    precondition(app.sendAction(add.action!, to: add.target, from: add))
    let draft = editor!.window!
    let cancel = descendants(of: draft.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Cancel" }!
    draft.layoutIfNeeded()
    precondition(hit(cancel, .init(x: cancel.bounds.midX, y: cancel.bounds.maxY + 3)) === cancel,
                 "The editor action must use the same hit radius as the main window")
    editor?.close()

    let tabs = descendants(of: root).compactMap { $0 as? NativeNavigationControl }.first!
    let settings = tabs.cell!.accessibilityChildren()![1] as! NSAccessibilityProtocol
    let frame = tabs.convert(window.convertFromScreen(settings.accessibilityFrame()), from: nil)
    let margin = NSPoint(x: frame.midX, y: tabs.bounds.maxY + 1)
    precondition(hit(tabs, margin) === tabs)
    func event(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(with: type, location: tabs.convert(margin, to: nil), modifierFlags: [], timestamp: 1,
                           windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    tabs.mouseDown(with: event(.leftMouseDown))
    tabs.mouseUp(with: event(.leftMouseUp))
    precondition(tabs.selectedSegment == 1, "An external click should select the nearest enabled segment")
    root.layoutSubtreeIfNeeded()
    let toggle = descendants(of: root).compactMap { $0 as? NativeSwitch }.first!
    precondition(hit(toggle, .init(x: -3, y: toggle.bounds.midY)) === toggle,
                 "The Settings switch must accept a nearby click in the row gap")
    let caption = descendants(of: root).compactMap { $0 as? NSTextField }.first { $0.stringValue == toggle.accessibilityLabel() }!
    precondition(hit(caption, .init(x: caption.bounds.midX, y: caption.bounds.midY)) === caption)
    withExtendedLifetime(owner) { precondition(!window.isVisible && !window.isKeyWindow) }
}

private func verifyMonitorHitTarget(in app: NSApplication) {
    let title = "Offscreen Monitor hit area"
    let owner = NativePanel(["title": title, "status": ["accessibility": true],
                             "config": ["accounts": [], "_storageReady": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let button = descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }!
    window.contentView!.layoutSubtreeIfNeeded()
    let target = button.frame
    precondition(target.size == NSSize(width: 72, height: 28), "The Rust Monitor target is 72×28, got \(target.size)")
    func fillBrightness() -> CGFloat {
        let bitmap = button.bitmapImageRepForCachingDisplay(in: button.bounds)!
        button.cacheDisplay(in: button.bounds, to: bitmap)
        let pixel = bitmap.colorAt(x: bitmap.pixelsWide / 12, y: bitmap.pixelsHigh / 2)!.usingColorSpace(.sRGB)!
        return (pixel.redComponent + pixel.greenComponent + pixel.blueComponent) / 3
    }
    let edge = NSPoint(x: 1, y: 1)
    let point = button.convert(edge, to: nil)
    func pointer(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 1,
                           windowNumber: window.windowNumber, context: nil, eventNumber: 1,
                           clickCount: 1, pressure: 1)!
    }
    let hover = NSEvent.enterExitEvent(with: .mouseEntered, location: point, modifierFlags: [], timestamp: 1,
        windowNumber: window.windowNumber, context: nil, eventNumber: 1, trackingNumber: 0, userData: nil)!
    let idle = fillBrightness()
    button.mouseEntered(with: hover)
    let hovered = fillBrightness()
    precondition(hovered < idle)
    let before = receivedCommands().count
    for next in ["Stop", "Start"] {
        precondition(window.contentView!.hitTest(window.contentView!.convert(point, from: nil)) === button)
        button.mouseDown(with: pointer(.leftMouseDown))
        precondition(fillBrightness() < hovered)
        button.mouseUp(with: pointer(.leftMouseUp))
        waitUntil("Monitor applied \(next)") { NativeCore.pending == 0 && button.title == next }
        window.contentView!.layoutSubtreeIfNeeded()
        precondition(button.frame == target, "Changing the label moved the Monitor button")
        precondition(fillBrightness() == hovered)
    }
    responsesLock.lock()
    precondition(Array(commands.dropFirst(before)) == [false, true])
    commands.removeLast(2)
    responsesLock.unlock()
    withExtendedLifetime(owner) { precondition(!window.isVisible && !window.isKeyWindow) }
}

private func verifyPermissionPromptDuringStatusPoll(in app: NSApplication) {
    let title = "Offscreen overlapping permission checks"
    let owner = NativePanel(["title": title, "mode": "window", "status": ["accessibility": false],
                             "config": ["accounts": [], "_storageReady": true]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    func button(_ title: String) -> NSButton? {
        descendants(of: window.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }
    }
    responsesLock.lock()
    holdNextStatus = true
    trusted = false
    externalStop = true
    responsesLock.unlock()
    owner.pollStatus()
    precondition(heldStatusStarted.wait(timeout: .now() + 3) == .success)
    responsesLock.lock(); trusted = true; responsesLock.unlock()
    let request = button("Request Accessibility Access")!
    let settings = button("Open Accessibility Settings")!
    let hiddenTabs = descendants(of: window.contentView!).compactMap { $0 as? NativeNavigationControl }.first!
    let hiddenSettings = hiddenTabs.cell!.accessibilityChildren()![1] as! NSAccessibilityProtocol
    _ = hiddenSettings.accessibilityPerformPress()
    precondition(hiddenTabs.selectedSegment == 0, "Onboarding must ignore a retained background tab")
    precondition(app.sendAction(request.action!, to: request.target, from: request))
    waitUntil("The prompt detected the grant while the old poll was finishing") { button("Add Account") != nil }
    _ = request.cell?.accessibilityPerformPress()
    _ = settings.cell?.accessibilityPerformPress()
    releaseHeldStatus.signal()
    var drained = false
    NativeCore.request(["op": "status"]) { _ in drained = true }
    waitUntil("The earlier poll finished") { drained }
    precondition(button("Add Account") != nil, "An older permission reading reopened Accessibility onboarding")
    precondition(button("Stop") != nil, "The permission prompt discarded an independent Monitor change")

    // Also exercise the reverse order: a slow prompt must not displace a
    // newer grant or overwrite its notice after the normal poll completes.
    responsesLock.lock(); trusted = false; holdNextPermission = true; responsesLock.unlock()
    owner.pollStatus()
    waitUntil("The fresh revocation entered onboarding") { button("Request Accessibility Access") != nil }
    precondition(app.sendAction(request.action!, to: request.target, from: request))
    precondition(heldPermissionStarted.wait(timeout: .now() + 3) == .success)
    responsesLock.lock(); trusted = true; responsesLock.unlock()
    owner.pollStatus()
    waitUntil("The fresh poll detected the grant") { button("Add Account") != nil }
    let shortcutHandler = NativeCore.shortcutsChanged
    var promptDelivered = false
    NativeCore.shortcutsChanged = { shortcutHandler(); promptDelivered = true }
    releaseHeldPermission.signal()
    waitUntil("The older permission prompt finished") { promptDelivered }
    NativeCore.shortcutsChanged = shortcutHandler
    let notices = descendants(of: window.contentView!).compactMap { $0 as? NSTextField }
    precondition(button("Add Account") != nil && notices.contains {
        $0.stringValue == "Accessibility permission granted." && !$0.isHidden
    })
    responsesLock.lock()
    precondition(systemActions.filter { $0.hasPrefix("accessibility.") } == ["accessibility.request", "accessibility.request"],
                 "Buttons from completed onboarding must not reopen the permission prompt or System Settings")
    systemActions.removeAll()
    trusted = false
    externalStop = false
    responsesLock.unlock()
    precondition(!window.isVisible)
}

private func verifyOnboardingWraps(in app: NSApplication) {
    let title = "Offscreen permission buttons at limited width"
    let owner = NativePanel(["title": title, "mode": "panel:200,850,24,24,0,0,315,850",
                             "status": ["accessibility": false]], timing: fixtureTiming)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let root = window.contentView!
    func buttonFrames() -> [NSRect] {
        root.layoutSubtreeIfNeeded()
        let buttons = descendants(of: root).compactMap { $0 as? NSButton }.filter { $0.title.contains("Accessibility") }
        precondition(buttons.count == 2)
        return buttons.map { button in
            let rect = button.convert(button.bounds, to: root)
            precondition(!button.isHiddenOrHasHiddenAncestor && button.bounds.width >= button.intrinsicContentSize.width - 1
                         && root.bounds.contains(rect), "The complete permission button must remain reachable")
            return rect
        }
    }
    let captions = descendants(of: root).compactMap { $0 as? NSTextField }.filter { !$0.stringValue.isEmpty }
    for caption in captions {
        precondition(caption.isSelectable && !caption.isEditable,
                     "Onboarding instructions and the Monitor label must support text selection")
    }
    let path = captions.first { $0.stringValue.hasPrefix("System Settings") }!
    path.selectText(nil)
    let editor = path.currentEditor()!
    editor.selectedRange = NSRange(location: 0, length: 15)
    precondition((editor.string as NSString).substring(with: editor.selectedRange) == "System Settings")
    let narrow = buttonFrames()
    precondition(narrow[0].minY >= narrow[1].maxY)
    precondition(owner.handle(["event": "mode", "mode": "panel:200,850,24,24,0,0,900,850"]))
    owner.windowDidChangeScreen(Notification(name: NSWindow.didChangeScreenNotification, object: window))
    let regular = buttonFrames()
    precondition(regular[0].minY >= regular[1].maxY, "At the default window width the Rust permission buttons wrap")
    precondition(regular.map(\.size) == [NSSize(width: 278, height: 34), NSSize(width: 248, height: 34)])
    precondition(abs(regular[0].minX - 35) < 1 && abs(root.bounds.height - regular[0].maxY - 202) < 1 &&
                 abs(root.bounds.height - regular[1].maxY - 242) < 1,
                 "The Rust permission card places its actions after the 46-point toolbar and the full instructions")
    precondition(path.stringValue == "System Settings -> Privacy & Security -> Accessibility")
    let email = String(repeating: "abc.", count: 13) + "wide@example.test"
    NativeCore.didLoadConfig?(["settings": [:], "accounts": [["id": "wide", "username": email]], "_storageReady": true])
    let wide = buttonFrames()
    precondition(wide[1].minX >= wide[0].maxX && wide[0].midY == wide[1].midY)
    precondition(!window.isVisible)
}

private func verifyEditorOnPermissionLoss(in app: NSApplication) {
    for (minimized, restore) in [(true, true), (true, false), (false, true)] {
        let config: [String: Any] = ["accounts": [], "settings": [:], "_storageReady": true]
        var presentations: [NSWindowController] = []
        let accounts = AccountsController(config: config) { editor in
            presentations.append(editor)
            let window = editor.window!
            window.alphaValue = 0
            window.ignoresMouseEvents = true
            window.setFrameOrigin(NSPoint(x: -10000, y: -10000))
            window.orderBack(nil)
        }
        let title = "Offscreen permission loss, minimized \(minimized), restore \(restore)"
        let owner = NativePanel(["title": title, "config": config, "status": ["accessibility": true]],
                                timing: fixtureTiming, accountList: accounts)
        owner.prepareContent()
        let panel = app.windows.first { $0.title == title }!
        let add = descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Add Account" }!
        precondition(app.sendAction(add.action!, to: add.target, from: add))
        let editor = presentations[0].window!
        let password = descendants(of: editor.contentView!).compactMap { $0 as? NSSecureTextField }.first!
        password.stringValue = "fixture"
        precondition(!editor.isKeyWindow && editor.isVisible)
        if minimized {
            editor.miniaturize(nil)
            waitUntil("The background editor was minimized") { editor.isMiniaturized && !editor.isVisible }
        } else {
            app.hide(nil)
            waitUntil("The editor was hidden with its application") { app.isHidden && !editor.isVisible }
        }
        responsesLock.lock()
        trusted = false
        responsesLock.unlock()
        owner.pollStatus()
        waitUntil("Permission loss entered onboarding") {
            descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.contains { $0.title == "Request Accessibility Access" }
        }
        if !minimized {
            app.unhideWithoutActivation()
            waitUntil("The background test process was unhidden") { !app.isHidden }
        }
        precondition(!editor.isMiniaturized && !editor.isVisible,
                     "The editor could still be restored from the Dock or by unhiding without Accessibility permission")
        precondition(!accounts.canRegisterShortcuts && waal_native_password_length(password) > 0)
        if restore {
            responsesLock.lock()
            trusted = true
            responsesLock.unlock()
            owner.pollStatus()
            waitUntil("The original draft was presented on grant") { presentations.count == 2 }
            precondition(presentations[0] === presentations[1] && editor.isVisible && !editor.isKeyWindow)
            precondition(waal_native_password_length(password) > 0)
            editor.close()
        } else {
            accounts.closeEditorForQuit()
        }
        precondition(accounts.canRegisterShortcuts && waal_native_password_length(password) == 0)
        precondition(!editor.isVisible && !panel.isVisible)
    }
}

private func verifyPermissionGrantDuringClose(in app: NSApplication) {
    let title = "Offscreen permission grant during Close"
    let owner = NativePanel(["title": title, "mode": "window", "config": ["accounts": [], "_storageReady": true],
                             "status": ["known": true, "accessibility": false]], timing: fixtureTiming)
    owner.prepareContent()
    let panel = app.windows.first { $0.title == title }!
    func onboarding() -> Bool {
        descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.contains { $0.title == "Request Accessibility Access" }
    }
    responsesLock.lock()
    trusted = true
    responsesLock.unlock()
    precondition(onboarding())
    precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write", "enabled": true]) { _ in })
    owner.pollStatus()
    var statusReturned = false
    // This uses the same serial queue after the panel's status request.
    precondition(NativeCore.request(["op": "status"]) { _ in statusReturned = true })
    precondition(!owner.windowShouldClose(panel))
    waitUntil("The in-flight Accessibility grant returned") { statusReturned }
    precondition(NativeCore.closing && onboarding(), "A stale grant presented account UI after Close")
    precondition(owner.handle(["event": "mode", "mode": "window"]))
    waitUntil("Cancelling Close restored the current permission state") { !onboarding() }
    precondition(!NativeCore.closing && !panel.isVisible)
    precondition(!owner.windowShouldClose(panel) && NativeCore.closing)
    responsesLock.lock()
    trusted = false
    externalStop = false
    responsesLock.unlock()
    owner.pollStatus()
    waitUntil("Loss of permission was detected while a write drained") { onboarding() }
    let start = descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == "Start" }
    precondition(start?.isEnabled == true && NativeCore.closing, "An external Monitor change must be reflected during Close")
    for title in ["Request Accessibility Access", "Open Accessibility Settings"] {
        let button = descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }!
        precondition(button.isEnabled && app.sendAction(button.action!, to: button.target, from: button))
    }
    owner.application(app, open: [
        URL(string: "windows-app-autologin://check-for-updates/")!,
        URL(string: "windows-app-autologin://check-for-updates?feed=unused")!,
        URL(string: "WINDOWS-APP-AUTOLOGIN://CHECK-FOR-UPDATES")!
    ])
    waitUntil("System buttons and the supported update URL still work while Close drains") {
        responsesLock.lock()
        defer { responsesLock.unlock() }
        return systemActions.sorted() == ["accessibility.request", "accessibility.settings", "updates"]
            && descendants(of: panel.contentView!).compactMap { $0 as? NSTextField }
                .contains { $0.stringValue == "Fixture request is pending" && $0.isHidden }
    }
    releasePermissionWrite.signal()
    waitUntil("The closed-window fixture released its accepted write") { NativeCore.pending == 0 }
    NativeCore.cancelDrain()
}

private func verifyResumedTwoFactorPage(in app: NSApplication) {
    let title = "Offscreen 2FA after Close"
    var exposed = true
    let owner = NativePanel(["title": title, "mode": "window", "tab": "settings",
                             "config": ["accounts": [], "settings": [:], "_storageReady": true],
                             "status": ["known": true, "accessibility": true]], timing: fixtureTiming,
                            windowIsExposed: { _ in exposed })
    owner.prepareContent()
    let panel = app.windows.first { $0.title == title }!
    panel.alphaValue = 0
    panel.setFrameOrigin(NSPoint(x: -10000, y: -10000))
    panel.orderBack(nil)
    precondition(panel.isVisible && !panel.isKeyWindow)
    func button(_ title: String) -> NSButton? {
        descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }
    }
    func phoneReads() -> Int {
        responsesLock.lock()
        defer { responsesLock.unlock() }
        return phoneSummaryReads
    }
    responsesLock.lock()
    trusted = true
    telegramGeneration = "fixture-link"
    responsesLock.unlock()
    let picker = descendants(of: panel.contentView!).compactMap { $0 as? NSSegmentedControl }.first {
        $0.label(forSegment: $0.segmentCount - 1) == "2FA"
    }!
    picker.selectedSegment = picker.segmentCount - 1
    precondition(app.sendAction(picker.action!, to: picker.target, from: picker))
    waitUntil("The 2FA page loaded its phone and link") { button("Sign-in details…") != nil && button("Open Telegram") != nil }

    let occlusion = Notification(name: NSWindow.didChangeOcclusionStateNotification, object: panel)
    exposed = false
    owner.windowDidChangeOcclusionState(occlusion)
    let coveredReads = phoneReads()
    owner.pollStatus()
    // Status reads are on their own serial queue and are not part of the save drain.
    var statusReturned = false
    precondition(NativeCore.request(["op": "status"]) { _ in statusReturned = true })
    waitUntil("The status poll finished while the 2FA page was covered") { statusReturned }
    precondition(phoneReads() == coveredReads, "Fully covered settings must not start device-summary work")
    exposed = true
    owner.windowDidChangeOcclusionState(occlusion)
    owner.pollStatus()
    waitUntil("Device reads resumed when settings were uncovered") { phoneReads() > coveredReads && NativeCore.pending == 0 }

    for openWizard in [false, true] {
        if openWizard {
            let details = button("Sign-in details…")!
            precondition(app.sendAction(details.action!, to: details.target, from: details))
            precondition(button("Back to Settings") != nil)
            let initialTicks = wizardTicks
            exposed = false
            owner.windowDidChangeOcclusionState(occlusion)
            RunLoop.main.run(until: Date().addingTimeInterval(0.35))
            precondition(wizardTicks == initialTicks, "An ordered but completely covered form must not advance setup")
            exposed = true
            owner.windowDidChangeOcclusionState(occlusion)
            let until = Date().addingTimeInterval(1)
            while wizardTicks == initialTicks && Date() < until {
                _ = RunLoop.main.run(mode: .eventTracking, before: Date().addingTimeInterval(0.02))
            }
            precondition(wizardTicks > initialTicks, "Opening a picker must keep iPhone setup polling")
        }
        let previous = phoneReads()
        precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "fixture", "enabled": true]) { _ in })
        precondition(!owner.windowShouldClose(panel) && NativeCore.closing)
        precondition(owner.handle(["event": "mode", "mode": "window"]))
        waitUntil("A mode-only reopen resumed the visible 2FA page") {
            button("Open Telegram") != nil && button("Sign-in details…") != nil && phoneReads() > previous && NativeCore.pending == 0
        }
        openedTelegram = nil
        let open = button("Open Telegram")!
        precondition(app.sendAction(open.action!, to: open.target, from: open) && openedTelegram == "fixture-link")
    }
    precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "fixture", "enabled": true]) { _ in })
    precondition(!owner.windowShouldClose(panel) && NativeCore.closing)
    precondition(owner.handle(["event": "toggle", "press": UInt64(86)]) && !panel.isVisible)
    waitUntil("The dismissed panel finished its write") { NativeCore.pending == 0 }
    responsesLock.lock()
    telegramGeneration = nil
    responsesLock.unlock()
}

private func verifyDevicesDuringDeferredClose(in app: NSApplication) {
    responsesLock.lock()
    let earlierTrust = trusted
    trusted = true
    activePhoneWrite = true
    responsesLock.unlock()
    defer {
        responsesLock.lock()
        trusted = earlierTrust
        activePhoneWrite = false
        responsesLock.unlock()
    }
    for outcome in ["cancel", "close", "quit"] {
        let title = "Offscreen Devices during deferred Close " + outcome
        let owner = NativePanel(["title": title, "mode": "window", "tab": "settings",
                                 "config": ["accounts": [], "settings": [:], "_storageReady": true],
                                 "status": ["known": true, "accessibility": true]], timing: fixtureTiming)
        owner.prepareContent()
        let panel = app.windows.first { $0.title == title }!
        func button(_ title: String) -> NSButton? {
            descendants(of: panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }
        }
        let sections = descendants(of: panel.contentView!).compactMap { $0 as? NSSegmentedControl }.first {
            $0.label(forSegment: $0.segmentCount - 1) == "2FA"
        }!
        sections.selectedSegment = sections.segmentCount - 1
        precondition(app.sendAction(sections.action!, to: sections.target, from: sections))
        waitUntil("The fixture phone is available") { button("Sign-in details…") != nil }
        precondition(NativeCore.request(["op": "accounts.setEnabled", "id": "permission-write", "enabled": true]) { _ in })
        precondition(!owner.windowShouldClose(panel) && NativeCore.closing)
        let details = button("Sign-in details…")!
        precondition(details.isEnabled && app.sendAction(details.action!, to: details.target, from: details))
        precondition(button("Back to Settings") != nil && phonePage == "details")
        if outcome == "cancel" {
            let previousTicks = wizardTicks
            RunLoop.main.run(until: Date().addingTimeInterval(0.25))
            precondition(wizardTicks == previousTicks, "A hidden device form must not start the next setup step")
            precondition(owner.handle(["event": "mode", "mode": "window"]) && !NativeCore.closing)
            releasePermissionWrite.signal()
            waitUntil("The cancelled Close drained its accepted write") { NativeCore.pending == 0 }
            let back = button("Back to Settings")!
            precondition(back.isEnabled && phonePage == "details")
            precondition(app.sendAction(back.action!, to: back.target, from: back))
        } else {
            if outcome == "quit" {
                precondition(owner.handle(["event": "exit"]))
                precondition(phonePage == "closed" && button("Sign-in details…")?.isEnabled == false)
                NativeCore.openIPhoneSetup("details")
                precondition(phonePage == "closed", "Quit must refuse a new device session")
            }
            releasePermissionWrite.signal()
            waitUntil("Close waits until setup cancellation has finished") {
                phonePage == "closed" && finishedPhoneCleanup && NativeCore.pending == 0
            }
            precondition(!owner.handle(["event": "mode", "mode": "window"]))
            NativeCore.cancelDrain()
        }
        precondition(!panel.isVisible && !panel.isKeyWindow)
    }
}

@main
private enum PanelFixture {
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        verifySwitchFeedback()
        verifyActionCursors()
        verifySegmentPointerFeedback(in: app)
        verifyToolbarForeground()
        verifyClickAfterKeyboardFocus(in: app)
        verifyMonitorHitTarget(in: app)
        verifyNearbyPanelActions(in: app)
        verifyPointerActivation()
        verifyAccountListDragScrolling(in: app)
        verifyKeyboardNavigation(in: app)
        verifyAccountKeyboardNavigation(in: app)
        verifyStaleStatusAfterMonitorChange(in: app)
        verifyPermissionPromptDuringStatusPoll(in: app)
        verifyDiagnosticsPresentation(in: app, timing: fixtureTiming)
        verifyDevicesDuringDeferredClose(in: app)
        verifyCloseDuringCancelledLookup(in: app)
        verifyQuitClosesDraftWhileWriteDrains(in: app)
        verifyShortcutOwnership(in: app)
        verifyDesktopFailurePresentation(in: app)
        verifyReadOnlySettingsAndMonitor(in: app)
        verifyOnboardingWraps(in: app)
        verifyFirstMonitorPoll(in: app)
        let accounts = AccountsController(config: ["accounts": []])
        let controller = NativePanel([
            "title": "Offscreen panel fixture", "mode": "window", "config": ["accounts": [], "_storageReady": true],
            "status": ["known": true, "stop": true, "accessibility": false, "_storageReady": true],
            "accessibilityInstructions": "Enable the app and return."
        ], timing: fixtureTiming, accountList: accounts)
        controller.installMenu()
        let menus = app.mainMenu!.items.compactMap { $0.submenu }.flatMap { $0.items }
        for key in ["w", "q", "h", "c", "v", "a"] { precondition(menus.contains { $0.keyEquivalent == key }) }
        controller.prepareContent()
        let panel = app.windows.first { $0.title == "Offscreen panel fixture" }!
        let root = panel.contentView!
        func views() -> [NSView] { descendants(of: root) }
        func button(_ title: String) -> NSButton? { views().compactMap { $0 as? NSButton }.first { $0.title == title } }
        func visibleNotice(_ text: String) -> Bool {
            views().compactMap { $0 as? NSTextField }.contains { $0.stringValue == text && !$0.isHidden }
        }
        func click(_ target: NSButton) { _ = app.sendAction(target.action!, to: target.target, from: target) }
        precondition(!panel.isVisible)
        precondition(button("Request Accessibility Access") != nil && button("Open Accessibility Settings") != nil)
        precondition(views().compactMap { $0 as? NSSegmentedControl }.first?.isHidden == true)
        precondition(!controller.handle(["event": "shortcut", "id": "unused", "chord": ["key": "A", "modifiers": 1]]))
        let monitor = button("Stop")!
        precondition(monitor.isEnabled && monitor.image != nil
                     && monitor.cell?.isAccessibilityElement() == true && monitor.cell?.accessibilityLabel() == "Stop Monitor")
        click(monitor)
        precondition(monitor.title == "Start" && monitor.cell?.accessibilityLabel() == "Start Monitor")
        waitUntil("Deferred permission-gated start was cancelled") { NativeCore.pending == 0 && receivedCommands() == [true] }

        // Three rapid clicks end at the first requested state. No extra cycle should start.
        click(monitor); click(monitor); click(monitor)
        waitUntil("Rapid monitor clicks coalesced") { NativeCore.pending == 0 && monitor.title == "Stop" }
        precondition(receivedCommands() == [true, false])
        click(monitor)
        waitUntil("Explicit stop") { NativeCore.pending == 0 && monitor.title == "Start" }
        responsesLock.lock(); loseNextAcknowledgement = true; responsesLock.unlock()
        click(monitor)
        waitUntil("The pending safety stop became visible in the model") {
            NativeCore.pending == 0 && receivedCommands() == [true, false, true, false]
        }
        let retryDeadline = Date(timeIntervalSinceNow: fixtureTiming.initialRetry + 0.8)
        while receivedCommands().count < 5 && Date() < retryDeadline {
            _ = RunLoop.main.run(mode: .eventTracking, before: Date(timeIntervalSinceNow: 0.02))
        }
        precondition(receivedCommands().count == 5, "An open menu must not delay the Monitor safety retry")
        waitUntil("Ambiguous start retried a safety stop while hidden") {
            NativeCore.pending == 0 && monitor.title == "Start" && receivedCommands() == [true, false, true, false, true]
        }

        // A new explicit Stop gets the next worker slot without waiting for automatic backoff.
        responsesLock.lock(); loseNextAcknowledgement = true; responsesLock.unlock()
        click(monitor); click(monitor)
        waitUntil("Newer Stop sent before the 1.5-second retry", within: 1) {
            receivedCommands() == [true, false, true, false, true, false, true] && NativeCore.pending == 0
        }
        responsesLock.lock(); trusted = true; responsesLock.unlock()
        controller.pollStatus()
        waitUntil("Grant reveals the Accounts list") { button("Add Account") != nil }
        precondition(views().compactMap { $0 as? NSSegmentedControl }.first?.isHidden == false)
        let grant = "Accessibility permission granted."
        RunLoop.main.run(until: Date(timeIntervalSinceNow: fixtureTiming.accessibilityGrant * 1.2))
        precondition(visibleNotice(grant), "A permission grant expired while its window was hidden")
        controller.setNoticeVisible(true)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: fixtureTiming.notice * 1.2))
        precondition(visibleNotice(grant), "Grant used the shorter notice duration")
        controller.setNoticeVisible(false)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: fixtureTiming.accessibilityGrant))
        precondition(visibleNotice(grant), "Occluding the window didn't pause the notice")
        controller.setNoticeVisible(true)
        waitUntil("Grant expired after returning to the window", within: 1) { !visibleNotice(grant) }
        accounts.onStatus?("Fixture ERROR")
        let status = views().compactMap { $0 as? NSTextField }.first { $0.stringValue == "Fixture ERROR" }!
        precondition(status.isSelectable && !status.isEditable, "A status message must support copying its text")
        let errorColor = status.textColor!
        let statusBoard = NSPasteboard.withUniqueName()
        status.selectText(nil)
        let statusEditor = status.currentEditor() as! NativeLabelTextView
        statusEditor.setSelectedRange(NSRange(location: 8, length: 5), affinity: .upstream, stillSelecting: false)
        for (message, copied) in [("🟢ixture READY", "READY"), ("🟢ixture OK", "OK"), ("🟢ixture AGAIN", "AGAIN")] {
            accounts.onStatus?(message)
            precondition(statusEditor.copy(to: statusBoard) && statusBoard.string(forType: .string) == copied,
                         "An updated status must retain the selected character range")
            precondition(statusEditor.selectionAffinity == .upstream)
        }
        statusBoard.releaseGlobally()
        panel.makeFirstResponder(nil)
        for failure in ["Fixture FAILED", "MISSING fixture"] {
            accounts.onStatus?(failure)
            precondition(status.textColor == errorColor)
        }
        accounts.onStatus?("Fixture status")
        precondition(visibleNotice("Fixture status") && status.textColor != errorColor)
        controller.setNoticeVisible(true)
        waitUntil("Ordinary status expired using its separate duration", within: 1) { !visibleNotice("Fixture status") }

        responsesLock.lock(); trusted = false; responsesLock.unlock()
        controller.pollStatus()
        waitUntil("Revocation restores onboarding") { button("Request Accessibility Access") != nil }
        accounts.onStatus?("Onboarding status")
        precondition(!visibleNotice("Onboarding status"))
        responsesLock.lock(); externalStop = true; responsesLock.unlock()
        controller.startStatusPolling()
        waitUntil("Automatic poll picked up an external Monitor change", within: 0.8) { monitor.title == "Stop" }
        precondition(controller.handle(["event": "mode", "mode": "panel:100,200,22,20,0,0,800,600"]))
        precondition(panel.styleMask == .borderless && panel.level == .floating)
        precondition(!controller.windowShouldClose(panel))
        precondition(!NativeCore.closing)
        precondition(!controller.handle(["event": "unknown"]))
        precondition(!panel.isVisible)
        verifyStatusItemAfterRepeatedBlur(in: app)
        verifyCloseCommands(in: app)
        verifyStopAfterRejectedStart(in: app)
        verifyManualStopPreservesRetry(in: app)
        verifyEditorOnPermissionLoss(in: app)
        verifyPermissionGrantDuringClose(in: app)
        verifyResumedTwoFactorPage(in: app)
        verifyWindowSizing(in: app)
        verifyDraftAndPhoneNavigation(in: app)
        print("Offscreen panel passed status polling, permissions, monitor recovery, window sizing, Close and Quit during pending work, menu clicks, and account and iPhone navigation")
    }
}

// Run script/test_native_settings.sh to compile the AppKit controls with this fixture.
// The fake bridge supplies all device, Keychain and network responses. No window is ordered front.
import AppKit

private final class Fixture: @unchecked Sendable {
    static let shared = Fixture()
    static let deviceName = String(repeating: "Long device name ", count: 8) + "iPhone"
    static let codexRegistrationFailure = "Could not update the Codex connection."
    let phone = DispatchSemaphore(value: 0)
    let save = DispatchSemaphore(value: 0)
    let begin = DispatchSemaphore(value: 0)
    let refresh = DispatchSemaphore(value: 0)
    let cancel = DispatchSemaphore(value: 0)
    let unlink = DispatchSemaphore(value: 0)
    let recovery = DispatchSemaphore(value: 0)
    let presentation = DispatchSemaphore(value: 0)
    let account = DispatchSemaphore(value: 0)
    private let lock = NSLock()
    private var calls: [[String: Any]] = []
    private var savedPreferences: [String: Bool]?
    private var pendingLinkScenario = false
    private var failSettingsRead = false
    private var mcpClients: [String] = ["codex"]

    func setMCPClients(_ clients: [String]) {
        lock.lock()
        mcpClients = clients
        lock.unlock()
    }

    func failNextSettingsSaveAndRead() {
        lock.lock()
        failSettingsRead = true
        lock.unlock()
    }

    func usePendingLinkScenario(_ enabled: Bool) {
        lock.lock()
        pendingLinkScenario = enabled
        calls.removeAll()
        lock.unlock()
    }

    func startAccountWrites() {
        lock.lock()
        savedPreferences = ["use_keyring": true]
        lock.unlock()
    }

    func config(applying edits: [String: Bool] = [:]) -> [String: Any]? {
        lock.lock()
        defer { lock.unlock() }
        guard var preferences = savedPreferences else { return nil }
        preferences.merge(edits) { _, latest in latest }
        savedPreferences = preferences
        return ["settings": preferences, "_storageReady": true]
    }

    func requests(_ op: String) -> [[String: Any]] {
        lock.lock()
        defer { lock.unlock() }
        return calls.filter { $0["op"] as? String == op }
    }

    func writeOrder() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        return calls.compactMap { $0["op"] as? String }.filter { $0 == "settings.set" || $0 == "accounts.delete" }
    }

    func run(_ command: [String: Any]) -> [String: Any] {
        let op = command["op"] as! String
        lock.lock()
        calls.append(command)
        let pendingLink = pendingLinkScenario
        let clients = mcpClients
        let readFailed = failSettingsRead && (op == "settings.set" || op == "settings.read")
        if op == "settings.read" { failSettingsRead = false }
        lock.unlock()
        if readFailed { return ["error": "Could not read the saved settings."] }
        switch op {
        case "settings.mcpClients": return ["clients": clients]
        case "settings.phone":
            if pendingLink { return ["title": "Fixture phone", "action": "Connect iPhone…"] }
            let read = requests(op).count
            if read == 1 {
                precondition(phone.wait(timeout: .now() + 20) == .success)
                return ["title": "Previous visit", "page": "phones", "action": "Connect iPhone…"]
            }
            return ["title": Self.deviceName, "detail": read == 2 ? "Checking…" : "Connected over Wi-Fi",
                    "page": "details", "action": "Sign-in details…"]
        case "settings.set":
            if config() != nil {
                precondition(save.wait(timeout: .now() + 10) == .success)
                let values = command["values"] as! [String: Bool]
                var response: [String: Any] = ["config": config(applying: values)!]
                if values["mcp_codex_enabled"] == false { response["status"] = Self.codexRegistrationFailure }
                return response
            }
            if (command["values"] as? [String: Bool])?["use_keyring"] == false {
                return ["config": ["settings": [:], "_storageReady": false, "_storageReason": "Recovery pending"],
                        "status": "Fixture recovery warning", "retryRecoveryAfterSeconds": 0.02]
            }
            if requests(op).count != 2 { precondition(save.wait(timeout: .now() + 10) == .success) }
            return ["config": ["settings": command["values"]!, "_storageReady": true]]
        case "settings.telegram.check":
            if pendingLink { return ["state": "pending", "generation": "resume-link"] }
            return requests(op).count == 1 ? ["state": "unlinked"] : ["state": "pending", "generation": "clicked"]
        case "settings.telegram.begin":
            precondition(begin.wait(timeout: .now() + 10) == .success)
            return ["state": "pending", "generation": "clicked"]
        case "settings.telegram.refresh":
            if pendingLink {
                if requests(op).count > 2 { return ["state": "linked"] }
                if requests(op).count == 2 { return ["state": "pending", "generation": "resume-link"] }
                precondition(refresh.wait(timeout: .now() + 10) == .success)
                return ["error": "Fixture refresh failed"]
            }
            if requests(op).count <= 2 { return ["error": "Fixture refresh failed"] }
            precondition(refresh.wait(timeout: .now() + 10) == .success)
            return ["state": "pending", "generation": "replacement"]
        case "settings.telegram.cancel":
            precondition(cancel.wait(timeout: .now() + 10) == .success)
            return ["state": "pending", "generation": "replacement"]
        case "settings.telegram.unlink":
            precondition(unlink.wait(timeout: .now() + 10) == .success)
            return ["state": "unlinked"]
        case "settings.confirmRecovery":
            if requests(op).count == 1 { return ["error": "Supervisor unavailable"] }
            precondition(recovery.wait(timeout: .now() + 10) == .success)
            return [:]
        case "updates", "reopen", "accessibility.settings", "accessibility.request", "accounts.screenPermission":
            precondition(presentation.wait(timeout: .now() + 10) == .success)
            return [:]
        case "accounts.delete":
            if config() != nil {
                precondition(account.wait(timeout: .now() + 10) == .success)
                return ["config": config()!]
            }
            return [:]
        case "monitor": return [:]
        default: preconditionFailure("Unexpected request " + op)
        }
    }
}

@_cdecl("waal_native_request")
func mockRequest(_ p: UnsafePointer<UInt8>, _ n: Int, _ secret: UnsafeMutablePointer<UInt8>?,
                         _ length: Int) -> UnsafeMutablePointer<CChar>? {
    precondition(secret == nil && length == 0)
    let cmd = try! JSONSerialization.jsonObject(with: Data(bytes: p, count: n)) as! [String: Any]
    let result = try! JSONSerialization.data(withJSONObject: Fixture.shared.run(cmd))
    return strdup(String(decoding: result, as: UTF8.self))
}

@_cdecl("waal_native_free")
func mockFree(_ p: UnsafeMutablePointer<CChar>?) { free(p) }

@_cdecl("waal_password_capacity")
func mockCapacity() -> Int { 65536 }

@_cdecl("waal_telegram_mutation_timeout_ms")
func mockTelegramTimeout() -> UInt64 { 500 }

@_cdecl("waal_telegram_refresh_interval_ms")
func mockPollInterval(_ failed: Bool) -> UInt64 { failed ? 15_000 : 100 }

@_cdecl("waal_open_pending_telegram")
func mockOpen(_ p: UnsafePointer<UInt8>?, _ count: Int) -> Bool {
    let generation = String(decoding: UnsafeBufferPointer(start: p, count: count), as: UTF8.self)
    precondition(Thread.isMainThread && ["clicked", "resume-link"].contains(generation))
    launches += 1
    return true
}

private var launches = 0
private final class TestWindow: NSWindow {
    override var isVisible: Bool { true }
}

private func wait(_ description: String, until condition: () -> Bool) {
    let deadline = Date().addingTimeInterval(6)
    while !condition() {
        precondition(Date() < deadline, description)
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
    }
}

private func elements<T: NSView>(_ view: NSView, _ type: T.Type) -> [T] {
    (view as? T).map { [$0] } ?? view.subviews.flatMap { elements($0, type) }
}

private func attachToUnorderedWindow(_ view: NSView) -> NSWindow {
    let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: true)
    window.contentView = view
    precondition(!window.isVisible && !window.isKeyWindow)
    return window
}

// Feed only this unordered window's tracking loop. The real pasteboard and
// the system pointer are outside the fixture.
private func verifySelectionAcrossSettingsRows() {
    let controller = SettingsController(config: ["settings": [:], "_storageReady": true])
    final class UnorderedWindow: NSWindow {
        override var canBecomeKey: Bool { false }
        override var canBecomeMain: Bool { false }
        override func order(_ place: NSWindow.OrderingMode, relativeTo otherWin: Int) {}
    }
    let window = UnorderedWindow(contentRect: NSRect(x: 0, y: 0, width: 552, height: 360),
                                 styleMask: .titled, backing: .buffered, defer: false)
    window.contentView = controller.view
    window.layoutIfNeeded()
    controller.view.layoutSubtreeIfNeeded()
    let labels = elements(controller.view, NSTextField.self)
    let first = labels.first { $0.stringValue == "Open at Login" }!
    let last = labels.first { $0.stringValue == "Hide main window at launch" }!
    let start = first.convert(NSPoint(x: 4, y: first.bounds.midY), to: nil)
    let end = last.convert(NSPoint(x: last.bounds.maxX - 1, y: last.bounds.midY), to: nil)
    let now = ProcessInfo.processInfo.systemUptime
    func event(_ kind: NSEvent.EventType, at point: NSPoint) -> NSEvent {
        NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [],
                           timestamp: now, windowNumber: window.windowNumber,
                           context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    first.selectText(nil)
    let nativeEditor = first.currentEditor() as! NSTextView
    nativeEditor.setSelectedRange(NSRange(location: 0, length: 0))
    let selection = NativeLabelDragSelection()
    let down = event(.leftMouseDown, at: start)
    NSApp.postEvent(event(.leftMouseUp, at: end), atStart: true)
    NSApp.postEvent(event(.leftMouseDragged, at: end), atStart: true)
    precondition(selection.track(down, in: window, dispatch: { nativeEditor.mouseDown(with: down) }))
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    precondition(window.firstResponder === selection && selection.responds(to: NSSelectorFromString("copy:")))
    precondition(selection.copy(to: board))
    let result = board.string(forType: .string) ?? ""
    precondition(result.contains(first.stringValue) && result.contains(last.stringValue),
                 "Copy should include both selected settings labels")
    precondition(!window.isVisible && !window.isKeyWindow && NativeCore.pending == 0)
}

@main
struct SettingsTest {
    static func main() {
        NSApplication.shared.setActivationPolicy(.prohibited)
        verifySelectionAcrossSettingsRows()
        let test = Fixture.shared
        verifyDeferredTelegramRefresh(test)
        let controller = SettingsController(config: ["settings": [:], "_storageReady": false,
                                                    "_storageReason": "Fixture recovery"], preview: true)
        NativeCore.didLoadConfig = { [weak controller] config in controller?.refresh(config: config) }
        let view = controller.view
        let window = TestWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: true)
        let container = NSView(frame: view.frame)
        window.contentView = container
        container.addSubview(view)
        defer { withExtendedLifetime(window) {} }
        func switches() -> [NativeSwitch] { elements(view, NativeSwitch.self) }
        func button(_ name: String) -> NSButton? { elements(view, NSButton.self).first { $0.title == name } }
        func checkTrailingEdge(_ button: NSButton) {
            let card = elements(view, NSBox.self).first { $0.boxType == .custom && button.isDescendant(of: $0) }!
            let inset = card.bounds.maxX - button.convert(button.bounds, to: card).maxX
            precondition(abs(inset - 10) <= 0.5,
                         "\(button.title) at width \(view.frame.width) has a trailing inset of \(inset) pt; expected 10")
        }
        func click(_ control: NSControl) { precondition(control.sendAction(control.action, to: control.target)) }
        func pointer(_ kind: NSEvent.EventType, on control: NSControl, time: TimeInterval) -> NSEvent {
            let point = control.convert(NSPoint(x: control.bounds.midX, y: control.bounds.midY), to: nil)
            return NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        precondition(switches().count == 4 && switches().allSatisfy { !$0.isEnabled })
        precondition(elements(view, NSTextField.self).contains { $0.stringValue == "Fixture recovery" })
        precondition(elements(view, NSBox.self).first { $0.boxType == .custom }?.toolTip == "Fixture recovery",
                     "Hovering the space between disabled settings must explain the recovery block")
        let picker = elements(view, NSSegmentedControl.self)[0]
        let sectionGroup = picker.cell!
        precondition((picker.superview!.accessibilityChildren() ?? []).contains { ($0 as AnyObject) === sectionGroup })
        precondition(sectionGroup.accessibilityLabel() == "Settings section")
        func section(_ index: Int) { picker.selectedSegment = index; click(picker) }
        let detachedSecurity = sectionGroup.accessibilityChildren()![2] as! NSAccessibilityProtocol
        view.removeFromSuperview()
        _ = detachedSecurity.accessibilityPerformPress()
        container.addSubview(view)
        precondition(picker.selectedSegment == 0 && switches().count == 4,
                     "Returning to Settings must select the displayed section after a detached accessibility press")
        let scroller = elements(view, NSScrollView.self).first!
        for width in [500.0, 250.0, 230.0, 180.0, 552.0, 720.0] {
            view.setFrameSize(NSSize(width: width, height: 130))
            view.layoutSubtreeIfNeeded()
            precondition(picker.frame.minX >= 9 && picker.frame.maxX <= width - 9,
                         "System and 2FA must remain reachable at narrow widths")
            precondition(scroller.hasVerticalScroller && scroller.documentView!.frame.height > scroller.bounds.height)
            precondition(controller.preferredContentSize.width == width && scroller.documentView!.frame.width == width - 18)
            view.setFrameSize(controller.preferredContentSize)
            view.layoutSubtreeIfNeeded()
            precondition(!scroller.hasVerticalScroller)
            let card = elements(view, NSBox.self).first { $0.boxType == .custom }!
            let rows = elements(card.contentView!, NSStackView.self)[0].arrangedSubviews
            let dividers = rows.filter { $0.identifier?.rawValue == "settings.rowDivider" }.map { $0.convert($0.bounds, to: view) }
            precondition(dividers.count == 3 && dividers.allSatisfy { $0.height == 1 })
            let cardBounds = card.convert(card.bounds, to: view)
            precondition(cardBounds.minX == 9 && cardBounds.maxX == width - 9)
            let firstLabel = elements(card, NSTextField.self).first!
            precondition(firstLabel.font == NativeTheme.font(14) && firstLabel.textColor == NativeTheme.text)
            precondition(firstLabel.alphaValue == 0.5)
            for toggle in switches() {
                precondition(toggle.bounds.size == NSSize(width: 40, height: 30), "Wrong switch target: \(toggle.bounds)")
                let track = toggle.convert(toggle.bounds.insetBy(dx: 4, dy: 6), to: view)
                precondition(dividers.allSatisfy { abs($0.maxX - track.maxX) < 0.01 },
                             "Switch track ends at \(track.maxX), dividers at \(dividers[0].maxX), width \(width)")
                let top = NSPoint(x: toggle.bounds.midX, y: toggle.bounds.maxY - 1)
                precondition(toggle.hitTest(toggle.convert(top, to: toggle.superview)) === toggle)
                let caption = elements(toggle.superview!, NSTextField.self).first!
                let labelRect = caption.superview!.convert(caption.alignmentRect(forFrame: caption.frame), to: view)
                precondition(abs(labelRect.minX - dividers[0].minX) < 0.01 && labelRect.maxX <= track.minX - 4,
                             "Label \(labelRect) should align with divider \(dividers[0]) and track \(track)")
                let right = NSPoint(x: toggle.bounds.maxX - 1, y: toggle.bounds.midY)
                precondition(card.hitTest(toggle.convert(right, to: card.superview)) === toggle)
            }
        }

        controller.pollPhoneSummary()
        precondition(test.requests("settings.phone").isEmpty)
        section(picker.segmentCount - 1)
        wait("Phone and Telegram probes should run independently") {
            !test.requests("settings.phone").isEmpty && button("Link Telegram…")?.isEnabled == true
        }
        precondition(button("Connect iPhone…")?.isEnabled == true, "Storage recovery must preserve device settings")
        let stalePhone = button("Connect iPhone…")!
        let staleLink = button("Link Telegram…")!
        for width in [554.0, 500.0, 340.0, 230.0, 720.0] {
            view.setFrameSize(NSSize(width: width, height: 260))
            view.layoutSubtreeIfNeeded()
            checkTrailingEdge(stalePhone)
            checkTrailingEdge(staleLink)
        }
        var openedStalePhone = false
        NativeCore.openIPhoneSetup = { _ in openedStalePhone = true }
        let usageLines = ["Can wake your iPhone for faster sign-in.", "Only for Microsoft Authenticator 2FA requests."]
        for line in usageLines {
            precondition(elements(view, NSTextField.self).contains { $0.stringValue == line && $0.isSelectable },
                         "Each Telegram instruction is a separately selectable label")
        }
        let statusLabels = elements(view, NSTextField.self)
        precondition(["Telegram", "Not linked"].allSatisfy { value in
            statusLabels.contains { $0.stringValue == value && $0.isSelectable }
        })
        click(button("Link Telegram…")!)
        click(stalePhone)
        precondition(openedStalePhone && button("Connect iPhone…") === stalePhone,
                     "A Telegram update must preserve the independent iPhone control")
        wait("Link operation starts") { !test.requests("settings.telegram.begin").isEmpty }
        precondition(!elements(view, NSProgressIndicator.self).isEmpty)
        precondition(button("Link Telegram…") == nil)
        section(0)
        controller.refresh(config: ["settings": [:], "_storageReady": true])
        precondition(elements(view, NSBox.self).first { $0.boxType == .custom }?.toolTip == nil)
        precondition(!switches()[0].isEnabled && switches()[1].isEnabled)
        let staleSwitch = switches()[1]
        section(2)
        staleSwitch.state = .on
        click(staleSwitch)
        precondition(NativeCore.pendingConfigWrites == 0, "Leaving System discards queued actions from its former controls")
        section(0)
        let disabledLoginItem = switches()[0]
        disabledLoginItem.state = .on
        click(disabledLoginItem)
        precondition(NativeCore.pendingConfigWrites == 0, "Disabled preview login item cannot save")
        let first = switches()[1]
        let label = elements(view, NSTextField.self).first { $0.stringValue == "Hide main window at launch" }!
        precondition(label.isSelectable && !label.isEditable && label.toolTip == nil)
        precondition(first.toolTip == "Start in the background when you open the app.")
        precondition(window.makeFirstResponder(first))
        first.state = .on
        click(first)
        wait("Phone probe must not block config") { test.requests("settings.set").count == 1 }
        let diagnostics = switches()[3]
        diagnostics.state = .on
        click(diagnostics)
        diagnostics.state = .off
        click(diagnostics)
        diagnostics.state = .on
        click(diagnostics)
        NativeCore.request(["op": "accounts.delete", "id": "fixture-only"]) { _ in }
        test.save.signal()
        test.begin.signal()
        wait("Coalesced settings save completed") { test.requests("settings.set").count == 2 && NativeCore.pending == 0 }
        precondition(window.firstResponder === switches()[1], "A save must preserve keyboard navigation")
        let values = test.requests("settings.set")[1]["values"] as! [String: Bool]
        precondition(values == ["show_menu_diagnostics": true])
        precondition(test.writeOrder() == ["settings.set", "accounts.delete", "settings.set"])
        wait("Pending link continues checking after navigating away") { test.requests("settings.telegram.refresh").count == 1 }
        precondition(launches == 0)

        // Returning checks authoritative state. A failed poll preserves the pending actions and Retry.
        section(picker.segmentCount - 1)
        wait("New visit checks the link") { button("Cancel") != nil && test.requests("settings.telegram.check").count == 2 }
        section(0)
        section(picker.segmentCount - 1)
        wait("Returning refreshes without opening a previous visit's link") {
            test.requests("settings.telegram.check").count == 3 && button("Open Telegram")?.isEnabled == true
        }
        precondition(launches == 0)
        let usageText = "Open Telegram and tap Start to connect."
        func usage() -> NSTextField {
            elements(view, NSTextField.self).first { $0.stringValue == usageText }!
        }
        click(staleLink)
        precondition(button("Open Telegram")?.isEnabled == true, "An earlier visit's Link must not replace an existing pending link")
        let telegramStatus = elements(view, NSTextField.self).first { $0.stringValue == "Waiting for Start" }!
        let openTelegram = button("Open Telegram")!
        precondition(window.makeFirstResponder(button("Connect iPhone…")!))
        func tab(reverse: Bool = false) {
            let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: reverse ? .shift : [],
                timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: "\t",
                charactersIgnoringModifiers: "\t", isARepeat: false, keyCode: 48)!
            precondition(NativeNavigationControl.handleKey(event, in: window))
        }
        tab()
        precondition(window.firstResponder === button("Cancel"), "Tab must visit Cancel first, as in the pending Rust row")
        tab()
        precondition(window.firstResponder === openTelegram)
        tab(reverse: true)
        precondition(window.firstResponder === button("Cancel"))
        tab()
        for width in [552.0, 340.0, 230.0, 552.0] {
            view.setFrameSize(NSSize(width: width, height: 225))
            view.layoutSubtreeIfNeeded()
            for (field, minimumWidth) in [(telegramStatus, ceil(telegramStatus.attributedStringValue.size().width)), (usage(), 100)] {
                let area = NSRect(x: 0, y: 0, width: field.bounds.width, height: 10000)
                precondition(field.bounds.width >= minimumWidth && field.bounds.height >= field.cell!.cellSize(forBounds: area).height,
                             "Status and instructions must wrap across the full available width")
            }
            for control in [openTelegram, button("Cancel")!] {
                let rect = control.convert(control.bounds, to: view)
                precondition(rect.minX >= 10 && rect.maxX <= width - 10 && rect.width >= control.intrinsicContentSize.width)
            }
            let cancel = button("Cancel")!
            checkTrailingEdge(cancel)
            if width == 230 {
                checkTrailingEdge(openTelegram)
                precondition(!openTelegram.convert(openTelegram.bounds, to: view)
                    .intersects(cancel.convert(cancel.bounds, to: view)), "Stacked actions must remain individually clickable")
            } else {
                precondition(openTelegram.convert(openTelegram.bounds, to: view).maxX <
                             cancel.convert(cancel.bounds, to: view).minX,
                             "The pending link places Open Telegram before the trailing Cancel button")
            }
            precondition(window.firstResponder === openTelegram, "Reflow must preserve keyboard focus")
        }
        usage().selectText(nil)
        let range = (usageText as NSString).range(of: "Start")
        (usage().currentEditor() as! NSTextView).setSelectedRange(range)
        controller.refresh(config: ["settings": [:], "_storageReady": true])
        precondition((usage().currentEditor() as? NSTextView)?.selectedRange() == range,
                     "A configuration refresh must preserve selected instructions")
        click(button("Open Telegram")!)
        precondition(launches == 1, "Manual open forwards the current generation synchronously")
        wait("Failed pending poll exposes Retry") { button("Retry")?.isEnabled == true }
        precondition(button("Open Telegram")?.isEnabled == true)
        click(button("Retry")!)
        wait("Retry checks immediately") { test.requests("settings.telegram.refresh").count == 3 }
        precondition(!elements(view, NSTextField.self).contains { $0.stringValue == "Fixture refresh failed" })
        click(button("Open Telegram")!)
        precondition(launches == 2, "An in-flight refresh must not delay explicitly opening Telegram")
        let linkStatus = elements(view, NSTextField.self).first { $0.stringValue == "Waiting for Start" }!
        linkStatus.selectText(nil)
        let selectedStatus = NSRange(location: 1, length: 4)
        (linkStatus.currentEditor() as! NSTextView).setSelectedRange(selectedStatus)
        click(button("Cancel")!)
        let cancelling = elements(view, NSTextField.self).first { $0.stringValue == "Canceling…" }!
        precondition(cancelling.currentEditor()?.selectedRange == selectedStatus,
                     "Updating Telegram status must keep its selected characters")
        precondition(button("Open Telegram") == nil && button("Cancel") == nil)
        precondition(!elements(view, NSProgressIndicator.self).isEmpty)
        test.refresh.signal()
        wait("Cancel keeps the generation clicked during the refresh") {
            test.requests("settings.telegram.cancel").first?["generation"] as? String == "clicked"
        }
        var stopped = false
        NativeCore.request(["op": "monitor"]) { _ in stopped = true }
        wait("Stop is independent of Telegram cancellation") { stopped }
        var drained = false
        var ready = false
        NativeCore.drain(when: { ready }) { drained = true }
        precondition(!drained)
        ready = true
        NativeCore.resumeDrain()
        precondition(!drained)
        NativeCore.cancelDrain()
        var saveDone = false
        NativeCore.request(["op": "settings.set", "values": ["auto_start": false]]) { _ in saveDone = true }
        wait("Previous close was cancelled") { test.requests("settings.set").count == 3 }
        NativeCore.drain { drained = true }
        RunLoop.main.run(until: Date().addingTimeInterval(0.65))
        precondition(!drained && !saveDone, "Telegram deadline must never truncate a config write")
        test.save.signal()
        wait("After its deadline Telegram does not hold a save or the phone probe open") { drained && saveDone }
        NativeCore.cancelDrain()
        test.cancel.signal()
        var unlinked = false
        NativeCore.request(["op": "settings.telegram.unlink"]) { _ in unlinked = true }
        wait("Unlink is in flight") { test.requests("settings.telegram.unlink").count == 1 }
        var closedOnDeadline = false
        NativeCore.drain { closedOnDeadline = true }
        precondition(!closedOnDeadline)
        wait("A stalled Telegram mutation wakes the close at its own deadline") { closedOnDeadline }
        precondition(!unlinked)
        test.unlink.signal()
        NativeCore.cancelDrain()
        var warned = false
        NativeCore.request(["op": "settings.set", "values": ["use_keyring": false]]) { result in
            if case .success(let reply) = result { warned = reply["status"] as? String == "Fixture recovery warning" }
        }
        var confirmedClose = false
        NativeCore.drain { confirmedClose = true }
        wait("Storage recovery must retry even after Close") { warned && test.requests("settings.confirmRecovery").count == 2 }
        precondition(!confirmedClose)
        test.recovery.signal()
        wait("Close proceeds when the recovery marker and supervisor acknowledge") { confirmedClose }
        NativeCore.cancelDrain()
        controller.pollPhoneSummary()
        precondition(test.requests("settings.phone").count == 1, "Do not overlap outstanding phone probes")
        let loading = button("Connect iPhone…")!
        let pressedAt = loading.convert(NSPoint(x: loading.bounds.midX, y: loading.bounds.midY), to: nil)
        loading.mouseDown(with: pointer(.leftMouseDown, on: loading, time: 1))
        var clickedPage = ""
        NativeCore.openIPhoneSetup = { clickedPage = $0 }
        test.phone.signal()
        wait("Returning from setup discards the stale result and reads the current summary") {
            test.requests("settings.phone").count == 2 && button("Sign-in details…") != nil
        }
        let release = NSEvent.mouseEvent(with: .leftMouseUp, location: pressedAt, modifierFlags: [], timestamp: 1.2,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        loading.mouseUp(with: release)
        precondition(clickedPage == "details", "A held device action must open the current page when its label changes")
        clickedPage = ""
        let pressed = button("Sign-in details…")!
        pressed.mouseDown(with: pointer(.leftMouseDown, on: pressed, time: 2))
        let oldDetail = elements(view, NSTextField.self).first { $0.stringValue == "Checking…" }!
        oldDetail.selectText(nil)
        let selectedDetail = NSRange(location: 2, length: 5)
        (oldDetail.currentEditor() as! NSTextView).setSelectedRange(selectedDetail)
        controller.pollPhoneSummary()
        wait("A completed connection updates the visible 2FA card without navigating away") {
            elements(view, NSTextField.self).contains { $0.stringValue == "Connected over Wi-Fi" }
        }
        let newDetail = elements(view, NSTextField.self).first { $0.stringValue == "Connected over Wi-Fi" }!
        precondition(newDetail.currentEditor()?.selectedRange == selectedDetail,
                     "Updating the iPhone summary must keep its selected characters")
        pressed.mouseUp(with: pointer(.leftMouseUp, on: button("Sign-in details…")!, time: 2.2))
        precondition(clickedPage == "details", "Refreshing the connection status during a click must still open iPhone details")
        let name = elements(view, NSTextField.self).first { $0.stringValue == Fixture.deviceName }!
        let action = button("Sign-in details…")!
        for width in [300.0, 552.0] {
            view.setFrameSize(NSSize(width: width, height: 225))
            view.layoutSubtreeIfNeeded()
            let a = action.convert(action.bounds, to: view), n = name.convert(name.bounds, to: view)
            let detail = newDetail.convert(newDetail.bounds, to: view)
            precondition(name.toolTip == Fixture.deviceName && name.maximumNumberOfLines == 1 && name.lineBreakMode == .byTruncatingTail)
            precondition(n.width > 0 && n.width < name.attributedStringValue.size().width && n.maxX <= a.minX
                         && detail.maxX <= a.minX && abs(a.midY - n.union(detail).midY) <= 2 && a.maxX <= width - 10,
                         "The full device name remains available while its action stays beside the truncated text")
        }
        NativeCore.openIPhoneSetup = { clickedPage = $0 }
        click(button("Sign-in details…")!)
        precondition(clickedPage == "details")
        verifyPresentationDoesNotHoldConfigOrClose(test)
        verifyDetectedMCPClients(test)
        verifyCoalescingBehindAccounts(test)
        verifyTransientSettingsRead(test)
        verifyPressDuringSettingsReload(test)
        print("Native Settings fixtures passed")
    }

    private static func verifyTransientSettingsRead(_ test: Fixture) {
        test.startAccountWrites()
        let controller = SettingsController(config: test.config()!)
        NativeCore.didLoadConfig = { [weak controller] in controller?.refresh(config: $0) }
        let view = controller.view
        let window = attachToUnorderedWindow(view)
        defer { withExtendedLifetime(window) {} }
        func toggle() -> NativeSwitch { elements(view, NativeSwitch.self)[1] }
        func turnOn() {
            let toggle = toggle()
            toggle.state = .on
            precondition(toggle.sendAction(toggle.action, to: toggle.target))
        }
        var status = ""
        controller.onStatus = { status = $0 }
        let earlierReads = test.requests("settings.read").count
        test.failNextSettingsSaveAndRead()
        turnOn()
        wait("Both attempts to read the saved settings failed") {
            test.requests("settings.read").count == earlierReads + 1 && NativeCore.pending == 0
        }
        precondition(status == "Could not read the saved settings.")
        precondition(toggle().state == .off && toggle().isEnabled,
                     "A rejected change without a recovery block must allow a retry")
        test.save.signal()
        turnOn()
        wait("A second attempt saves the setting") {
            (test.config()?["settings"] as? [String: Bool])?["start_minimized"] == true && NativeCore.pending == 0
        }
        precondition(toggle().state == .on)
        withExtendedLifetime(controller) {}
    }

    private static func verifyPressDuringSettingsReload(_ test: Fixture) {
        test.startAccountWrites()
        let controller = SettingsController(config: test.config()!)
        NativeCore.didLoadConfig = { [weak controller] in controller?.refresh(config: $0) }
        let view = controller.view
        let window = attachToUnorderedWindow(view)
        defer { withExtendedLifetime(window) {} }
        window.layoutIfNeeded()
        func hideAtLaunch() -> NativeSwitch { elements(view, NativeSwitch.self)[1] }
        let toggle = hideAtLaunch()
        let point = toggle.convert(NSPoint(x: toggle.bounds.midX, y: toggle.bounds.midY), to: nil)
        func event(_ type: NSEvent.EventType, time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        toggle.mouseDown(with: event(.leftMouseDown, time: 1))
        controller.refresh(config: test.config(applying: ["show_menu_diagnostics": true])!)
        test.save.signal()
        hideAtLaunch().mouseUp(with: event(.leftMouseUp, time: 1.2))
        wait("An unrelated save must preserve a click on Hide main window at launch") {
            (test.config()?["settings"] as? [String: Bool])?["start_minimized"] == true && NativeCore.pending == 0
        }
        let writes = test.requests("settings.set").count
        hideAtLaunch().mouseDown(with: event(.leftMouseDown, time: 2))
        controller.refresh(config: test.config(applying: ["start_minimized": false])!)
        precondition(hideAtLaunch().state == .off)
        test.save.signal()
        hideAtLaunch().mouseUp(with: event(.leftMouseUp, time: 2.2))
        wait("Releasing the switch must toggle its current value after a settings reload") {
            test.requests("settings.set").count == writes + 1 && NativeCore.pending == 0
        }
        precondition(test.requests("settings.set").last?["values"] as? [String: Bool] == ["start_minimized": true])
    }

    private static func verifyDeferredTelegramRefresh(_ test: Fixture) {
        test.usePendingLinkScenario(true)
        let controller = SettingsController(config: ["settings": [:], "_storageReady": true])
        let view = controller.view
        let window = TestWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: true)
        window.contentView = view
        defer { withExtendedLifetime(window) {} }
        let picker = elements(view, NSSegmentedControl.self)[0]
        picker.selectedSegment = picker.segmentCount - 1
        precondition(picker.sendAction(picker.action, to: picker.target))
        wait("Pending Telegram link and device summary are visible") {
            elements(view, NSButton.self).contains { $0.title == "Open Telegram" } &&
                elements(view, NSTextField.self).contains { $0.stringValue == "Fixture phone" }
        }
        window.layoutIfNeeded()
        let open = elements(view, NativeActionButton.self).first { $0.title == "Open Telegram" }!
        let point = open.convert(NSPoint(x: open.bounds.midX, y: open.bounds.midY), to: nil)
        func event(_ type: NSEvent.EventType, time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        open.mouseDown(with: event(.leftMouseDown, time: 1))
        var pollFinished = false
        let originalCallback = NativeCore.shortcutsChanged
        NativeCore.shortcutsChanged = { pollFinished = !test.requests("settings.telegram.refresh").isEmpty }
        wait("The link refresh starts during a press") { test.requests("settings.telegram.refresh").count == 1 }
        test.refresh.signal()
        wait("The same pending generation can retry its failed check") {
            pollFinished && elements(view, NSButton.self).contains { $0.title == "Retry" }
        }
        NativeCore.shortcutsChanged = originalCallback
        open.mouseUp(with: event(.leftMouseUp, time: 1.3))
        precondition(launches == 1 && !window.isKeyWindow, "A pending status read must not swallow Open Telegram")
        let retry = elements(view, NSButton.self).first { $0.title == "Retry" }!
        precondition(retry.sendAction(retry.action, to: retry.target))
        wait("A successful retry clears the error") {
            test.requests("settings.telegram.refresh").count == 2 &&
                !elements(view, NSTextField.self).contains { $0.stringValue == "Fixture refresh failed" }
        }
        launches = 0
        controller.leavingPage()
        NativeCore.drain(when: { false }) { preconditionFailure("Close should still be pending") }
        let pollInterval = Double(mockPollInterval(false)) / 1000
        RunLoop.main.run(until: Date().addingTimeInterval(pollInterval * 2))
        precondition(test.requests("settings.telegram.refresh").count == 2)
        NativeCore.cancelDrain()
        var refreshCompleted = false
        let shortcutsChanged = NativeCore.shortcutsChanged
        NativeCore.shortcutsChanged = {
            refreshCompleted = test.requests("settings.telegram.refresh").count == 3
        }
        controller.refreshTelegramIfDue()
        controller.refreshTelegramIfDue()
        wait("Reopening Accounts completes the expired link check without returning to Settings") { refreshCompleted }
        controller.refreshTelegramIfDue()
        RunLoop.main.run(until: Date().addingTimeInterval(pollInterval * 2))
        precondition(test.requests("settings.telegram.refresh").count == 3)
        precondition(test.requests("settings.telegram.check").count == 1 && launches == 0)
        NativeCore.shortcutsChanged = shortcutsChanged
        test.usePendingLinkScenario(false)
    }

    private static func verifyPresentationDoesNotHoldConfigOrClose(_ test: Fixture) {
        for op in ["updates", "reopen", "accessibility.settings", "accessibility.request", "accounts.screenPermission"] {
            var command: [String: Any] = ["op": op]
            if op == "accounts.screenPermission" { command["request"] = true }
            let previousSaves = test.requests("settings.set").count
            var presentationFinished = false
            NativeCore.request(command) { _ in presentationFinished = true }
            wait("Presentation request should reach the bridge: " + op) { !test.requests(op).isEmpty }

            var saved = false
            NativeCore.request(["op": "settings.set", "values": ["auto_start": false]]) { _ in saved = true }
            var closed = false
            NativeCore.drain { closed = true }
            wait("Pending presentation must let the configuration write start: " + op) {
                test.requests("settings.set").count == previousSaves + 1
            }
            precondition(!closed && !saved)
            test.save.signal()
            wait("Close must finish once the configuration has been saved: " + op) { closed && saved }
            precondition(!presentationFinished)

            test.presentation.signal()
            wait("The held presentation request should finish: " + op) { presentationFinished }
            NativeCore.cancelDrain()
        }
    }

    private static func verifyDetectedMCPClients(_ test: Fixture) {
        let config: [String: Any] = ["settings": ["mcp_enabled": false, "mcp_cursor_enabled": false]]
        let controller = SettingsController(config: config)
        let view = controller.view
        let window = attachToUnorderedWindow(view)
        defer { withExtendedLifetime(window) {} }
        let picker = elements(view, NSSegmentedControl.self)[0]
        func select(_ index: Int) {
            picker.selectedSegment = index
            precondition(picker.sendAction(picker.action, to: picker.target))
        }
        let allClients = [("codex", "Codex"), ("cursor", "Cursor"), ("claude-code", "Claude Code"),
                          ("t3-code", "T3 Code"), ("hermes", "Hermes")]
        let allIDs = allClients.map { $0.0 }
        for clients in [[], ["cursor"], ["t3-code", "hermes"], Array(allIDs.dropLast()), allIDs] {
            test.setMCPClients(clients)
            let reads = test.requests("settings.mcpClients").count
            select(3)
            if clients.isEmpty {
                precondition(!elements(view, NSTextField.self).contains { $0.identifier?.rawValue == "missingMCPClients" })
            }
            wait("MCP clients detected") {
                test.requests("settings.mcpClients").count == reads + 1 && NativeCore.pending == 0
            }
            controller.becameVisible()
            controller.refresh(config: config)
            precondition(NativeCore.pending == 0 && test.requests("settings.mcpClients").count == reads + 1)
            let switches = elements(view, NativeSwitch.self)
            let installed = allClients.filter { clients.contains($0.0) }.map { $0.1 }.sorted()
            precondition(switches.map { $0.accessibilityLabel() } == installed)
            precondition(!switches.contains { $0.identifier?.rawValue == "mcp_enabled" })
            let labels = elements(view, NSTextField.self).map(\.stringValue)
            precondition(labels.contains("Local MCP server") && labels.contains("Starts when a client connects."))
            if clients.isEmpty {
                let info = elements(view, NSButton.self).first { $0.identifier?.rawValue == "mcpToolsInfo" }!
                precondition(info.accessibilityLabel() == "About AI request examples")
                let titleRow = info.superview as! NSStackView
                precondition((titleRow.arrangedSubviews.first as? NSTextField)?.stringValue == "Local MCP server")
                precondition(titleRow.arrangedSubviews.last === info)
                precondition(!labels.contains("What to ask your AI assistant"))
                precondition(info.sendAction(info.action, to: info.target))
                let help = elements(view, NSTextField.self).map(\.stringValue)
                for text in ["What to ask your AI assistant", "Ask your AI assistant to open a VM by company name. It matches the name to the domain in your account email.",
                             "Open a desktop", "Open the Contoso VM.",
                             "List available accounts", "Which Windows App accounts can I open?"] {
                    precondition(help.contains(text), "Missing MCP help text: " + text)
                }
                precondition(info.sendAction(info.action, to: info.target))
                precondition(!elements(view, NSTextField.self).contains { $0.stringValue == "What to ask your AI assistant" })
            }
            let missing = allClients.filter { !clients.contains($0.0) }.map { $0.1 }.sorted()
            let footer = elements(view, NSTextField.self).first { $0.identifier?.rawValue == "missingMCPClients" }
            if missing.isEmpty {
                precondition(footer == nil)
            } else {
                precondition(footer?.stringValue == "Supported apps not found on this Mac: " + missing.joined(separator: ", "))
                let cardRows = footer?.superview?.superview as? NSStackView
                precondition(cardRows?.arrangedSubviews.last === footer?.superview)
            }
            for (id, label) in allClients {
                let toggle = switches.first { $0.accessibilityLabel() == label }
                if clients.contains(id) {
                    precondition(toggle?.isEnabled == true && toggle?.state == (id == "cursor" ? .off : .on))
                } else {
                    precondition(toggle == nil)
                }
            }
            select(0)
        }
        test.setMCPClients(["codex"])
    }

    private static func verifyCoalescingBehindAccounts(_ test: Fixture) {
        for changed in [false, true] {
            test.startAccountWrites()
            let pasteboard = NSPasteboard.withUniqueName()
            defer { pasteboard.releaseGlobally() }
            let controller = SettingsController(config: test.config()!, pasteboard: pasteboard)
            var status = ""
            controller.onStatus = { status = $0 }
            NativeCore.didLoadConfig = { [weak controller] in controller?.refresh(config: $0) }
            let view = controller.view
            let window = attachToUnorderedWindow(view)
            defer { withExtendedLifetime(window) {} }
            let picker = elements(view, NSSegmentedControl.self)[0]
            picker.selectedSegment = 3
            precondition(picker.sendAction(picker.action, to: picker.target))
            wait("Codex client row is available") {
                elements(view, NativeSwitch.self).contains { $0.identifier?.rawValue == "mcp_codex_enabled" }
            }
            picker.selectedSegment = 2
            precondition(picker.sendAction(picker.action, to: picker.target))
            let priorAccounts = test.requests("accounts.delete").count
            let priorSettings = test.requests("settings.set").count
            NativeCore.request(["op": "accounts.delete", "id": "first"]) { _ in }
            wait("First account write started") { test.requests("accounts.delete").count == priorAccounts + 1 }
            let securitySwitches = elements(view, NativeSwitch.self)
            let toggle = securitySwitches.first { $0.identifier?.rawValue == "use_keyring" }!
            let focus = securitySwitches.first { $0.identifier?.rawValue == "require_password_prompt_focus" }!
            precondition(toggle.state == .on)
            precondition(focus.state == .off)
            if changed {
                focus.state = .on
                precondition(focus.sendAction(focus.action, to: focus.target))
            }
            for state: NSControl.StateValue in changed ? [.off, .on, .off] : [.off, .on] {
                toggle.state = state
                precondition(toggle.sendAction(toggle.action, to: toggle.target))
            }
            precondition(picker.label(forSegment: 3) == "Integrations" && picker.label(forSegment: 4) == "2FA")
            picker.selectedSegment = 3
            precondition(picker.sendAction(picker.action, to: picker.target))
            let mcp = elements(view, NativeSwitch.self).first { $0.identifier?.rawValue == "mcp_codex_enabled" }!
            precondition(mcp.isEnabled && mcp.state == .on)
            let copy = elements(view, NSButton.self).first { $0.identifier?.rawValue == "copyMCPConfiguration" }!
            precondition(copy.title.isEmpty && copy.imagePosition == .imageOnly && copy.image != nil)
            precondition(copy.accessibilityLabel() == "Copy MCP configuration" && copy.toolTip == copy.accessibilityLabel())
            let header = copy.superview as! NSStackView
            precondition(header.arrangedSubviews.last === copy)
            let detail = elements(header, NSTextField.self).first { $0.stringValue == "Starts when a client connects." }!
            precondition(header.convert(detail.bounds, from: detail).maxX < copy.frame.minX)
            precondition(copy.sendAction(copy.action, to: copy.target))
            let data = pasteboard.string(forType: .string)!.data(using: .utf8)!
            let config = try! JSONSerialization.jsonObject(with: data) as! [String: [String: [String: Any]]]
            let server = config["mcpServers"]!["windows-app-autologin"]!
            precondition(server["command"] as? String == Bundle.main.executableURL?.path)
            precondition(server["args"] as? [String] == ["--mcp"])
            if changed {
                mcp.state = .off
                precondition(mcp.sendAction(mcp.action, to: mcp.target))
            }
            NativeCore.request(["op": "accounts.delete", "id": "second"]) { _ in }

            var closed = false
            if changed {
                NativeCore.drain { preconditionFailure("A cancelled close must not complete") }
                NativeCore.cancelDrain()
            }
            NativeCore.drain { closed = true }
            precondition(!closed)
            test.account.signal()
            wait("Second account write takes priority over coalesced Settings") {
                test.requests("accounts.delete").count == priorAccounts + 2
            }
            precondition(!closed && test.requests("settings.set").count == priorSettings)
            test.account.signal()
            if changed {
                wait("Accepted Security preference survives Close and account writes") {
                    test.requests("settings.set").count == priorSettings + 1
                }
                precondition(!closed && test.requests("settings.set").last?["values"] as? [String: Bool]
                             == ["use_keyring": false, "require_password_prompt_focus": true, "mcp_codex_enabled": false])
                test.save.signal()
            }
            wait("Close drains every accepted change") { closed }
            precondition(test.requests("settings.set").count == priorSettings + (changed ? 1 : 0))
            precondition((test.config()?["settings"] as? [String: Bool])?["use_keyring"] == !changed)
            precondition(focus.state == (changed ? .on : .off) && mcp.state == (changed ? .off : .on))
            precondition(((test.config()?["settings"] as? [String: Bool])?["mcp_codex_enabled"] ?? true) == !changed)
            if changed { precondition(status == Fixture.codexRegistrationFailure) }
            NativeCore.cancelDrain()
            withExtendedLifetime(controller) {}
        }
    }
}

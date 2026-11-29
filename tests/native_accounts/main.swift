import AppKit

private func secondaryEvent(_ type: NSEvent.EventType, button: Int, at point: NSPoint,
                            in window: NSWindow, flags: NSEvent.ModifierFlags = []) -> NSEvent {
    let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: flags,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    let cg = event.cgEvent!
    cg.setIntegerValueField(.mouseEventButtonNumber, value: Int64(button))
    return NSEvent(cgEvent: cg)!
}

// This executable instantiates only offscreen AppKit controls. The local callbacks
// substitute fixture results for credential storage, Carbon, AX, and the supervisor.
private let logLock = NSLock()
private var requests: [[String: Any]] = []
private var rejectDraft = true
private var captureGranted = false
private var lookupStarts = 0
private let toggleBatchStarted = DispatchSemaphore(value: 0)
private let resumeToggleBatch = DispatchSemaphore(value: 0)
private let writeDuringEnter = DispatchSemaphore(value: 0)
private let finishWriteDuringEnter = DispatchSemaphore(value: 0)
private var tailEnabled = true
private var tailAtBarrier: Bool?
private var tailAttempted = false
private let partialDevices = "Fixture list may be incomplete"
private let devicesFailure = "Could not read the device list from Windows App. Open the Devices tab in the intended work profile and wait for its desktops to appear, then refresh the list."
private var deviceReplies = [
    """
    {"open":[{"name":"Open Desktop","title":"Open Desktop (multiple windows)","owner":"","id":"open-window","ambiguous":true}],
     "saved":[{"name":"Office","title":"Office","owner":"Work","id":"workspace:1","remote_pc":"desk.test","ambiguous":false}],
     "notices":["\(partialDevices)"]}
    """,
    #"{"error":"\#(devicesFailure)"}"#,
    #"{"open":[],"saved":[],"notices":[]}"#,
    """
    {"open":[{"name":"Office","title":"Office","owner":"Work","id":"workspace:1","remote_pc":"desk.test"}],
     "saved":[{"name":"Office","title":"Office","owner":"Work","id":"workspace:1","remote_pc":"desk.test"}],"notices":[]}
    """
]

@_cdecl("waal_telegram_mutation_timeout_ms") func fixtureTelegramTimeout() -> UInt64 { 25_000 }
@_cdecl("waal_password_capacity") func fixturePasswordCapacity() -> Int { 4096 }

@_cdecl("waal_validate_account_input")
func fakeValidate(_ bytes: UnsafePointer<UInt8>, _ length: Int) -> UnsafeMutablePointer<CChar>? {
    precondition(Thread.isMainThread)
    let input = try! JSONSerialization.jsonObject(with: Data(bytes: bytes, count: length)) as! [String: Any]
    if let kind = input["kind"] as? String, ["delete", "toggleIdentity"].contains(kind),
       let account = input["account"] as? [String: Any], let id = account["id"] as? String {
        if id.isEmpty { return strdup("Missing account ID") }
        let records = input["accounts"] as! [[String: Any]]
        if records.filter({ ($0["id"] as? String)?.utf8.elementsEqual(id.utf8) == true }).count > 1 {
            return strdup("This account cannot be identified uniquely")
        }
    }
    if input["kind"] as? String == "shortcut", let draft = input["account"] as? [String: Any],
       let chord = draft["desktop_shortcut"] as? [String: Any], chord["key"] as? String == "A" {
        return strdup("Fixture shortcut is unavailable")
    }
    if input["kind"] as? String == "save" {
        let original = input["original"] as! [String: Any]
        precondition(original["id"] as? String == "fixture-id")
        precondition(input["passwordBytes"] as? Int == 7)
        if rejectDraft { return strdup("An enabled account with this email already exists") }
    }
    return nil
}

@_cdecl("waal_native_request")
func fakeRequest(_ bytes: UnsafePointer<UInt8>, _ size: Int, _ secret: UnsafeMutablePointer<UInt8>?,
                 _ secretSize: Int) -> UnsafeMutablePointer<CChar>? {
    precondition(!Thread.isMainThread)
    let command = try! JSONSerialization.jsonObject(with: Data(bytes: bytes, count: size)) as! [String: Any]
    let fixtureBarrier = command["id"] as? String == "toggle-queue-barrier"
    if command["id"] as? String == "write-during-enter" {
        writeDuringEnter.signal()
        precondition(finishWriteDuringEnter.wait(timeout: .now() + 8) == .success)
        return strdup("{}")
    }
    if command["op"] as? String == "accounts.save" && !fixtureBarrier {
        precondition(secretSize == 7 && secret != nil)
        precondition(!command.values.contains { ($0 as? String) == "fixture" })
    } else {
        precondition(secret == nil && secretSize == 0)
    }
    logLock.lock()
    requests.append(command)
    let granted = captureGranted
    let devices = command["op"] as? String == "accounts.devices" ? deviceReplies.removeFirst() : nil
    logLock.unlock()
    if command["op"] as? String == "accounts.delete", command["id"] as? String == "stale-delete" {
        return strdup(#"{"config":{"accounts":[],"_storageReady":true},"warning":"Account no longer exists"}"#)
    }
    if fixtureBarrier {
        tailAtBarrier = tailEnabled
        return strdup("{}")
    }
    if let intents = command["intents"] as? [[String: Any]], let first = intents.first {
        if first["id"] as? String == "rejected-toggle" {
            toggleBatchStarted.signal()
            precondition(resumeToggleBatch.wait(timeout: .now() + 5) == .success)
            if let tail = intents.dropFirst().first, nativeToggleCurrent(tail["sequence"] as! UInt64) {
                tailAttempted = true
                tailEnabled = tail["enabled"] as! Bool
                return strdup("{}")
            }
            return strdup(#"{"warning":"Rejected toggle","failedToggleSequence":\#(first["sequence"]!)}"#)
        }
        if first["id"] as? String == "tail-toggle" { tailEnabled = first["enabled"] as! Bool }
    }
    if command["op"] as? String == "accounts.screenPermission" {
        return strdup(granted ? #"{"granted":true,"supported":true}"# : #"{"granted":false,"supported":true}"#)
    }
    if let devices { return strdup(devices) }
    if command["op"] as? String == "accounts.remotePC" {
        if (command["account"] as? [String: Any])?["id"] as? String == "confirm-address" {
            return strdup(#"{"remote_pc":"preview.example.test","confirm":true}"#)
        }
        return strdup(#"{"remote_pc":"desk.test","confirm":false}"#)
    }
    if command["op"] as? String == "accounts.setEnabled",
       let intents = command["intents"] as? [[String: Any]], intents.first?["id"] as? String == "closing-toggle" {
        return strdup(#"{"config":{"_storageReady":true,"accounts":[{"id":"closing-toggle","username":"updated@example.test","enabled":false}]}}"#)
    }
    return strdup("{}")
}

@_cdecl("waal_native_free") func fakeFree(_ pointer: UnsafeMutablePointer<CChar>?) { free(pointer) }
@_cdecl("waal_native_select_lookup") func fakeSelect(_ bytes: UnsafePointer<UInt8>?, _ size: Int) {
    precondition(Thread.isMainThread)
    if bytes != nil && size > 0 { lookupStarts += 1 }
}
private func waitFor(_ check: () -> Bool) {
    let deadline = Date().addingTimeInterval(3)
    while !check() && Date() < deadline {
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
    }
    precondition(check())
}
private func atIdle() { waitFor { NativeCore.pending == 0 } }

private func descendants(_ node: NSView) -> [NSView] {
    node.subviews + node.subviews.flatMap(descendants)
}
private func choose(_ control: NSControl) {
    guard let action = control.action else { fatalError("Missing control action") }
    precondition(control.sendAction(action, to: control.target))
}

private func verifyHelpLayout(for button: NSButton, in window: NSWindow) -> (summary: NSTextField, lastDetail: NSTextField) {
    let surface = (window.contentView as! NativeZoomHost).content
    surface.layoutSubtreeIfNeeded()
    let popup = descendants(surface).compactMap { $0 as? NSScrollView }.first { $0.identifier?.rawValue == "accountHelp" }!
    let document = popup.documentView!
    let fields = descendants(document).compactMap { $0 as? NSTextField }
    let title = String(button.accessibilityLabel()!.dropFirst("About ".count))
    let headings = ["VM device": ["Remote PC", "Reconnect"], "Reconnect when locked": ["When it runs"],
                    "Move mouse in VM": ["Which window"], "Use iPhone": ["On your iPhone", "Device"]][title]!
    let groups = button.accessibilityHelp()!.components(separatedBy: "\n\n")
    let details = groups.dropFirst().map { $0.components(separatedBy: "\n") }
    precondition(details.allSatisfy { $0.count == 2 } && details.map { $0[0] } == headings)
    let ordered = ([title, groups[0]] + details.flatMap { $0 }).map { text in fields.first { $0.stringValue == text }! }
    precondition(ordered.allSatisfy(\.isSelectable))
    func rect(_ view: NSView) -> NSRect { view.convert(view.bounds, to: document) }
    func above(_ first: NSView, _ second: NSView) -> Bool {
        document.isFlipped ? rect(first).maxY <= rect(second).minY : rect(first).minY >= rect(second).maxY
    }
    let divider = descendants(document).compactMap { $0 as? NSBox }.first { $0.boxType == .separator }!
    precondition(above(ordered[1], divider) && above(divider, ordered[2]))
    precondition(zip(ordered, ordered.dropFirst()).allSatisfy { above($0.0, $0.1) },
                 "Each heading and its text should occupy a separate row in the help for \(title)")
    for field in ordered {
        let wrapped = field.cell!.cellSize(forBounds: .init(x: 0, y: 0, width: field.bounds.width, height: 10000))
        precondition(field.bounds.height + 1 >= wrapped.height && rect(field).minX >= 9 &&
                     rect(field).maxX <= popup.contentView.bounds.width - 9, "Clipped help for \(title)")
    }
    precondition(surface.bounds.contains(popup.convert(popup.bounds, to: surface)))
    return (ordered[1], ordered.last!)
}

private func hostAccountTable(_ table: AccountsController) -> NSWindow {
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 550, height: 260),
                          styleMask: [.titled], backing: .buffered, defer: false)
    window.contentView!.addSubview(table.view)
    return window
}

private func verifyDraftButtonHover(in editor: NSWindow) {
    final class PointerWindow: NSWindow {
        var pointer = NSPoint.zero
        var fixtureKey = true
        override var mouseLocationOutsideOfEventStream: NSPoint { pointer }
        override var isKeyWindow: Bool { fixtureKey }
    }
    let root = editor.contentView!
    let window = PointerWindow(contentRect: root.bounds, styleMask: [.titled], backing: .buffered, defer: false)
    editor.contentView = nil
    window.contentView = root
    defer {
        precondition(!window.isVisible && !editor.isVisible)
        window.contentView = nil
        editor.contentView = root
    }
    root.layoutSubtreeIfNeeded()
    let buttons = descendants(root).compactMap { $0 as? AccountFormButton }
    let record = buttons.first { $0.title == "Record Shortcut" }!
    let cancel = buttons.first { $0.title == "Cancel" }!
    func center(_ button: NSButton) -> NSPoint {
        button.convert(NSPoint(x: button.bounds.midX, y: button.bounds.midY), to: nil)
    }
    func notify(_ type: NSEvent.EventType, _ button: NSButton, at location: NSPoint) {
        let event = NSEvent.enterExitEvent(with: type, location: location, modifierFlags: [], timestamp: 1,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, trackingNumber: 0, userData: nil)!
        if type == .mouseEntered { button.mouseEntered(with: event) } else { button.mouseExited(with: event) }
    }
    func fill(_ button: NSButton) -> Int {
        let bitmap = button.bitmapImageRepForCachingDisplay(in: button.bounds)!
        button.cacheDisplay(in: button.bounds, to: bitmap)
        let color = bitmap.colorAt(x: 5, y: bitmap.pixelsHigh / 2)!.usingColorSpace(.sRGB)!
        return Int((255 * color.redComponent).rounded())
    }

    // Layout can queue enters for both controls before the editor reaches its
    // final frame. Neither tracking callback describes the current pointer.
    let margin = root.convert(NSPoint(x: 2, y: 2), to: nil)
    window.pointer = margin
    for button in [record, cancel] { notify(.mouseEntered, button, at: center(button)) }
    precondition(fill(record) == 255 && fill(cancel) == 255, "\(editor.title) highlighted buttons under a stale tracking event")
    for (button, other) in [(record, cancel), (cancel, record)] {
        window.pointer = center(button)
        notify(.mouseEntered, button, at: window.pointer)
        notify(.mouseEntered, other, at: center(other))
        precondition(fill(button) < 255 && fill(other) == 255, "Only the button under the pointer should be highlighted")
        // An ordered-out view can stay dirty. Observe a fresh redraw request on
        // the real button before sampling its fill (cacheDisplay forces a draw).
        var redrawRequested = false
        let redraw = button.observe(\.needsDisplay, options: .new) { _, change in
            if change.newValue == true { redrawRequested = true }
        }
        for key in [false, true] {
            window.fixtureKey = key
            let change = key ? NSWindow.didBecomeKeyNotification : NSWindow.didResignKeyNotification
            redrawRequested = false
            NotificationCenter.default.post(name: change, object: window)
            precondition(redrawRequested, "\(editor.title) did not invalidate \(button.title) when window key status changed to \(key)")
            precondition((fill(button) < 255) == key && fill(other) == 255,
                         "Only a key window should show hover under the stationary pointer")
        }
        redraw.invalidate()
        let down = NSEvent.mouseEvent(with: .leftMouseDown, location: window.pointer, modifierFlags: [],
            timestamp: 2, windowNumber: window.windowNumber, context: nil, eventNumber: 2, clickCount: 1, pressure: 1)!
        button.mouseDown(with: down)
        precondition(button.isHighlighted)
        window.fixtureKey = false
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: window)
        precondition(!button.isHighlighted && fill(button) == 255, "Losing focus should clear a held press")
        window.fixtureKey = true
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        window.pointer = margin
        notify(.mouseExited, button, at: margin)
        precondition(fill(button) == 255, "Leaving the button should restore its idle fill")
    }
}

_ = NSApplication.shared
let passwordFixture = NativePasswordField()
let fourByteScalar = "🔐"
let fullPrefix = String(repeating: "a", count: 4092)
let partialPrefix = String(repeating: "a", count: 4094)
for (raw, expected) in [("sëcrêt" + fourByteScalar, "sëcrêt" + fourByteScalar),
                        ("a\r\nb\nc" + fourByteScalar, "abc" + fourByteScalar),
                        (partialPrefix + fourByteScalar + "x", partialPrefix),
                        (fullPrefix + fourByteScalar + "x", fullPrefix + fourByteScalar)] {
    passwordFixture.stringValue = raw
    precondition(passwordFixture.cell?.accessibilitySubrole() == .secureTextField && passwordFixture.cell?.accessibilityValue() == nil)
    precondition(waal_native_password_length(passwordFixture) == expected.utf8.count)
    var size = 0
    let bytes = waal_copy_native_password(passwordFixture, &size)!
    precondition(Array(UnsafeBufferPointer(start: bytes, count: size)) == Array(expected.utf8))
    waal_clear_native_password(bytes, size)
    waal_normalize_password_field(passwordFixture)
    precondition(passwordFixture.stringValue == expected)
}
passwordFixture.stringValue = ""
let account = AccountRecord(["id": "fixture-id", "username": "account@example.test",
                             "has_saved_password": true, "move_mouse_in_vm": true])
let owner = AccountsController(config: ["accounts": [account.fields]])
// Rust lays out both editor variants from the same sign-in grid. A device
// adds the two switches, without changing the width or truncating its label.
do {
    let linked = AccountRecord(["id": "editor-layout", "username": "sample@example.test",
        "vm_device_id": "open-window", "vm_target": "Office", "remote_pc": "desktop.test",
        "reconnect_locked_vm": false])
    for (draftAccount, existing, height) in [(AccountRecord(), false, CGFloat(392)), (linked, true, 468)] {
        let draft = AccountDraftEditor(draftAccount, existing: existing, owner: owner)
        draft.fitContent(in: .init(width: 800, height: 900))
        let window = draft.window!
        let content = window.contentView!
        content.layoutSubtreeIfNeeded()
        precondition(content.bounds.size == NSSize(width: 480, height: height))
        let views = descendants(content)
        let picker = views.compactMap { $0 as? NSPopUpButton }.first!
        let frame = picker.convert(picker.bounds, to: content)
        precondition(frame.minX == 126 && frame.width == 336 && frame.height == 28)
        let caption = views.compactMap { $0 as? NSTextField }.first { $0.stringValue == "VM device" }!
        precondition(caption.bounds.width >= caption.cell!.cellSize.width, "VM device must be fully visible beside its info button")
        if existing {
            let infoButtons = views.compactMap { $0 as? NSButton }.filter { $0.accessibilityLabel()?.hasPrefix("About ") == true }
            precondition(infoButtons.count == 4)
            for width in [480, 300] {
                draft.fitContent(in: .init(width: width, height: 900))
                for button in infoButtons {
                    choose(button)
                    _ = verifyHelpLayout(for: button, in: window)
                    if width == 300 && button.accessibilityLabel() == "About VM device" {
                        draft.fitContent(in: .init(width: width, height: 160))
                        let help = verifyHelpLayout(for: button, in: window)
                        let scroll = help.lastDetail.enclosingScrollView!
                        precondition(scroll.documentView!.bounds.height > scroll.contentView.bounds.height)
                        help.lastDetail.scrollToVisible(help.lastDetail.bounds)
                        precondition(!help.lastDetail.visibleRect.isEmpty, "The last help section must be reachable by scrolling")
                        draft.fitContent(in: .init(width: width, height: 900))
                    }
                    choose(button)
                }
            }
        }
        let input = views.compactMap { $0 as? NativePasswordField }.first!
        precondition(window.makeFirstResponder(input))
        precondition(input.superview?.layer?.borderColor == NativeTheme.accent.cgColor,
                     "Focusing an empty input must paint its border before the first keystroke")
        precondition(window.makeFirstResponder(nil) && input.superview?.layer?.borderColor == NativeTheme.stroke.cgColor)
        precondition(!window.isVisible && !window.isKeyWindow)
        draft.fitContent(in: .init(width: 800, height: 900))
        verifyDraftButtonHover(in: window)
        draft.close()
    }
}
private func verifyInputMethodNavigation() {
    final class Composition: NSTextInputContext {
        var events: [UInt16] = []
        var returnCommand: Selector?
        var commit: String?
        override func handleEvent(_ event: NSEvent) -> Bool {
            events.append(event.keyCode)
            if let commit { client.insertText(commit, replacementRange: NSRange(location: NSNotFound, length: 0)) }
            if let returnCommand { client.doCommand(by: returnCommand) }
            return true
        }
    }
    final class ComposingEmail: AccountEmailEditor {
        var composing = false
        lazy var composition = Composition(client: self)
        override func hasMarkedText() -> Bool { composing }
        override var inputContext: NSTextInputContext? { composing ? composition : super.inputContext }
    }
    let draft = AccountDraftEditor(account, existing: true, owner: owner)
    let window = draft.window!
    let field = descendants(window.contentView!).compactMap { $0 as? NativePasswordField }.first!
    field.stringValue = "fixture"
    let text = ComposingEmail(frame: .init(x: 0, y: 0, width: 100, height: 30))
    window.contentView!.addSubview(text)
    precondition(window.makeFirstResponder(text))
    text.composing = true
    func send(_ code: UInt16, _ character: String) {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: character, charactersIgnoringModifiers: character,
            isARepeat: false, keyCode: code)!
        if !window.performKeyEquivalent(with: event) { window.sendEvent(event) }
    }
    send(48, "\t")
    send(53, "\u{1b}")
    precondition(text.composition.events == [48, 53] && window.firstResponder === text && !field.stringValue.isEmpty,
                 "Keys consumed by the input method must keep the account draft and focus")
    text.composition.commit = "名"
    text.composition.returnCommand = #selector(NSResponder.insertTab(_:))
    send(48, "\t")
    precondition(text.string == "名" && window.firstResponder === text,
                 "A key used to commit a candidate must not also navigate the form")
    text.composition.commit = nil
    text.composition.returnCommand = #selector(NSResponder.cancelOperation(_:))
    send(53, "\u{1b}")
    precondition(field.stringValue.isEmpty, "An Escape passed back by the input method must close the editor")
    precondition(!window.isVisible && !window.isKeyWindow)
}
verifyInputMethodNavigation()
do {
    for flags: NSEvent.ModifierFlags in [[], .shift, .option, [.shift, .option], .command, .control] {
        let draft = AccountDraftEditor(account, existing: true, owner: owner)
        let window = draft.window!
        let fields = descendants(window.contentView!)
        let password = fields.compactMap { $0 as? NativePasswordField }.first!
        password.stringValue = "fixture"
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
            isARepeat: false, keyCode: 53)!
        if !window.performKeyEquivalent(with: event) { window.sendEvent(event) }
        precondition(password.stringValue.isEmpty == flags.intersection([.command, .control]).isEmpty,
                     "Editor Escape did not handle modifiers \(flags.rawValue) like Rust")
        draft.close()
    }
}
let editor = AccountDraftEditor(account, existing: true, owner: owner, focusDevice: true)
let editorWindow = editor.window!
precondition(!editorWindow.isVisible)
precondition(editorWindow.styleMask.contains(.miniaturizable) && editorWindow.standardWindowButton(.miniaturizeButton)?.isEnabled == true)
precondition(!editorWindow.styleMask.contains(.resizable))
precondition(editorWindow.initialFirstResponder is NSPopUpButton)
let controls = descendants(editorWindow.contentView!)
let helpButtons = controls.compactMap { $0 as? NSButton }.filter { $0.accessibilityLabel()?.hasPrefix("About ") == true }
precondition(helpButtons.count == 4)
editorWindow.contentView?.layoutSubtreeIfNeeded()
let hover = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [], timestamp: 0,
    windowNumber: 0, context: nil, eventNumber: 0, trackingNumber: 0, userData: nil)!
private func verifySwitchHitArea(_ toggle: NativeSwitch) {
    precondition(toggle.bounds.size == NSSize(width: 40, height: 30), "Wrong switch target: \(toggle.bounds)")
    for y in [toggle.bounds.minY + 1, toggle.bounds.maxY - 1] {
        let point = toggle.convert(NSPoint(x: toggle.bounds.midX, y: y), to: toggle.superview)
        precondition(toggle.hitTest(point) === toggle, "The padding above and below the track must accept clicks")
    }
}
for toggle in controls.compactMap({ $0 as? NativeSwitch }) where !toggle.isHiddenOrHasHiddenAncestor {
    verifySwitchHitArea(toggle)
}
for button in helpButtons {
    if !button.isHiddenOrHasHiddenAncestor {
        precondition(button.bounds.size == NSSize(width: 24, height: 28),
                     "\(button.accessibilityLabel() ?? "") hit area \(button.bounds.size)")
    }
    button.mouseEntered(with: hover)
    precondition(button.layer?.borderWidth == 1 && button.layer?.backgroundColor != nil)
    if !button.isHiddenOrHasHiddenAncestor {
        choose(button)
        button.mouseExited(with: hover)
        precondition(button.toolTip == nil && button.layer?.borderWidth == 1)
        func textFields() -> [NSTextField] { descendants(editorWindow.contentView!).compactMap { $0 as? NSTextField } }
        let (summary, detail) = verifyHelpLayout(for: button, in: editorWindow)
        detail.selectText(nil)
        let reader = detail.currentEditor() as! NativeLabelTextView
        reader.selectedRange = .init(location: 2, length: 0)
        let board = NSPasteboard.withUniqueName()
        precondition(reader.copy(to: board) && board.string(forType: .string) == detail.stringValue)
        board.releaseGlobally()
        if button.accessibilityLabel() == "About VM device" {
            let selected = NSRange(location: 5, length: 3)
            reader.setSelectedRange(selected, affinity: .upstream, stillSelecting: false)
            editor.updateDeviceHelp(accountCount: 2)
            precondition(detail.stringValue == "With multiple accounts, the address identifies the locked desktop." &&
                         detail.currentEditor() === reader)
            precondition(reader.selectedRange() == selected && reader.selectionAffinity == .upstream)
            precondition((reader.string as NSString).substring(with: selected) == "mul")
            precondition(summary.stringValue == "Enter and your shortcut open this desktop.")
            editor.updateDeviceHelp(accountCount: 1)
            precondition((reader.string as NSString).substring(with: reader.selectedRange()) == "one")
        }
        let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: editorWindow.windowNumber, context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
            isARepeat: false, keyCode: 53)!
        precondition(editorWindow.performKeyEquivalent(with: escape))
        precondition(!textFields().contains { $0 === detail } && !editorWindow.isVisible && !editorWindow.isKeyWindow)
    } else { button.mouseExited(with: hover) }
    precondition(button.toolTip == button.accessibilityLabel() && button.layer?.borderWidth == 0)
}
do {
    let info = helpButtons.first { $0.accessibilityLabel() == "About VM device" }!
    let surface = (editorWindow.contentView as! NativeZoomHost).content
    let observer = surface.gestureRecognizers.first as! AccountEditorClickObserver
    func event(_ type: NSEvent.EventType, _ point: NSPoint, _ time: Double) -> NSEvent {
        NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
            windowNumber: editorWindow.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    let edge = info.convert(NSPoint(x: info.bounds.maxX + 5, y: info.bounds.midY), to: nil)
    for shouldOpen in [true, false] {
        let down = event(.leftMouseDown, edge, 8), up = event(.leftMouseUp, edge, 8.1)
        let root = editorWindow.contentView!
        precondition(root.hitTest(root.superview!.convert(edge, from: nil)) === info)
        observer.mouseDown(with: down); info.mouseDown(with: down)
        observer.mouseUp(with: up); info.mouseUp(with: up)
        precondition((info.toolTip == nil) == shouldOpen,
                     "A second click at the same outer edge must close the help popup")
    }
    choose(info)
    let outside = surface.convert(NSPoint(x: 2, y: 2), to: nil)
    let far = NSPoint(x: outside.x + 12, y: outside.y)
    observer.mouseDown(with: event(.leftMouseDown, outside, 10))
    precondition(info.toolTip == nil, "Pressing outside the help popup must wait for a completed click")
    observer.mouseUp(with: event(.leftMouseUp, outside, 11))
    observer.mouseDown(with: event(.leftMouseDown, outside, 12))
    observer.mouseDragged(with: event(.leftMouseDragged, far, 12.1))
    observer.mouseDragged(with: event(.leftMouseDragged, outside, 12.2))
    observer.mouseUp(with: event(.leftMouseUp, outside, 12.3))
    precondition(info.toolTip == nil, "A long hold or drag must preserve the open popup")
    observer.otherMouseDown(with: event(.otherMouseDown, outside, 13))
    observer.otherMouseUp(with: event(.otherMouseUp, outside, 13.2))
    precondition(info.toolTip != nil, "A completed middle click outside must dismiss the popup")
    choose(info)
    let anchor = info.convert(NSPoint(x: info.bounds.midX, y: info.bounds.midY), to: nil)
    observer.rightMouseDown(with: event(.rightMouseDown, anchor, 14))
    observer.rightMouseUp(with: event(.rightMouseUp, anchor, 14.1))
    precondition(info.toolTip != nil, "A secondary click on the anchor counts as outside the popup")
    choose(info)
    let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .shift, timestamp: 15,
        windowNumber: editorWindow.windowNumber, context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
        isARepeat: false, keyCode: 53)!
    precondition(editorWindow.performKeyEquivalent(with: escape) && info.toolTip != nil)
}
do {
    let window = editorWindow as! AccountEditorWindow
    let email = controls.compactMap { $0 as? NSTextField }.first { $0.accessibilityLabel() == "Email" && $0.isEditable }!
    let caption = controls.compactMap { $0 as? NSTextField }.first { $0.stringValue == "Email" }!
    let info = helpButtons.first { $0.accessibilityLabel() == "About VM device" }!
    for button in [1, 2] {
        func send(_ type: NSEvent.EventType, to field: NSTextField, at index: Int, flags: NSEvent.ModifierFlags = []) {
            let frame = field.accessibilityFrame(for: .init(location: index, length: 1))
            let point = window.convertPoint(fromScreen: .init(x: frame.minX + 0.1, y: frame.midY))
            let event = secondaryEvent(type, button: button, at: point, in: window, flags: flags)
            precondition(window.trackTextSelection(event) { preconditionFailure("Native text menu was invoked") })
        }
        let down: NSEvent.EventType = button == 1 ? .rightMouseDown : .otherMouseDown
        let move: NSEvent.EventType = button == 1 ? .rightMouseDragged : .otherMouseDragged
        let up: NSEvent.EventType = button == 1 ? .rightMouseUp : .otherMouseUp
        choose(info)
        send(down, to: caption, at: 1)
        precondition(info.toolTip == nil)
        send(up, to: caption, at: 1)
        precondition(info.toolTip != nil, "Clicking a selectable caption must still dismiss the open help")
        send(down, to: email, at: 2)
        precondition(email.currentEditor()?.selectedRange == .init(location: 2, length: 0))
        send(move, to: email, at: 6)
        send(up, to: email, at: 6)
        precondition(email.currentEditor()?.selectedRange == .init(location: 2, length: 4))
        send(down, to: email, at: 1, flags: .shift)
        send(up, to: email, at: 1, flags: .shift)
        precondition(email.currentEditor()?.selectedRange == .init(location: 1, length: 1))
    }
    window.makeFirstResponder(nil)
    precondition(!window.isVisible && !window.isKeyWindow)
}
for title in ["Email", "Password", "VM device"] {
    let control = controls.compactMap { $0 as? NSControl }.first { $0.accessibilityLabel() == title }!
    precondition(control.cell?.isAccessibilityElement() == true && control.cell?.accessibilityLabel() == title)
}
for title in ["Email", "Password", "VM device", "Remote PC", "Open desktop"] {
    let caption = controls.compactMap { $0 as? NSTextField }.first { $0.stringValue == title }!
    let field: NSControl
    switch title {
    case "Open desktop": field = controls.compactMap { $0 as? ShortcutButton }.first!
    case "Remote PC": field = controls.compactMap { $0 as? NSTextField }.first { $0.stringValue == "No address" }!
    default: field = controls.compactMap { $0 as? NSControl }.first { $0.accessibilityLabel() == title }!
    }
    let accessibleCaption = NSAccessibility.unignoredDescendant(of: caption) as AnyObject?
    precondition(accessibleCaption != nil && (field.cell?.accessibilityTitleUIElement() as AnyObject?) === accessibleCaption,
                 "The accessible field must link to its visible caption: \(title)")
}
for revealed in [false, true] {
    let discarded = AccountDraftEditor(account, existing: true, owner: owner)
    let window = discarded.window!
    let controls = descendants(window.contentView!)
    let field = controls.compactMap { $0 as? NativePasswordField }.first!
    precondition(window.makeFirstResponder(field))
    let editor = field.currentEditor() as! NSTextView
    editor.insertText("fixture", replacementRange: NSRange(location: NSNotFound, length: 0))
    let eye = controls.compactMap { $0 as? NSButton }.first { $0.toolTip == "Show password" }!
    if revealed {
        discarded.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification, object: window))
        choose(eye)
    }
    precondition(eye.toolTip == (revealed ? "Hide password" : "Show password"))
    precondition(!editor.allowsUndo && editor.undoManager?.canUndo != true && !window.isVisible && !window.isKeyWindow)
    discarded.close()
    precondition(eye.toolTip == "Show password" && editor.undoManager?.canUndo != true
                 && editor.string.isEmpty && field.stringValue.isEmpty,
                 "Closing the draft must clear its active secure field editor as well as the cell")
}
let ordinaryDraft = AccountDraftEditor(account, existing: true, owner: owner)
let ordinaryWindow = ordinaryDraft.window!
let ordinaryEmail = descendants(ordinaryWindow.contentView!).compactMap { $0 as? NSTextField }
    .first { $0.accessibilityLabel() == "Email" }!
precondition(ordinaryWindow.makeFirstResponder(ordinaryEmail))
ordinaryDraft.didOpen()
precondition(ordinaryEmail.currentEditor() == nil && ordinaryWindow.firstResponder === ordinaryWindow)
do {
    let views = descendants(ordinaryWindow.contentView!)
    func action(_ name: String) -> NSControl {
        views.compactMap { $0 as? NSControl }.first {
            ($0 is NSButton || $0 is NativeSwitch || ($0 as? NSTextField)?.isEditable == true)
                && ($0.accessibilityLabel() == name || ($0 as? NSButton)?.title == name)
        }!
    }
    func key(_ code: UInt16, _ characters: String, _ modifiers: NSEvent.ModifierFlags = []) -> NSEvent {
        NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
            windowNumber: ordinaryWindow.windowNumber, context: nil, characters: characters,
            charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)!
    }
    let forward = key(48, "\t"), backward = key(48, "\u{19}", .shift)
    func tab(_ event: NSEvent, to name: String) {
        ordinaryWindow.sendEvent(event)
        let control = action(name)
        let focused = ordinaryWindow.firstResponder
        let fieldHasFocus = (focused as? NSTextView).map { (control as? NSTextField)?.currentEditor() === $0 } ?? false
        precondition(focused === control || fieldHasFocus, "Expected focus on \(name), got \(String(describing: focused))")
    }
    let cycle = ["Email", "Password", "Show password", "About VM device", "VM device", "Record Shortcut",
                 "Use iPhone", "About Use iPhone", "Save", "Cancel"]
    for name in cycle { tab(forward, to: name) }
    tab(forward, to: "Email")
    let text = ordinaryEmail.currentEditor() as! NSTextView
    let originalEmail = text.string
    precondition(!text.isAutomaticTextReplacementEnabled && !text.isAutomaticSpellingCorrectionEnabled
                 && !text.isAutomaticTextCompletionEnabled && !text.isAutomaticQuoteSubstitutionEnabled
                 && !text.isAutomaticDashSubstitutionEnabled && !text.smartInsertDeleteEnabled,
                 "System typing preferences must not rewrite an account address")
    precondition(text.selectedRange() == NSRange(location: originalEmail.utf16.count, length: 0),
                 "Entering Email with Tab must place a caret after the address")
    text.setSelectedRange(NSRange(location: 1, length: 3))
    tab(forward, to: "Password")
    tab(backward, to: "Email")
    precondition(text.selectedRange() == NSRange(location: 1, length: 3), "Tab must restore the previous selection")
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    board.setString("X\r\nY\nZ\rW", forType: .string)
    precondition(text.readSelection(from: board))
    let pasted = (originalEmail as NSString).replacingCharacters(in: .init(location: 1, length: 3), with: "X Y Z W")
    precondition(text.string == pasted, "Windows, Mac and Unix clipboard line endings each become a single space")
    tab(forward, to: "Password")
    tab(backward, to: "Email")
    let undo = NSMenuItem(title: "Undo", action: NSSelectorFromString("undo:"), keyEquivalent: "z")
    let redo = NSMenuItem(title: "Redo", action: NSSelectorFromString("redo:"), keyEquivalent: "Z")
    precondition(text.validateMenuItem(undo) && !text.validateMenuItem(redo))
    precondition(text.tryToPerform(undo.action!, with: undo) && text.string == originalEmail)
    precondition(text.validateMenuItem(redo) && text.tryToPerform(redo.action!, with: redo) && text.string == pasted)
    for redo in [key(16, "y", .command), key(6, "Z", [.command, .shift])] {
        precondition(ordinaryWindow.performKeyEquivalent(with: key(6, "z", .command))
                     && text.string == originalEmail)
        precondition(ordinaryWindow.performKeyEquivalent(with: redo) && text.string == pasted,
                     "Command-Y and Shift-Command-Z must both redo an email edit")
    }
    text.keyDown(with: key(36, "\r", .control))
    precondition(ordinaryEmail.currentEditor() === text && text.string == pasted)
    text.keyDown(with: key(76, "\u{3}"))
    precondition(ordinaryWindow.firstResponder === ordinaryWindow && ordinaryEmail.stringValue == pasted)
    tab(forward, to: "Email")
    precondition(!NativeNavigationControl.handleKey(key(124, "\u{f703}"), in: ordinaryWindow),
                 "The email field must retain horizontal caret movement")
    for name in cycle.reversed() { tab(backward, to: name) }
    ordinaryDraft.setStorageReady(false, reason: "Fixture storage unavailable")
    tab(backward, to: "Cancel")
    tab(backward, to: "About Use iPhone")
    let save = action("Save"), cancel = action("Cancel")
    precondition(cancel.convert(cancel.bounds, to: nil).midX < save.convert(save.bounds, to: nil).midX)
}
precondition(!ordinaryWindow.isVisible && !ordinaryWindow.isKeyWindow)
do {
    final class CommandProbe: AccountEmailEditor {
        var received: [String] = []
        override func copy(_ sender: Any?) { received.append("copy") }
        override func cut(_ sender: Any?) { received.append("cut") }
        override func paste(_ sender: Any?) { received.append("paste") }
    }
    let probe = CommandProbe()
    ordinaryWindow.contentView!.addSubview(probe)
    precondition(ordinaryWindow.makeFirstResponder(probe))
    for (code, letter) in [(8, "c"), (7, "x"), (9, "v")] {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [.command, .shift],
            timestamp: 0, windowNumber: ordinaryWindow.windowNumber, context: nil, characters: letter,
            charactersIgnoringModifiers: letter, isARepeat: false, keyCode: UInt16(code))!
        precondition(ordinaryWindow.performKeyEquivalent(with: event))
    }
    precondition(probe.received == ["copy", "cut", "paste"] && !ordinaryWindow.isVisible)
    probe.removeFromSuperview()
}
ordinaryDraft.close()
do {
    let next = AccountDraftEditor(AccountRecord(["id": "next", "username": "another@example.test"]), existing: true, owner: owner)
    let window = next.window!
    let field = descendants(window.contentView!).compactMap { $0 as? NSTextField }.first { $0.accessibilityLabel() == "Email" }!
    precondition(window.makeFirstResponder(field))
    let text = field.currentEditor() as! NSTextView
    let undo = NSMenuItem(title: "Undo", action: NSSelectorFromString("undo:"), keyEquivalent: "z")
    let redo = NSMenuItem(title: "Redo", action: NSSelectorFromString("redo:"), keyEquivalent: "Z")
    precondition(!text.validateMenuItem(undo) && !text.validateMenuItem(redo) && text.string == "another@example.test",
                 "An account editor must never inherit another draft’s email history")
    func deletion(_ value: String, _ selection: NSRange, _ code: UInt16, _ character: String,
                  _ flags: NSEvent.ModifierFlags, leaves expected: String) {
        text.string = value
        text.setSelectedRange(selection, affinity: .downstream, stillSelecting: false)
        let logicalLetters: [UInt16: String] = [2: "d", 4: "h", 13: "w", 17: "t", 32: "u", 40: "k"]
        let key = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: character,
            charactersIgnoringModifiers: logicalLetters[code] ?? character, isARepeat: false, keyCode: code)!
        text.keyDown(with: key)
        precondition(text.string.utf8.elementsEqual(expected.utf8), "Email key \(code): fixture expected \(expected.debugDescription), got \(text.string.debugDescription)")
    }
    let sample = "one.two+work@example.test"
    let end = NSRange(location: sample.utf16.count, length: 0)
    deletion(sample, end, 51, "\u{7f}", .option, leaves: "one.two+work@example.")
    deletion(sample, end, 13, "\u{17}", .control, leaves: "one.two+work@example.")
    deletion(sample, .init(location: 13, length: 0), 117, "\u{f728}", .option, leaves: "one.two+work@.test")
    deletion(sample, .init(location: 13, length: 0), 32, "\u{15}", .control, leaves: "example.test")
    deletion(sample, .init(location: 13, length: 0), 40, "\u{b}", .control, leaves: "one.two+work@")
    deletion("Ju\u{308}", .init(location: 3, length: 0), 51, "\u{7f}", [], leaves: "Ju")
    deletion("x🔐y", .init(location: 1, length: 0), 117, "\u{f728}", [], leaves: "xy")
    deletion(sample, .init(location: 4, length: 3), 51, "\u{7f}", .option, leaves: "one.+work@example.test")
    deletion("abcdef", .init(location: 1, length: 3), 4, "\u{8}", .control, leaves: "abcef")
    deletion("Ju\u{308}", .init(location: 3, length: 0), 4, "\u{8}", .control, leaves: "Ju")
    deletion("abcdef", .init(location: 1, length: 3), 51, "\u{7f}", .command, leaves: "ef")
    deletion("abcdef", .init(location: 3, length: 0), 2, "\u{4}", .control, leaves: "abcdef")
    deletion("abcdef", .init(location: 3, length: 0), 17, "\u{14}", .control, leaves: "abcdef")
    func moveEmail(_ code: UInt16, _ character: String, _ flags: NSEvent.ModifierFlags,
                   from selection: NSRange, to expected: NSRange) {
        text.string = "abcdef"
        text.setSelectedRange(selection, affinity: .downstream, stillSelecting: false)
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: character,
            charactersIgnoringModifiers: character, isARepeat: false, keyCode: code)!
        text.keyDown(with: event)
        precondition(text.selectedRange() == expected, "Email key \(code) with flags \(flags.rawValue) produced \(text.selectedRange()), expected \(expected)")
    }
    let middle = NSRange(location: 3, length: 0)
    moveEmail(115, "\u{f729}", [], from: middle, to: .init(location: 0, length: 0))
    moveEmail(119, "\u{f72b}", .shift, from: middle, to: .init(location: 3, length: 3))
    moveEmail(126, "\u{f700}", [], from: middle, to: .init(location: 0, length: 0))
    moveEmail(125, "\u{f701}", .shift, from: middle, to: .init(location: 3, length: 3))
    moveEmail(124, "\u{f703}", .control, from: .init(location: 1, length: 3), to: .init(location: 4, length: 0))
    moveEmail(0, "a", .control, from: middle, to: .init(location: 0, length: 0))
    moveEmail(14, "e", .control, from: middle, to: .init(location: 6, length: 0))
    moveEmail(0, "ф", .control, from: middle, to: .init(location: 0, length: 0))
    moveEmail(11, "и", .control, from: middle, to: .init(location: 2, length: 0))
    moveEmail(11, "f", .control, from: middle, to: .init(location: 4, length: 0))
    moveEmail(0, "ф", [.command, .shift], from: middle, to: .init(location: 0, length: 6))
    text.string = sample
    text.setSelectedRange(end)
    func arrow(_ forward: Bool, _ flags: NSEvent.ModifierFlags, selection expected: NSRange) {
        let character = forward ? "\u{f703}" : "\u{f702}"
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: character,
            charactersIgnoringModifiers: character, isARepeat: false, keyCode: forward ? 124 : 123)!
        text.keyDown(with: event)
        precondition(text.selectedRange() == expected, "Expected \(expected) after arrow, got \(text.selectedRange())")
    }
    arrow(false, .option, selection: .init(location: 21, length: 0))
    arrow(false, [.option, .shift], selection: .init(location: 13, length: 8))
    arrow(false, [.option, .shift], selection: .init(location: 8, length: 13))
    arrow(true, [.option, .shift], selection: .init(location: 12, length: 9))
    arrow(true, [.option, .shift], selection: .init(location: 20, length: 1))
    arrow(true, [], selection: .init(location: 21, length: 0))
    // TextKit paints a flag as one glyph. Its first regional indicator still
    // occupies half the Rust editor's selection and caret travel.
    text.string = "x🇵🇱y"
    text.setSelectedRange(.init(location: 1, length: 0))
    func insertionRect(_ offset: Int) -> NSRect {
        text.firstRect(forCharacterRange: .init(location: offset, length: 0), actualRange: nil)
    }
    let flagLeft = insertionRect(1).minX, flagRight = insertionRect(5).minX
    arrow(true, [], selection: .init(location: 3, length: 0))
    let flagMiddle = insertionRect(3).minX
    precondition(flagMiddle > flagLeft + (flagRight - flagLeft) * 0.35 &&
                 flagMiddle < flagLeft + (flagRight - flagLeft) * 0.65,
                 "The caret between flag scalars must appear inside the painted glyph")
    arrow(false, .shift, selection: .init(location: 1, length: 2))
    precondition(text.selectionAffinity == .upstream && text.accessibilitySelectedTextRange() == .init(location: 1, length: 2))
    let colors = text.selectedTextAttributes
    text.selectedTextAttributes = [.backgroundColor: NSColor.magenta]
    func highlightedColumns() -> [CGFloat] {
        let bitmap = text.bitmapImageRepForCachingDisplay(in: text.bounds)!
        text.cacheDisplay(in: text.bounds, to: bitmap)
        return (0..<bitmap.pixelsWide).compactMap { x in
            let painted = (0..<bitmap.pixelsHigh).contains { y in
                guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { return false }
                return color.alphaComponent > 0.9 && min(color.redComponent, color.blueComponent) > color.greenComponent + 0.4
            }
            return painted ? text.bounds.minX + CGFloat(x) * text.bounds.width / CGFloat(bitmap.pixelsWide) : nil
        }
    }
    let painted = highlightedColumns()
    let middleInView = text.convert(window.convertFromScreen(insertionRect(3)), from: nil).minX
    precondition(!painted.isEmpty && abs(painted.max()! - middleInView) < 2,
                 "The highlighted bitmap must end inside the two-scalar flag: \(painted.min() as Any)..\(painted.max() as Any), midpoint \(middleInView), bounds \(text.bounds), selection \(text.selectedRange())")
    arrow(true, .shift, selection: .init(location: 3, length: 0))
    text.string = "Ju\u{308}"
    text.setSelectedRange(.init(location: 3, length: 0))
    arrow(false, .shift, selection: .init(location: 2, length: 1))
    precondition(highlightedColumns().isEmpty && abs(insertionRect(2).minX - insertionRect(3).minX) < 1,
                 "A zero-advance combining mark must not highlight the base letter")
    text.selectedTextAttributes = colors
    text.setSelectedRange(.init(location: 3, length: 0))
    arrow(false, [], selection: .init(location: 2, length: 0))
    arrow(true, [], selection: .init(location: 3, length: 0))
    arrow(false, [], selection: .init(location: 2, length: 0))
    text.insertText("x", replacementRange: .init(location: NSNotFound, length: 0))
    precondition(text.string.utf8.elementsEqual("Jux\u{308}".utf8) && text.selectedRange() == .init(location: 3, length: 0))
    arrow(true, .shift, selection: .init(location: 3, length: 1))
    let mark = NSPasteboard.withUniqueName()
    precondition(text.writeSelection(to: mark, type: .string) && mark.string(forType: .string) == "\u{308}")
    mark.releaseGlobally()
    text.string = "name@example.test"
    func selectByClick(_ count: Int, at offset: Int, dragTo end: Int? = nil, expect desired: NSRange) {
        let time = ProcessInfo.processInfo.systemUptime
        func event(_ type: NSEvent.EventType) -> NSEvent {
            let caret = insertionRect(type == .leftMouseDown ? offset : end ?? offset)
            let point = window.convertPoint(fromScreen: .init(x: caret.minX, y: caret.midY))
            return NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                timestamp: time + (type == .leftMouseUp ? 0.01 : 0), windowNumber: window.windowNumber,
                context: nil, eventNumber: 1, clickCount: count, pressure: 1)!
        }
        NSApp.postEvent(event(.leftMouseUp), atStart: true)
        if end != nil { NSApp.postEvent(event(.leftMouseDragged), atStart: true) }
        text.mouseDown(with: event(.leftMouseDown))
        precondition(text.selectedRange() == desired, "Expected \(desired) after \(count) clicks, got \(text.selectedRange())")
    }
    selectByClick(3, at: 8, expect: .init(location: 0, length: 17))
    selectByClick(2, at: 8, expect: .init(location: 5, length: 7))
    selectByClick(2, at: 15, expect: .init(location: 13, length: 4))
    selectByClick(2, at: 2, dragTo: 15, expect: .init(location: 0, length: 17))
    text.string = "another@example.test"
    let selected = NSRange(location: 2, length: 3)
    text.setSelectedRange(selected)
    // egui records the settled selection after one second of inactivity.
    RunLoop.main.run(until: Date().addingTimeInterval(1.1))
    let caret = NSRange(location: 1, length: 0)
    text.setSelectedRange(caret)
    func activate(_ item: NSMenuItem) {
        precondition(text.validateMenuItem(item) && NSApp.sendAction(item.action!, to: text, from: item))
    }
    activate(undo)
    precondition(text.selectedRange() == selected && text.string == "another@example.test")
    activate(redo)
    precondition(text.selectedRange() == caret)
    text.insertText("é🦊", replacementRange: text.selectedRange())
    let firstEdit = text.string
    let firstCaret = text.selectedRange()
    RunLoop.main.run(until: Date().addingTimeInterval(1.1))
    for character in ["x", "y"] { text.insertText(character, replacementRange: text.selectedRange()) }
    let latest = text.string
    activate(undo)
    precondition(text.string == firstEdit && text.selectedRange() == firstCaret,
                 "Rapid edits form one undo step after a pause, including around non-BMP characters")
    activate(redo)
    precondition(text.string == latest && !window.isKeyWindow && !window.isVisible)
    next.close()
}
do {
    // The field can paint its active caret into an unordered window without
    // activating the application or changing the real user's first responder.
    final class CaretWindow: NSWindow { override var isKeyWindow: Bool { true } }
    let window = CaretWindow(contentRect: .init(x: 0, y: 0, width: 320, height: 32),
                             styleMask: [.borderless], backing: .buffered, defer: false)
    let root = NSView()
    let host = NativeZoomHost(content: root)
    window.contentView = host
    let text = AccountEmailEditor(frame: .init(x: 0, y: 0, width: 240, height: 24))
    root.addSubview(text)
    text.string = "x🇵🇱y"
    precondition(window.makeFirstResponder(text))
    text.beginTrackingHistory()
    for key in ["+", "+", "0"] {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: key,
            charactersIgnoringModifiers: key, isARepeat: false, keyCode: 0)!
        precondition(NativeZoom.handle(event))
        host.needsLayout = true
        host.layoutSubtreeIfNeeded()
        text.setScalarSelection(.init(location: 3, length: 0), affinity: .downstream)
        let rect = text.firstRect(forCharacterRange: .init(location: 3, length: 0), actualRange: nil)
        let caret = text.layer?.sublayers?.first { $0.animation(forKey: "blink") != nil }
        precondition(caret != nil && !caret!.isHidden && !text.shouldDrawInsertionPoint)
        let painted = window.convertToScreen(text.convert(caret!.frame, to: nil))
        precondition(abs(painted.minX - rect.minX) < 1 && abs(painted.height - rect.height) < 1)
        text.setScalarSelection(.init(location: 5, length: 0), affinity: .downstream)
        precondition(caret?.superlayer == nil)
        func click(_ type: NSEvent.EventType, at offset: Int, shift: Bool = false) -> NSEvent {
            let spot = text.firstRect(forCharacterRange: .init(location: offset, length: 0), actualRange: nil)
            return NSEvent.mouseEvent(with: type, location: window.convertPoint(fromScreen: .init(x: spot.minX, y: spot.midY)),
                modifierFlags: shift ? .shift : [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        text.mouseDown(with: click(.leftMouseDown, at: 3))
        precondition(text.selectedRange() == .init(location: 3, length: 0))
        text.mouseDragged(with: click(.leftMouseDragged, at: 1))
        text.mouseUp(with: click(.leftMouseUp, at: 1))
        precondition(text.selectedRange() == .init(location: 1, length: 2) && text.selectionAffinity == .upstream)
        text.mouseDown(with: click(.leftMouseDown, at: 5, shift: true))
        text.mouseUp(with: click(.leftMouseUp, at: 5, shift: true))
        precondition(text.selectedRange() == .init(location: 3, length: 2) && text.selectionAffinity == .downstream)
    }
    text.discardHistory()
    precondition(!window.isVisible)
}
let phoneSwitch = controls.compactMap { $0 as? NativeSwitch }.first { $0.accessibilityLabel() == "Use iPhone" }!
let editorSwitches = controls.compactMap { $0 as? NativeSwitch }
precondition(editorSwitches.count == 3)
for toggle in editorSwitches {
    let row = toggle.superview as! NSStackView
    let label = row.arrangedSubviews.compactMap { $0 as? NSTextField }.first!
    precondition(toggle.toolTip?.isEmpty == false)
    precondition(label.isSelectable && label.toolTip == nil && label.stringValue == toggle.accessibilityLabel())
    let info = row.arrangedSubviews.compactMap { $0 as? NSButton }.first!
    if !row.isHiddenOrHasHiddenAncestor {
        precondition(label.frame.maxX <= info.frame.minX && info.frame.maxX <= toggle.frame.minX)
    }
    precondition(info.cell?.accessibilityLabel() == "About " + label.stringValue)
    precondition(info.cell?.accessibilityHelp() == info.accessibilityHelp() && info.accessibilityHelp()?.isEmpty == false)
}
func press(_ key: UInt16, on toggle: NativeSwitch, repeated: Bool = false, modifiers: NSEvent.ModifierFlags = []) {
    let character = key == 49 ? " " : key == 76 ? "\u{3}" : "\r"
    let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
        timestamp: 0, windowNumber: 0, context: nil, characters: character,
        charactersIgnoringModifiers: character, isARepeat: repeated, keyCode: key)!
    toggle.keyDown(with: event)
}
press(36, on: phoneSwitch)
precondition(phoneSwitch.state == .on)
press(36, on: phoneSwitch, repeated: true, modifiers: .shift)
precondition(phoneSwitch.state == .off)
press(49, on: phoneSwitch, modifiers: .option)
precondition(phoneSwitch.state == .on)
phoneSwitch.isEnabled = false
press(76, on: phoneSwitch)
precondition(phoneSwitch.state == .on)
phoneSwitch.isEnabled = true
press(76, on: phoneSwitch)
precondition(phoneSwitch.state == .off)
press(49, on: phoneSwitch)
precondition(phoneSwitch.state == .on)
do {
    final class Target: NSObject {
        var presses = 0
        @objc func activate() { presses += 1 }
    }
    let target = Target()
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 120, height: 40),
                          styleMask: [.titled], backing: .buffered, defer: true)
    let button = NativeActionButton(title: "Test", target: target, action: #selector(Target.activate))
    window.contentView!.addSubview(button)
    precondition(window.makeFirstResponder(button))
    for (key, flags, repeatKey) in [(UInt16(49), NSEvent.ModifierFlags.shift, false), (36, .control, true), (76, [], false)] {
        let ch = key == 49 ? " " : key == 76 ? "\u{3}" : "\r"
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            let event = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0,
                windowNumber: 0, context: nil, characters: ch, charactersIgnoringModifiers: ch,
                isARepeat: type == .keyDown && repeatKey, keyCode: key)!
            precondition(window.activateFocusedButton(with: event) == (type == .keyDown))
        }
    }
    precondition(target.presses == 3 && !window.isVisible && !window.isKeyWindow)
}
let recorder = controls.compactMap { $0 as? ShortcutButton }.first!
let clearChord = controls.compactMap { $0 as? NSButton }.first { $0.title == "Clear" }!
func verifyShortcutArea(bound: Bool) {
    editorWindow.contentView!.layoutSubtreeIfNeeded()
    let row = recorder.superview!.superview!
    let recordFrame = recorder.convert(recorder.bounds, to: row)
    let clearFrame = clearChord.convert(clearChord.bounds, to: row)
    let fieldWidth = row.bounds.width - 108
    precondition(recordFrame.width == fieldWidth - (bound ? 68 : 0) && recordFrame.height == 28,
                 "The entire shortcut field must record: field width \(fieldWidth), button \(recordFrame)")
    precondition(clearChord.isHidden == !bound)
    if bound {
        precondition(clearFrame.size == NSSize(width: 60, height: 28) && clearFrame.minX - recordFrame.maxX == 8)
    }
}
verifyShortcutArea(bound: false)
do {
    final class RecordingFixtureWindow: NSWindow {
        override var isKeyWindow: Bool { true }
    }
    let window = RecordingFixtureWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 40),
                                       styleMask: [.titled], backing: .buffered, defer: true)
    let button = ShortcutButton()
    window.contentView!.addSubview(button)
    choose(button)
    precondition(!window.isVisible && button.isRecording && window.firstResponder === button)
    window.makeFirstResponder(nil)
    precondition(button.isRecording, "Transferring focus inside the same window must preserve recording")
    func key(target: Int, repeated: Bool = false) -> NSEvent {
        NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .option,
            timestamp: 0, windowNumber: target, context: nil, characters: "b",
            charactersIgnoringModifiers: "b", isARepeat: repeated, keyCode: 11)!
    }
    let expired = key(target: Int(Int32.max))
    precondition(expired.window == nil && expired.windowNumber > 0)
    NSApp.sendEvent(expired)
    precondition(button.isRecording && button.binding == nil, "A queued key for a closed window must not become this account's shortcut")
    NSApp.sendEvent(key(target: window.windowNumber, repeated: true))
    precondition(button.isRecording && button.binding == nil)
    NSApp.sendEvent(key(target: 0))
    precondition(!button.isRecording && button.binding?["key"] as? String == "B", "An untargeted key equivalent belongs to the key editor")
}
// A failure to start recording belongs to the editor until the user retries.
// A subsequent key-window change should cancel only an active recorder.
choose(recorder)
editor.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification, object: editorWindow))
precondition(controls.compactMap { $0 as? NSTextField }.contains {
    $0.stringValue == "Select the account window to record a shortcut." && !$0.isHidden
})
recorder.capture(code: 0, modifiers: .option)
precondition(recorder.binding == nil)
choose(clearChord) // A stale accessibility action cannot erase an unrelated recording error.
precondition(controls.compactMap { $0 as? NSTextField }.contains {
    $0.stringValue == "Fixture shortcut is unavailable" && !$0.isHidden
})
recorder.capture(code: 0x0b, modifiers: .option)
precondition(recorder.binding?["key"] as? String == "B")
verifyShortcutArea(bound: true)
let save = controls.compactMap { $0 as? NSButton }.first { $0.title == "Save" }!
for action in controls.compactMap({ $0 as? NSButton }).filter({ ["Save", "Cancel"].contains($0.title) }) {
    precondition(action.bounds.size == NSSize(width: 82, height: 30), "\(action.title) hit area \(action.bounds.size)")
}
precondition(save.keyEquivalent.isEmpty)
let password = controls.compactMap { $0 as? NativePasswordField }.first!
// Drive the genuine secure field editor in an unordered window. All input is
// synthetic; clipboard commands go through the delegate without using a pasteboard.
precondition(!editorWindow.isKeyWindow && !editorWindow.isVisible)
precondition(editorWindow.makeFirstResponder(password))
let secureEditor = password.currentEditor() as! NSTextView
let focusedAX = editorWindow.perform(NSSelectorFromString("accessibilityFocusedUIElement"))?.takeUnretainedValue()
precondition(focusedAX === password.cell && focusedAX !== secureEditor)
precondition(password.cell?.isAccessibilitySelectorAllowed(NSSelectorFromString("setAccessibilityValue:")) == false)
let insertion = NSRange(location: NSNotFound, length: 0)
let reveal = controls.compactMap { $0 as? NSButton }.first { $0.toolTip == "Show password" }!
func verifyRevealAccessibility(_ active: Bool) {
    let cell = reveal.cell!
    precondition(cell.isAccessibilityElement() && cell.accessibilityRole() == .checkBox)
    precondition(cell.accessibilityLabel() == (active ? "Hide password" : "Show password"))
    precondition((cell.accessibilityValue() as? NSNumber)?.boolValue == active)
}
verifyRevealAccessibility(false)
let overlay = password.superview!.subviews.first { $0 !== password }!
do {
    let group = password.superview!
    let field = password.convert(password.bounds, to: group)
    let eye = reveal.convert(reveal.bounds, to: group)
    precondition(eye.width == 38 && eye.height == 28 && field.maxX == eye.maxX && eye.midY == field.midY,
                 "The entire trailing 38 × 28 area of the password field is its reveal button: field \(field) eye \(eye)")
    for x in [eye.minX + 1, eye.maxX - 1] {
        let point = group.convert(NSPoint(x: x, y: eye.midY), to: group.superview)
        precondition(group.hitTest(point) === reveal)
    }
    let visibleText = secureEditor.convert(secureEditor.visibleRect, to: group)
    precondition(visibleText.width > 0 && visibleText.maxX <= eye.minX, "Secure text must stop before the reveal button")
}
// Dispatch synthetic key-window delegate notifications only to this unordered editor.
// A button action arriving while the window is inactive must never expose its draft.
secureEditor.insertText("A", replacementRange: insertion)
choose(reveal)
precondition(overlay.isHidden && reveal.toolTip == "Show password", "Inactive editor revealed its password")
verifyRevealAccessibility(false)
secureEditor.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
editor.window?.delegate?.windowDidBecomeKey?(Notification(name: NSWindow.didBecomeKeyNotification, object: editorWindow))
choose(reveal)
precondition(overlay.isHidden && reveal.toolTip == "Hide password" && password.placeholderString != nil)
verifyRevealAccessibility(true)
secureEditor.insertText("A", replacementRange: insertion)
precondition(!overlay.isHidden)
precondition(password.cell?.accessibilityValue() == nil && !overlay.isAccessibilityElement())
secureEditor.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
precondition(overlay.isHidden && reveal.toolTip == "Hide password")
secureEditor.insertText("AB", replacementRange: insertion)
for (code, character) in [(UInt16(36), "\r"), (76, "\u{3}")] {
    let enter = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
        timestamp: 0, windowNumber: editorWindow.windowNumber, context: nil, characters: character,
        charactersIgnoringModifiers: character, isARepeat: false, keyCode: code)!
    secureEditor.keyDown(with: enter)
    precondition(password.currentEditor() === secureEditor && secureEditor.string == "AB",
                 "Return in the append-only password field must preserve focus and draft text")
}
for (code, character, logical) in [(UInt16(4), "\u{8}", "h"), (2, "\u{4}", "d"), (17, "\u{14}", "t")] {
    let controlKey = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .control,
        timestamp: 0, windowNumber: editorWindow.windowNumber, context: nil, characters: character,
        charactersIgnoringModifiers: logical, isARepeat: false, keyCode: code)!
    editorWindow.sendEvent(controlKey)
    precondition(secureEditor.string == "AB", "A Control-letter binding changed the synthetic password")
}
func zoomEditor(_ key: String) {
    let keyEvent = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command,
        timestamp: 0, windowNumber: editorWindow.windowNumber, context: nil, characters: key,
        charactersIgnoringModifiers: key, isARepeat: false, keyCode: 0)!
    precondition(editorWindow.performKeyEquivalent(with: keyEvent))
}
let root = editorWindow.contentView!
let originalFrame = password.convert(password.bounds, to: root)
zoomEditor("=")
let enlargedFrame = password.convert(password.bounds, to: root)
precondition(abs(root.bounds.width - 528) <= 1)
precondition(abs(enlargedFrame.width - originalFrame.width * 1.1) <= 1)
precondition(secureEditor === password.currentEditor() && secureEditor.string == "AB")
// A monitor narrower than the zoomed editor must keep both ends of every
// row reachable with vertical scrolling alone, including the action buttons.
editor.fitContent(in: NSSize(width: 345, height: 325))
let formScroll = controls.compactMap { $0 as? NSScrollView }.first!
let form = formScroll.documentView!
precondition(abs(root.bounds.width - 345) <= 1 && !formScroll.hasHorizontalScroller && formScroll.hasVerticalScroller)
precondition(abs(form.frame.width * NativeZoom.factor - root.bounds.width) <= 1)
// Drive the editor window at non-default zoom. Its native chrome stays in
// window points while the scrollable form and cursor positions scale together.
do {
    let clip = formScroll.contentView
    clip.scroll(to: .zero)
    let point = clip.convert(.init(x: clip.bounds.minX + 3, y: clip.bounds.midY), to: nil)
    func send(_ type: NSEvent.EventType, _ y: CGFloat, time: Double) {
        let e = NSEvent.mouseEvent(with: type, location: .init(x: point.x, y: point.y + y), modifierFlags: [],
                                   timestamp: time, windowNumber: editorWindow.windowNumber, context: nil,
                                   eventNumber: 1, clickCount: 1, pressure: 1)!
        editorWindow.sendEvent(e)
    }
    send(.leftMouseDown, 0, time: 1)
    send(.leftMouseDragged, 33, time: 1.02)
    send(.leftMouseUp, 33, time: 2)
    precondition(abs(clip.bounds.minY - 30) <= 1, "Editor dragging should measure points in the zoomed form")
    clip.scroll(to: .zero)
}
for control in [password as NSView, phoneSwitch, save] {
    let rect = control.convert(control.bounds, to: form)
    precondition(rect.minX >= 0 && rect.maxX <= form.bounds.width + 1 && rect.width > 0)
}
precondition(password.convert(password.bounds, to: root).width < originalFrame.width)
precondition(secureEditor === password.currentEditor() && secureEditor.string == "AB")
zoomEditor("0")
precondition(root.bounds.width == 480 && !editorWindow.isVisible && !editorWindow.isKeyWindow)
precondition(secureEditor === password.currentEditor() && secureEditor.string == "AB")
choose(reveal)
precondition(overlay.isHidden && reveal.toolTip == "Show password")
choose(reveal)
precondition(!overlay.isHidden && reveal.toolTip == "Hide password")
editor.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification, object: editorWindow))
precondition(overlay.isHidden && reveal.toolTip == "Show password")
verifyRevealAccessibility(false)
precondition(secureEditor.string == "AB" && !editorWindow.isKeyWindow && !editorWindow.isVisible)
secureEditor.setSelectedRange(NSRange(location: 0, length: 2))
secureEditor.insertText("e\u{301}\r\n🔐", replacementRange: NSRange(location: 0, length: 2))
precondition(Array(secureEditor.string.utf8) == Array("ABe\u{301}🔐".utf8))
secureEditor.doCommand(by: #selector(NSResponder.deleteForward(_:)))
precondition(Array(secureEditor.string.utf8) == Array("ABe\u{301}".utf8))
secureEditor.doCommand(by: #selector(NSResponder.deleteBackward(_:)))
precondition(secureEditor.string == "ABe")
secureEditor.setMarkedText("preedit", selectedRange: .init(location: 0, length: 2), replacementRange: insertion)
precondition(!secureEditor.hasMarkedText() && secureEditor.string == "ABe")
secureEditor.insertText("C", replacementRange: NSRange(location: 0, length: 1))
for command in ["selectAll:", "copy:", "cut:", "undo:", "redo:"] {
    secureEditor.doCommand(by: NSSelectorFromString(command))
}
precondition(secureEditor.string == "ABeC" && secureEditor.selectedRange() == .init(location: 4, length: 0))
precondition(!secureEditor.allowsUndo && secureEditor.undoManager?.canUndo != true)
secureEditor.insertText(String(repeating: "x", count: 4090), replacementRange: insertion)
secureEditor.insertText("🔐z", replacementRange: insertion)
precondition(waal_native_password_length(password) == 4094)
secureEditor.insertText("é", replacementRange: insertion)
precondition(waal_native_password_length(password) == 4096 && secureEditor.string.hasSuffix("é"))
precondition(editorWindow.makeFirstResponder(nil) && !editorWindow.isKeyWindow && !editorWindow.isVisible)
password.stringValue = "fixture"
precondition(editorWindow.makeFirstResponder(save) && editorWindow.firstResponder === save)
let saveKey = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
    timestamp: 0, windowNumber: editorWindow.windowNumber, context: nil, characters: "\r",
    charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36)!
editorWindow.sendEvent(saveKey)
precondition(waal_native_password_length(password) == 7 && NativeCore.pending == 0)
precondition(editorWindow.firstResponder !== save, "A new validation row resets Save focus")
precondition(editorWindow.makeFirstResponder(save))
editorWindow.sendEvent(saveKey)
precondition(editorWindow.firstResponder === save, "With the validation row already visible, Save must keep focus")
recorder.capture(code: 0, modifiers: [])
recorder.capture(code: 53, modifiers: [])
precondition(controls.compactMap { $0 as? NSTextField }.contains {
    $0.stringValue == "An enabled account with this email already exists" && !$0.isHidden
})

owner.requestToggle(account.id, enabled: false)
owner.requestToggle(account.id, enabled: true)
rejectDraft = false
editorWindow.sendEvent(saveKey)
precondition(waal_native_password_length(password) == 0)
owner.requestToggle(account.id, enabled: false)
NativeCore.flushAccountToggles()
atIdle()
precondition(requests.compactMap { $0["op"] as? String } == ["accounts.setEnabled", "accounts.save", "accounts.setEnabled"])
let toggles = requests.compactMap { $0["intents"] as? [[String: Any]] }
precondition(toggles.map { $0.count } == [1, 1])
precondition(toggles.compactMap { $0.first?["enabled"] as? Bool } == [true, false])
let saved = requests[1]["account"] as! [String: Any]
precondition(saved["move_mouse_in_vm"] as? Bool == true)
precondition(!editorWindow.isVisible)
let linked = AccountRecord(["id": "linked-id", "username": "linked@example.test", "vm_target": "Office",
                            "vm_profile": "Work", "vm_device_id": "workspace:1", "reconnect_locked_vm": false])
let pickerEditor = AccountDraftEditor(linked, existing: true, owner: owner)
let deviceControls = descendants(pickerEditor.window!.contentView!)
let picker = deviceControls.compactMap { $0 as? NativeChoiceButton }.first!
let pickerCell = picker.cell as! NSPopUpButtonCell
precondition(requests.allSatisfy { $0["op"] as? String != "accounts.devices" })
precondition(pickerCell.menuItem?.title == "Office · Work", "The closed picker must display the saved VM and its profile")
precondition(picker.accessibilityValue() as? String == "Office · Work" && pickerCell.accessibilityValue() as? String == "Office · Work")
precondition(picker.menu?.item(withTag: -1)?.isEnabled == false && picker.toolTip == "Office · Work")
let deviceHelp = deviceControls.compactMap { $0 as? NSButton }.first { $0.accessibilityLabel() == "About VM device" }!
choose(deviceHelp)
precondition(deviceHelp.toolTip == nil)
NotificationCenter.default.post(name: NSPopUpButton.willPopUpNotification, object: picker)
precondition(deviceHelp.toolTip == deviceHelp.accessibilityLabel(), "Opening the VM picker replaces the active help popup")
waitFor { picker.menu?.item(withTag: 2) != nil }
precondition(picker.menu?.item(withTag: 1)?.isEnabled == false)
precondition(picker.menu?.item(withTag: 2)?.isEnabled == true)
precondition(picker.menu?.item(withTag: 2)?.toolTip == "Office")
precondition(picker.selectedTag() == 2)
func menuHas(_ notice: String) -> Bool {
    guard let item = picker.menu?.item(withTitle: notice) else { return false }
    return !item.isEnabled && item.toolTip == notice
}
precondition(menuHas(partialDevices))
let vmSwitches = deviceControls.compactMap { $0 as? NativeSwitch }.filter { $0.accessibilityLabel() != "Use iPhone" }
precondition(vmSwitches.count == 2 && vmSwitches.allSatisfy { !$0.isHiddenOrHasHiddenAncestor })
picker.selectItem(withTag: -2)
choose(picker)
for toggle in vmSwitches {
    let saved = toggle.state
    precondition(toggle.isHiddenOrHasHiddenAncestor)
    _ = toggle.accessibilityPerformPress()
    precondition(toggle.state == saved, "Clearing the VM removes its switch from accessibility actions")
    press(49, on: toggle)
    precondition(toggle.state == saved, "A hidden VM switch must ignore a queued key press")
}
precondition(picker.menu?.item(withTag: -2) == nil)
precondition(picker.toolTip == "Choose the desktop to open for this account.")
precondition(pickerCell.menuItem?.title == "Choose device…")
precondition(picker.accessibilityValue() as? String == "Choose device…" && pickerCell.accessibilityValue() as? String == "Choose device…")
precondition(menuHas(partialDevices), "Clearing the device must keep the discovery warning")
picker.selectItem(withTag: 2)
choose(picker)
atIdle()
NotificationCenter.default.post(name: NSPopUpButton.willPopUpNotification, object: picker)
precondition(menuHas(partialDevices), "Selecting a device and reopening must keep the discovery warning")
precondition(picker.selectedTag() == 2)
precondition(pickerCell.menuItem?.title == "Office · Work")
precondition(picker.accessibilityValue() as? String == "Office · Work" && pickerCell.accessibilityValue() as? String == "Office · Work")
precondition(deviceControls.compactMap { $0 as? NSTextField }.contains { $0.stringValue == "desk.test" })
precondition(lookupStarts == 0)
func refreshPicker(_ expected: String) {
    var completed = false
    DispatchQueue.main.async {
        let refreshItem = picker.menu!.item(withTag: -1)!
        let button = refreshItem.view!.subviews.first as! NSButton
        precondition(button.isEnabled)
        choose(button)
        precondition(menuHas("Reading Windows App devices…") && !button.isEnabled && !refreshItem.isEnabled)
        precondition(picker.menu?.item(withTag: -1) === refreshItem && !menuHas(partialDevices))
        // Pump only menu-tracking mode inside the current main-queue action.
        // No real menu, mouse, or foreground window is involved.
        let deadline = Date().addingTimeInterval(2)
        let timer = Timer(timeInterval: 0.02, repeats: true) { _ in }
        RunLoop.main.add(timer, forMode: .eventTracking)
        defer { timer.invalidate() }
        while !menuHas(expected) && Date() < deadline {
            RunLoop.main.run(mode: .eventTracking, before: deadline)
        }
        precondition(menuHas(expected) && button.isEnabled, "Discovery stalled during menu tracking")
        completed = true
    }
    waitFor { completed }
}
refreshPicker(devicesFailure)
precondition(!menuHas(partialDevices))
if !picker.popupIsOpen { picker.performClick(nil) }
let errorText = descendants(picker.popupHost!).compactMap { $0 as? NSTextField }
    .first { $0.stringValue == devicesFailure }!
let errorRow = errorText.superview!
let measuredError = errorText.cell!.cellSize(forBounds: NSRect(x: 0, y: 0, width: errorText.bounds.width, height: 10_000))
precondition(errorText.stringValue == devicesFailure && errorRow.bounds.width <= picker.bounds.width + 1)
precondition(errorText.cell!.wraps && measuredError.height > errorText.cell!.cellSize.height * 2
             && errorText.bounds.height >= measuredError.height && errorRow.bounds.contains(errorText.frame),
             "The complete discovery error must wrap within the VM picker")
picker.closePopup()
picker.selectItem(withTag: -2)
choose(picker)
NotificationCenter.default.post(name: NSPopUpButton.willPopUpNotification, object: picker)
precondition(menuHas(devicesFailure), "An unsuccessful discovery must survive a selection change")
precondition(!menuHas("No Windows App desktops found."))
refreshPicker("No Windows App desktops found.")
precondition(!menuHas(devicesFailure) && picker.menu?.item(withTag: -1)?.isEnabled == true)
picker.selectItem(withTag: -1)
choose(picker)
waitFor { picker.menu?.item(withTag: 2)?.isEnabled == true }
picker.selectItem(withTag: 1)
choose(picker)
precondition(picker.menu?.item(withTag: 1)?.state == .on && picker.menu?.item(withTag: 2)?.state == .on)
precondition(pickerCell.menuItem?.title == "Office · Work" && !menuHas("No Windows App desktops found."))
pickerEditor.close()
picker.selectItem(withTag: -2)
choose(picker)
precondition(pickerCell.menuItem?.title == "Office · Work", "A closed editor must ignore delayed VM selections")

// The editor owns the popup. A large Async discovery result must replace
// the loading state inside the available viewport while its toolbar stays put.
do {
    let choices = (0..<32).map { index in
        ["name": "Desktop \(index)", "title": "Desktop \(index)", "id": "workspace:\(index)",
         "owner": "Work", "remote_pc": "desk.test"]
    }
    let data = try! JSONSerialization.data(withJSONObject: ["open": [], "saved": choices, "notices": []])
    logLock.lock()
    deviceReplies.append(String(decoding: data, as: UTF8.self))
    logLock.unlock()
    let draft = AccountDraftEditor(linked, existing: true, owner: owner)
    draft.fitContent(in: .init(width: 480, height: 308))
    let window = draft.window!
    let content = window.contentView!
    let picker = descendants(content).compactMap { $0 as? NativeChoiceButton }.first!
    func key(_ code: UInt16, _ text: String, modifiers: NSEvent.ModifierFlags = []) -> NSEvent {
        NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: text, charactersIgnoringModifiers: text,
            isARepeat: false, keyCode: code)!
    }
    precondition(window.makeFirstResponder(picker))
    window.sendEvent(key(49, " "))
    precondition(picker.popupIsOpen && picker.cell!.isAccessibilityExpanded())
    let pendingClear = descendants(content).compactMap { $0 as? NSButton }.first { $0.title == "Clear selection" }!
    let pendingPoint = pendingClear.convert(.init(x: pendingClear.bounds.midX, y: pendingClear.bounds.midY), to: nil)
    func pendingPress(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(with: type, location: pendingPoint, modifierFlags: [], timestamp: 1,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    _ = NativeChoiceButton.handlePopupEvent(pendingPress(.leftMouseDown), in: window)
    pendingClear.mouseDown(with: pendingPress(.leftMouseDown))
    waitFor { picker.popupIsOpen && picker.menu?.item(withTag: 32) != nil }
    let anchor = picker.convert(picker.bounds, to: content)
    let room = max(content.bounds.maxY - anchor.maxY, anchor.minY - content.bounds.minY)
    let popupViews = descendants(content)
    let refresh = popupViews.compactMap { $0 as? NSButton }.first { $0.title == "Refresh devices" }!
    let clear = popupViews.compactMap { $0 as? NSButton }.first { $0.title == "Clear selection" }!
    let first = popupViews.compactMap { $0 as? NSButton }.first { $0.title == "Desktop 0" }!
    let list = first.enclosingScrollView!
    let listFrame = list.convert(list.bounds, to: content)
    precondition(list.documentView!.bounds.height > list.bounds.height && listFrame.height <= room)
    precondition(content.bounds.contains(listFrame) && !refresh.isDescendant(of: list) && !clear.isDescendant(of: list))
    precondition(abs(refresh.convert(refresh.bounds, to: content).midY - clear.convert(clear.bounds, to: content).midY) <= 1)
    precondition(pendingClear === clear, "An arriving result must preserve a press on Clear selection")
    precondition(!clear.convert(clear.bounds, to: nil).contains(pendingPoint),
                 "The longer result list should flip to the other side of the anchor")
    _ = NativeChoiceButton.handlePopupEvent(pendingPress(.leftMouseUp), in: window)
    pendingClear.mouseUp(with: pendingPress(.leftMouseUp))
    precondition(!picker.popupIsOpen && picker.accessibilityValue() as? String == "Choose device…")
    precondition(picker.cell!.accessibilityPerformShowMenu() && picker.cell!.isAccessibilityExpanded())
    let chosen = descendants(content).compactMap { $0 as? NSButton }.first { $0.title == "Desktop 0" }!
    _ = chosen.accessibilityPerformPress()
    precondition(!picker.popupIsOpen && picker.accessibilityValue() as? String == "Desktop 0 · Work")
    precondition(window.makeFirstResponder(picker))
    window.sendEvent(key(49, " "))
    precondition(window.firstResponder === picker && picker.popupIsOpen)
    for title in ["Refresh devices", "Clear selection"] + (0..<32).map({ "Desktop \($0)" }) {
        window.sendEvent(key(48, "\t"))
        precondition((window.firstResponder as? NSButton)?.title == title, "VM picker Tab order must reach \(title)")
    }
    window.sendEvent(key(48, "\t"))
    precondition((window.firstResponder as? NativeSwitch)?.accessibilityLabel() == "Reconnect when locked",
                 "Tab from the final VM must continue to the next control in the account editor")
    precondition(window.makeFirstResponder(picker))
    window.sendEvent(key(123, "\u{f702}"))
    precondition((window.firstResponder as? NSButton)?.accessibilityLabel() == "About VM device",
                 "Left Arrow must move to the help button beside the picker")

    let popup = descendants(content).compactMap { $0 as? NativeChoicePopup }.first!
    let inside = popup.convert(.init(x: 2, y: 2), to: nil)
    let outside = content.convert(.init(x: 2, y: 2), to: nil)
    func click(_ type: NSEvent.EventType, _ point: NSPoint, _ time: TimeInterval) {
        let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        _ = NativeChoiceButton.handlePopupEvent(event, in: window)
    }
    click(.leftMouseDown, inside, 2); click(.leftMouseUp, inside, 2.1)
    precondition(picker.popupIsOpen, "Clicking the VM popup background must leave it open")
    click(.leftMouseDown, outside, 3); click(.leftMouseDragged, .init(x: outside.x + 20, y: outside.y), 3.1)
    click(.leftMouseUp, outside, 3.2)
    precondition(picker.popupIsOpen, "Releasing an outside drag must leave the VM picker open")
    click(.leftMouseDown, outside, 4); click(.leftMouseUp, outside, 4.1)
    precondition(!picker.popupIsOpen)
    for modifiers: NSEvent.ModifierFlags in [[], .shift, .option, .control, .command] {
        precondition(picker.cell!.accessibilityPerformShowMenu())
        precondition(window.performKeyEquivalent(with: key(53, "\u{1b}", modifiers: modifiers)) && !picker.cell!.isAccessibilityExpanded(),
                     "Escape closes the VM popup with any modifiers")
    }
    precondition(!window.isVisible && !window.isKeyWindow)
    draft.close()
}

var gatewayAccount = linked.fields
gatewayAccount["remote_pc"] = "rdgateway-01.wvd.microsoft.com"
let gatewayEditor = AccountDraftEditor(AccountRecord(gatewayAccount), existing: true, owner: owner)
gatewayEditor.didOpen()
precondition(lookupStarts == 1)
waitFor { descendants(gatewayEditor.window!.contentView!).compactMap { $0 as? NSTextField }
    .contains { $0.stringValue == "desk.test" } }
gatewayEditor.close()

if #available(macOS 14, *) {
    var permissionAccount = linked.fields
    permissionAccount["remote_pc"] = "desk.test"
    permissionAccount["reconnect_locked_vm"] = true
    let permissionEditor = AccountDraftEditor(AccountRecord(permissionAccount), existing: true, owner: owner)
    let permissionControls = descendants(permissionEditor.window!.contentView!)
    let settings = permissionControls.compactMap { $0 as? NSButton }.first { $0.title == "Open System Settings…" }!
    let failure = permissionControls.compactMap { $0 as? NSTextField }.first {
        $0.stringValue.hasPrefix("Open Privacy & Security")
    }!
    permissionEditor.didOpen()
    waitFor { !settings.isHidden }
    choose(settings)
    precondition(!failure.isHidden)
    func setCaptureGranted(_ granted: Bool) {
        logLock.lock()
        captureGranted = granted
        logLock.unlock()
    }
    setCaptureGranted(true)
    waitFor { settings.isHidden && failure.isHidden }
    let beforeHiddenPress = fixtureCapturePreferencesOpens
    _ = settings.accessibilityPerformPress()
    precondition(fixtureCapturePreferencesOpens == beforeHiddenPress && failure.isHidden,
                 "A retained permission button must stop dispatching as soon as access is granted")
    setCaptureGranted(false)
    waitFor { !settings.isHidden && !failure.isHidden }
    canOpenFixtureCapturePreferences = true
    choose(settings)
    precondition(failure.isHidden, "A successful retry clears the saved failure hint")
    precondition(!permissionEditor.window!.isVisible && lookupStarts == 1)
    permissionEditor.close()
    canOpenFixtureCapturePreferences = false
    let beforeClosedPress = fixtureCapturePreferencesOpens
    _ = settings.accessibilityPerformPress()
    precondition(fixtureCapturePreferencesOpens == beforeClosedPress, "A closed editor must never open System Settings")
}

do {
    var record = gatewayAccount
    record["id"] = "confirm-address"
    let draft = AccountDraftEditor(AccountRecord(record), existing: true, owner: owner)
    let window = draft.window!
    let views = descendants(window.contentView!)
    let dismiss = views.compactMap { $0 as? NSButton }.first { $0.title == "Dismiss" }!
    let use = views.compactMap { $0 as? NSButton }.first { $0.title == "Use this address" }!
    let address = views.compactMap { $0 as? NSTextField }.first { $0.stringValue == record["remote_pc"] as? String }!
    draft.didOpen()
    // Both targets can be retained by Accessibility before a later lookup. Only the
    // visible confirmation can accept or dismiss a result.
    precondition(dismiss.isHiddenOrHasHiddenAncestor)
    _ = dismiss.accessibilityPerformPress()
    waitFor { !use.isHiddenOrHasHiddenAncestor }
    let message = views.compactMap { $0 as? NSTextField }.first { $0.stringValue.hasPrefix("Windows App already has") }!
    let proposed = views.compactMap { $0 as? NSTextField }.first { $0.stringValue == "preview.example.test" }!
    for width in [480, 345] {
        draft.fitContent(in: NSSize(width: width, height: 700))
        window.layoutIfNeeded()
        let content = window.contentView!
        content.layoutSubtreeIfNeeded()
        let addressField = address.superview!
        let fieldStart = addressField.convert(addressField.bounds, to: content).minX
        for field in [message, proposed, use] as [NSView] {
            precondition(abs(field.convert(field.bounds, to: content).minX - fieldStart) <= 6,
                         "Remote PC confirmations belong to the address column")
        }
    }
    choose(use)
    precondition(address.stringValue == "preview.example.test" && use.isHiddenOrHasHiddenAncestor)
    precondition(!window.isVisible && !window.isKeyWindow)
    draft.close()
}

private func verifySelectingResolvedDeviceDuringConfirmation() {
    var record = gatewayAccount
    record["id"] = "confirm-address"
    let draft = AccountDraftEditor(AccountRecord(record), existing: true, owner: owner)
    let window = draft.window!
    let fields = descendants(window.contentView!)
    let picker = fields.compactMap { $0 as? NSPopUpButton }.first!
    let apply = fields.compactMap { $0 as? NSButton }.first { $0.title == "Use this address" }!
    draft.didOpen()
    waitFor { !apply.isHiddenOrHasHiddenAncestor }
    let before = window.frame.height
    let choices = #"{"open":[],"saved":[{"name":"Other","title":"Other","owner":"Other","id":"workspace:2","remote_pc":"desk.test"}],"notices":[]}"#
    logLock.lock()
    deviceReplies.append(choices)
    logLock.unlock()
    NotificationCenter.default.post(name: NSPopUpButton.willPopUpNotification, object: picker)
    waitFor { picker.menu?.item(withTag: 1)?.isEnabled == true }
    let lookups = lookupStarts
    picker.selectItem(withTag: 1)
    choose(picker)
    precondition(lookupStarts == lookups)
    let immediatelyAfterSelection = window.frame.height
    draft.fitContent(in: (window.screen ?? NSScreen.main)!.visibleFrame.size)
    precondition(apply.isHiddenOrHasHiddenAncestor && immediatelyAfterSelection < before && window.frame.height == immediatelyAfterSelection,
                 "Changing to an already-resolved VM must immediately remove the previous confirmation and its reserved space")
    _ = apply.accessibilityPerformPress()
    precondition(fields.compactMap { $0 as? NSTextField }.contains { $0.stringValue == "desk.test" && !$0.isHiddenOrHasHiddenAncestor })
    draft.close()
}
verifySelectingResolvedDeviceDuringConfirmation()

// Windows App can store different UTF-8 spellings for visually identical
// names, profiles and catalog identifiers. Rust treats each spelling literally.
private func verifyLiteralDeviceSelection() {
    // Rust strips a catalog prefix by bytes and trims Unicode White_Space.
    for suffix in ["\u{200b}", "\u{301}"] {
        let account = AccountRecord(["vm_target": "Office", "vm_device_id": "workspace:" + suffix])
        precondition(account.hasDevice)
    }
    precondition(!AccountRecord(["vm_target": "Office", "vm_device_id": "workspace:\u{2009}"]).hasDevice)
    let first = "Caf\u{e9}"
    let second = "Cafe\u{301}"
    precondition(first == second && !first.utf8.elementsEqual(second.utf8))
    func desktop(_ name: String, _ owner: String, _ id: String) -> [String: String] {
        ["name": name, "owner": owner, "id": id, "title": name]
    }
    func verify(draftName: String, draftOwner: String, draftID: String,
                choices: [[String: String]], selectedTag: Int) {
        let reply = ["open": [], "saved": choices, "notices": []]
        let json = try! JSONSerialization.data(withJSONObject: reply)
        logLock.lock()
        deviceReplies.append(String(decoding: json, as: UTF8.self))
        logLock.unlock()
        let account = AccountRecord(["id": "unicode-fixture", "username": "unicode@example.test",
            "vm_target": draftName, "vm_profile": draftOwner, "vm_device_id": draftID,
            "remote_pc": "desk.test", "reconnect_locked_vm": false])
        let editor = AccountDraftEditor(account, existing: true, owner: owner)
        let picker = descendants(editor.window!.contentView!).compactMap { $0 as? NSPopUpButton }.first!
        NotificationCenter.default.post(name: NSPopUpButton.willPopUpNotification, object: picker)
        waitFor { picker.menu?.item(withTag: 2)?.isEnabled == true }
        precondition(picker.selectedTag() == selectedTag, "Different UTF-8 spellings matched the same VM")
        for (index, device) in choices.enumerated() {
            let item = picker.menu!.item(withTag: index + 1)!
            precondition(item.title.utf8.elementsEqual(device["title"]!.utf8))
            precondition((item.state == .on) == (selectedTag == item.tag))
        }
        let started = lookupStarts
        picker.selectItem(withTag: 2)
        choose(picker)
        precondition(lookupStarts == started + 1, "The old Remote PC was kept for another destination")
        waitFor { descendants(editor.window!.contentView!).compactMap { $0 as? NSTextField }
            .contains { $0.stringValue == "desk.test" } }
        editor.close()
    }
    verify(draftName: first, draftOwner: "Work", draftID: "", choices: [
        desktop(first, "Work", "workspace:1"), desktop(second, "Work", "workspace:2")
    ], selectedTag: 1)
    verify(draftName: "Office", draftOwner: first, draftID: "", choices: [
        desktop("Other", first, "workspace:1"), desktop("Office", second, "workspace:2")
    ], selectedTag: -1)
    verify(draftName: "Office", draftOwner: "Work", draftID: "workspace:" + first, choices: [
        desktop("Other", "Work", "workspace:1"), desktop("Office", "Work", "workspace:" + second)
    ], selectedTag: -1)
}
verifyLiteralDeviceSelection()

let locked = AccountsController(config: ["accounts": [linked.fields, ["id":"blank","username":" "]],
                                         "_storageReady": false, "_storageReason": "Fixture recovery reason"])
let buttons = descendants(locked.view).compactMap { $0 as? NSButton }
precondition(buttons.contains {
    $0.toolTip == "Open desktop in Windows App" && $0.cell?.accessibilityLabel() == "Open desktop" && $0.isEnabled
})
precondition(buttons.contains {
    $0.cell?.accessibilityLabel() == "Copy email" && $0.cell?.accessibilityHelp() == "No email to copy" && !$0.isEnabled
})
precondition(buttons.contains { $0.toolTip == "Fixture recovery reason" && !$0.isEnabled })
precondition(descendants(locked.view).compactMap { $0 as? NSTextField }.contains {
    $0.stringValue == "Fixture recovery reason"
})
locked.refresh(config: ["accounts": [linked.fields], "_storageReady": true], desktopActionsAvailable: false)
let closingEnter = descendants(locked.view).compactMap { $0 as? NSButton }.first { $0.cell?.accessibilityLabel() == "Open desktop" }!
precondition(!closingEnter.isEnabled && closingEnter.toolTip == "Finish the current action before opening a device")
print("Passed offscreen credential retry, toggle ordering, VM picker and recovery controls")
verifyDesktopQueue()

// The Rust table opens the desktop visible at click time, including while an
// unrelated configuration write is still pending.
private func verifyEnterDuringWrite() {
    let record = ["id": "write-time-desktop", "username": "fixture@example.test",
                  "vm_target": "Visible desktop", "vm_profile": "Fixture profile"]
    let table = AccountsController(config: ["accounts": [record]])
    let window = hostAccountTable(table)
    defer { precondition(!window.isVisible) }
    let enter = descendants(table.view).compactMap { $0 as? NSButton }.first { $0.toolTip == "Open desktop in Windows App" }!
    NativeCore.request(["op": "accounts.setEnabled", "id": "write-during-enter"]) { _ in }
    precondition(writeDuringEnter.wait(timeout: .now() + 3) == .success)
    choose(enter)
    finishFixtureDesktopLaunch()
    precondition(NativeCore.pendingConfigWrites == 1)
    finishWriteDuringEnter.signal()
    atIdle()
}
verifyEnterDuringWrite()

// Both windows stay unordered. Copy goes to a disposable, private pasteboard.
private func exerciseAccountRows() {
    final class FixtureWindow: NSWindow {
        var fixtureKey = false
        override var isKeyWindow: Bool { fixtureKey }
    }
    let pasteboard = NSPasteboard.withUniqueName()
    defer { pasteboard.releaseGlobally() }
    let alphaEmail = "\u{200b}élise@example.test"
    let alpha = ["id": "alpha", "username": "  " + alphaEmail + " "]
    let beta = ["id": "beta", "username": "@example.test"]
    let blank = ["id": "blank", "username": " "]
    let config: [String: Any] = ["accounts": [alpha, beta, blank], "_storageReady": true]
    let table = AccountsController(config: config, pasteboard: pasteboard)
    let window = FixtureWindow(contentRect: NSRect(x: 0, y: 0, width: 552, height: 285),
                          styleMask: [.titled], backing: .buffered, defer: false)
    let root = window.contentView!
    root.addSubview(table.view)
    func buttons() -> [NSButton] { descendants(root).compactMap { $0 as? NSButton } }
    func matching(_ description: String) -> [NSButton] {
        buttons().filter { $0.accessibilityLabel() == description }
    }
    func button(_ title: String) -> NSButton? { buttons().first { $0.title == title } }
    func text(_ name: String) -> Bool {
        descendants(root).compactMap { $0 as? NSTextField }.contains { $0.stringValue == name }
    }
    func deletes() -> [String] {
        logLock.lock()
        defer { logLock.unlock() }
        return requests.filter { $0["op"] as? String == "accounts.delete" }.compactMap { $0["id"] as? String }
    }
    func showDialog(_ index: Int) -> NSView {
        choose(matching("Delete account")[index])
        root.layoutSubtreeIfNeeded()
        let overlay = root.subviews.first { $0.accessibilityLabel() == "Delete account?" }!
        precondition(overlay.frame == root.bounds && overlay.isAccessibilityModal())
        precondition(table.view.isAccessibilityHidden())
        precondition(text("The password saved in AutoLogin is also deleted."))
        return overlay
    }
    func checkTile(_ tile: NSButton, destructive: Bool) {
        func rgb(_ color: NSColor?) -> [Int] {
            guard let c = color?.usingColorSpace(.sRGB), c.alphaComponent > 0 else { return [] }
            return [c.redComponent, c.greenComponent, c.blueComponent].map { Int(($0 * 255).rounded()) }
        }
        let ink = destructive ? [166, 49, 61] : [54, 87, 198]
        let soft = destructive ? [252, 235, 238] : [233, 238, 255]
        let pressed = destructive ? [238, 205, 210] : [204, 214, 246]
        func fill() -> [Int] { rgb(tile.layer?.backgroundColor.flatMap { NSColor(cgColor: $0) }) }
        func hover(_ entering: Bool) {
            let event = NSEvent.enterExitEvent(with: entering ? .mouseEntered : .mouseExited, location: .zero,
                modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                context: nil, eventNumber: 0, trackingNumber: 0, userData: nil)!
            if entering { tile.mouseEntered(with: event) } else { tile.mouseExited(with: event) }
        }
        hover(true)
        precondition(fill() == soft && rgb(tile.contentTintColor) == ink && tile.layer?.borderWidth == 0,
                     "Hover must use the action's fill and ink")
        tile.highlight(true)
        precondition(fill() == pressed)
        tile.highlight(false)
        precondition(fill() == soft)
        tile.isEnabled = false
        precondition(fill().isEmpty && tile.layer?.borderWidth == 0)
        tile.isEnabled = true
        precondition(fill() == soft)
        hover(false)
        precondition(fill().isEmpty && rgb(tile.contentTintColor) == [84, 96, 114])
        window.fixtureKey = true
        precondition(window.makeFirstResponder(tile))
        precondition(fill() == soft && tile.focusRingType == .none && tile.layer?.borderWidth == 1.5)
        precondition(rgb(tile.layer?.borderColor.flatMap { NSColor(cgColor: $0) }) == ink)
        window.fixtureKey = false
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: window)
        precondition(fill().isEmpty && tile.layer?.borderWidth == 0)
        window.fixtureKey = true
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        precondition(fill() == soft && tile.layer?.borderWidth == 1.5)
        precondition(window.makeFirstResponder(nil))
        window.fixtureKey = false
        precondition(fill().isEmpty && tile.layer?.borderWidth == 0 && !window.isVisible)
    }
    for action in ["Open desktop", "Copy email", "Edit account", "Delete account"] {
        checkTile(matching(action)[0], destructive: action == "Delete account")
    }
    let copied = "Email copied"
    choose(matching("Copy email")[0])
    precondition(pasteboard.string(forType: .string) == alphaEmail)
    choose(matching("Copy email")[0])
    precondition(pasteboard.string(forType: .string) == "@example.test")
    precondition(matching(copied).count == 2)
    RunLoop.main.run(until: Date().addingTimeInterval(0.8))
    choose(matching(copied)[0])
    let reordered: [String: Any] = ["accounts": [beta, blank, alpha], "_storageReady": true]
    let originalFocus = matching(copied)[0]
    precondition(window.makeFirstResponder(originalFocus))
    table.refresh(config: reordered)
    precondition((window.firstResponder as? NSControl)?.identifier == originalFocus.identifier)
    precondition(text("ÉL") && !text("EX"))
    precondition(matching(copied).count == 2 && !matching("Copy email")[0].isEnabled)
    waitFor { matching(copied).count < 2 }
    precondition(matching(copied).count == 1)
    choose(matching(copied)[0])
    precondition(pasteboard.string(forType: .string) == alphaEmail)
    waitFor { matching(copied).isEmpty }

    let before = deletes()
    let renameDialog = showDialog(0)
    precondition(text("@example.test"))
    let deleteName = descendants(renameDialog).compactMap { $0 as? NSTextField }.first { $0.stringValue == "@example.test" }!
    deleteName.selectText(nil)
    let selectedName = deleteName.currentEditor() as! NSTextView
    selectedName.setSelectedRange(.init(location: 1, length: 7))
    var renamed = beta
    renamed["username"] = "😀example.test"
    table.refresh(config: ["accounts": [renamed, blank, alpha]])
    precondition(deleteName.currentEditor() === selectedName && selectedName.selectedRange() == .init(location: 2, length: 7))
    precondition((selectedName.string as NSString).substring(with: selectedName.selectedRange()) == "example")
    table.refresh(config: reordered)
    precondition(selectedName.selectedRange() == .init(location: 1, length: 7))
    checkTile(matching("Close dialog")[0], destructive: false)
    choose(matching("Close dialog")[0])
    precondition(!table.view.isAccessibilityHidden())
    _ = showDialog(1)
    precondition(text("Untitled account"))
    choose(button("Cancel")!)
    let escapeDialog = showDialog(2)
    let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
        timestamp: 0, windowNumber: 0, context: nil, characters: "\u{1B}",
        charactersIgnoringModifiers: "\u{1B}", isARepeat: false, keyCode: 53)!
    precondition(escapeDialog.performKeyEquivalent(with: escape))
    precondition(button("Delete") == nil)
    let backdrop = showDialog(0)
    func backdropEvent(_ eventType: NSEvent.EventType, x: CGFloat = 1, time: TimeInterval) {
        let point = backdrop.convert(NSPoint(x: x, y: 1), to: nil)
        let event = NSEvent.mouseEvent(with: eventType, location: point, modifierFlags: [],
            timestamp: time, windowNumber: 0, context: nil, eventNumber: 0, clickCount: 1, pressure: 0)!
        switch eventType {
        case .leftMouseDown: backdrop.mouseDown(with: event)
        case .leftMouseDragged: backdrop.mouseDragged(with: event)
        case .leftMouseUp: backdrop.mouseUp(with: event)
        default: preconditionFailure("Unexpected backdrop event")
        }
    }
    backdropEvent(.leftMouseDown, time: 1)
    backdropEvent(.leftMouseUp, time: 2)
    precondition(button("Delete") != nil, "Holding the backdrop must keep the confirmation open")
    backdropEvent(.leftMouseDown, time: 3)
    backdropEvent(.leftMouseDragged, x: 10, time: 3.1)
    backdropEvent(.leftMouseDragged, time: 3.2)
    backdropEvent(.leftMouseUp, time: 3.3)
    precondition(button("Delete") != nil, "Returning to the start of a drag doesn't turn it into a click")
    backdropEvent(.leftMouseDown, time: 4)
    backdropEvent(.leftMouseDragged, x: 4, time: 4.1)
    backdropEvent(.leftMouseUp, x: 4, time: 4.2)
    precondition(button("Delete") == nil && deletes() == before)

    _ = showDialog(1)
    let previousDelete = button("Delete")!, previousCancel = button("Cancel")!
    table.view.removeFromSuperview()
    precondition(button("Cancel") == nil && !table.view.isAccessibilityHidden())
    _ = previousDelete.accessibilityPerformPress()
    _ = previousCancel.accessibilityPerformPress()
    atIdle()
    precondition(deletes() == before, "A retained confirmation on another page must not delete the account")
    root.addSubview(table.view)
    precondition(text("Untitled account") && button("Cancel") != nil)
    table.refresh(config: ["accounts": [beta, blank, alpha], "_storageReady": false, "_storageReason": "Recovery"])
    precondition(button("Delete")?.isEnabled == false)
    choose(button("Delete")!)
    precondition(button("Cancel") != nil && deletes() == before)
    table.refresh(config: config)
    precondition(button("Delete")?.isEnabled == true)
    table.refresh(config: ["accounts": [alpha, beta], "_storageReady": true])
    precondition(button("Delete") == nil && deletes() == before)
    _ = showDialog(1)
    var latestNotice: String?
    table.onStatus = { latestNotice = $0 }
    choose(button("Delete")!)
    precondition(button("Delete") == nil)
    atIdle()
    precondition(deletes() == before + ["beta"] && latestNotice == "")

    // A concurrent removal found by the worker must remove the old row before
    // presenting the rejection. No extra read or reopening the panel is required.
    table.refresh(config: ["accounts": [["id": "stale-delete", "username": "removed@example.test"]]])
    NativeCore.didLoadConfig = { table.refresh(config: $0) }
    table.onStatus = { message in
        precondition(text("No accounts yet"))
        latestNotice = message
    }
    _ = showDialog(0)
    choose(button("Delete")!)
    atIdle()
    precondition(matching("Delete account").isEmpty && latestNotice == "Account no longer exists")
    NativeCore.didLoadConfig = nil
    let beforeAmbiguous = deletes()
    table.onStatus = { latestNotice = $0 }
    let duplicate: [String: Any] = ["id": alpha["id"]!, "username": "different@example.test", "enabled": false]
    table.refresh(config: ["accounts": [alpha]])
    _ = showDialog(0)
    table.refresh(config: ["accounts": [alpha, duplicate]])
    precondition(button("Delete") == nil && latestNotice == "This account cannot be identified uniquely")
    latestNotice = nil
    choose(matching("Delete account")[1])
    precondition(button("Delete") == nil && latestNotice == "This account cannot be identified uniquely")
    precondition(deletes() == beforeAmbiguous)
    let switches = descendants(root).compactMap { $0 as? NativeSwitch }
    precondition(switches.map(\.state) == [.on, .off])
    for control in switches {
        latestNotice = nil
        control.state = control.state == .on ? .off : .on
        choose(control)
        precondition(latestNotice == "This account cannot be identified uniquely" && switches.map(\.state) == [.on, .off])
    }
    precondition(!window.isVisible && !window.isKeyWindow)
}
exerciseAccountRows()
print("Passed per-account copy expiry, repeated copy, table rebuild and explicit in-window delete confirmation")

// Exercise the same header target and last-row insets as the egui table.
private func verifyAccountTableLayout() {
    let records = (1...7).map { ["id": "row-\($0)", "username": "row\($0)@example.test"] }
    var draft: NSWindowController?
    let table = AccountsController(config: ["accounts": records]) { draft = $0 }
    let window = hostAccountTable(table)
    func layout() {
        window.setContentSize(table.preferredContentSize)
        table.view.frame = window.contentView!.bounds
        table.view.layoutSubtreeIfNeeded()
    }
    layout()
    let nodes = descendants(table.view)
    let add = nodes.compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "addAccount" }!
    let card = add.superview!
    let scroll = nodes.compactMap { $0 as? NSScrollView }.first!
    let last = nodes.first { $0.identifier?.rawValue == "action.3.row-7" }!
    precondition(add.frame.size == NSSize(width: 31, height: 24) && add.frame.minY == 10)
    precondition(add.accessibilityLabel() == "Add Account" && add.toolTip == "Add Account")
    precondition(scroll.documentVisibleRect.minY == 0 && scroll.documentVisibleRect.height == 249)
    precondition(scroll.documentView!.bounds.height == 349 && scroll.hasVerticalScroller)
    let offset = NSPoint(x: 0, y: 100)
    scroll.contentView.scroll(to: offset)
    let tile = last.convert(last.bounds, to: card)
    precondition(card.bounds.maxX - tile.maxX == 10 && card.bounds.maxY - tile.maxY == 10)

    // This point is inside the Rust click target but outside the painted circle.
    let point = NSPoint(x: add.frame.minX + 1, y: add.frame.midY)
    precondition(card.hitTest(card.convert(point, to: card.superview)) === add)
    for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
        let event = NSEvent.mouseEvent(with: type, location: card.convert(point, to: nil),
            modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
            eventNumber: 0, clickCount: 1, pressure: 1)!
        if type == .leftMouseDown { add.mouseDown(with: event) } else { add.mouseUp(with: event) }
    }
    precondition(draft?.window?.title == "Add Account")
    draft?.close()
    let reason = "Waiting for storage"
    table.refresh(config: ["accounts": records, "_storageReady": false, "_storageReason": reason])
    layout()
    let notice = descendants(table.view).compactMap { $0 as? NSTextField }.first { $0.stringValue == reason }!
    precondition(notice.superview === table.view && notice.frame.minX == card.frame.minX)
    precondition(notice.frame.minY == card.frame.maxY + 14 && notice.frame.width == card.frame.width)
    precondition(scroll.documentVisibleRect.origin == offset && !window.isVisible && !window.isKeyWindow)
}
verifyAccountTableLayout()

// A draft stays in memory across permission onboarding, but its controls and
// Screen Recording checks are available only while the editor is presented.
private func verifySuspendedAccountDraft() {
    let record = ["id": "suspended", "username": "fixture@example.test",
                  "vm_target": "Desktop", "vm_device_id": "open-window", "remote_pc": "desk.test"]
    var presentations: [NSWindowController] = []
    let table = AccountsController(config: ["accounts": [record]]) { presentations.append($0) }
    let window = hostAccountTable(table)
    let open = descendants(table.view).compactMap { $0 as? NSButton }.first { $0.toolTip == "Edit account" }!
    func permissionReads() -> Int {
        logLock.lock()
        defer { logLock.unlock() }
        return requests.filter { $0["op"] as? String == "accounts.screenPermission" }.count
    }
    let initial = permissionReads()
    choose(open)
    waitFor { permissionReads() > initial }
    let editor = presentations[0].window!
    let fields = descendants(editor.contentView!)
    let email = fields.compactMap { $0 as? NSTextField }.first { $0.accessibilityLabel() == "Email" }!
    let iPhone = fields.compactMap { $0 as? NativeSwitch }.first { $0.accessibilityLabel() == "Use iPhone" }!
    let buttons = fields.compactMap { $0 as? NSButton }
    let cancel = buttons.first { $0.title == "Cancel" }!, save = buttons.first { $0.title == "Save" }!
    email.stringValue = ""
    table.setEditorPresented(false)
    let readsBefore = permissionReads()
    NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp)
    var checked = false
    NativeCore.request(["op": "fixture.systemBarrier"]) { _ in checked = true }
    waitFor { checked }
    precondition(permissionReads() == readsBefore, "A hidden draft polled Screen Recording during Accessibility onboarding")
    let originalState = iPhone.state
    _ = iPhone.accessibilityPerformPress()
    precondition(iPhone.state == originalState, "A retained switch changed the suspended draft")
    _ = save.accessibilityPerformPress()
    precondition(!fields.compactMap { $0 as? NSTextField }.contains { $0.stringValue == "Email is required" })
    _ = cancel.accessibilityPerformPress()
    precondition(!table.canRegisterShortcuts, "A retained Cancel discarded the suspended draft")
    table.setEditorPresented(true)
    waitFor { permissionReads() > readsBefore }
    precondition(presentations.count == 2 && presentations[0] === presentations[1] && email.stringValue.isEmpty)
    precondition(iPhone.accessibilityPerformPress() && iPhone.state != originalState)
    _ = cancel.accessibilityPerformPress()
    precondition(table.canRegisterShortcuts && !window.isVisible && !editor.isVisible)
}
verifySuspendedAccountDraft()

// Match the Rust table's directional focus order across the five-row viewport.
do {
    let records = (1...7).map { ["id": "row-\($0)", "username": "row\($0)@example.test"] }
    let table = AccountsController(config: ["accounts": records])
    let window = hostAccountTable(table)
    window.setContentSize(table.preferredContentSize)
    table.view.frame = window.contentView!.bounds
    table.view.layoutSubtreeIfNeeded()
    let switches = descendants(table.view).compactMap { $0 as? NativeSwitch }
    let scroll = switches[0].enclosingScrollView!
    verifySwitchHitArea(switches[0])
    scroll.contentView.scroll(to: .zero)
    scroll.reflectScrolledClipView(scroll.contentView)
    precondition(switches.count == 7 && !scroll.documentVisibleRect.intersects(switches[6].frame),
                 "Expected five visible rows, got \(scroll.documentVisibleRect) for \(switches.map(\.frame))")
    precondition(window.makeFirstResponder(switches[0]))
    func move(_ code: UInt16, to index: Int) {
        let character = code == 125 ? "\u{f701}" : "\u{f700}"
        let press = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: character,
            charactersIgnoringModifiers: character, isARepeat: false, keyCode: code)!
        precondition(NativeNavigationControl.handleKey(press, in: window))
        precondition(window.firstResponder === switches[index], "Arrow key did not reach row \(index + 1)")
    }
    for index in 1..<switches.count { move(125, to: index) }
    for index in (0..<(switches.count - 1)).reversed() { move(126, to: index) }
    precondition(!window.isKeyWindow && !window.isVisible)
}

private func verifyAccountCallbacksAfterClose() {
    let record: [String: Any] = ["id": "closing-toggle", "username": "initial@example.test", "enabled": true]
    var config: [String: Any] = ["accounts": [record], "_storageReady": true]
    let table = AccountsController(config: config)
    func renderConfig() {
        var current = config
        if NativeCore.closing {
            current["_storageReady"] = false
            current["_storageReason"] = "Waiting for writes"
        }
        table.refresh(config: current)
    }
    NativeCore.didLoadConfig = { config = $0; renderConfig() }
    let canEdit = { descendants(table.view).compactMap { $0 as? NativeSwitch }.first!.isEnabled }
    precondition(canEdit())
    table.requestToggle("closing-toggle", enabled: false)
    NativeCore.drain(when: { false }) { fatalError("The close must remain cancellable during this check") }
    renderConfig()
    precondition(!canEdit())
    atIdle()
    precondition(descendants(table.view).compactMap { $0 as? NSTextField }.contains { $0.stringValue == "updated@example.test" })
    precondition(!canEdit(), "The write callback re-enabled account editing during Close")
    NativeCore.cancelDrain()
    renderConfig()
    precondition(canEdit() && descendants(table.view).compactMap { $0 as? NativeSwitch }.first!.state == .off)
    NativeCore.didLoadConfig = nil

    // A linked row is still usable while a normal Close waits on accepted work.
    // Its launch result must keep the same double-click protection as an open window.
    let linked: [String: Any] = ["id": "fixture-desktop", "username": "linked@example.test",
                                 "vm_target": "Fixture", "vm_device_id": "open-window"]
    let linkedAccounts = AccountsController(config: ["accounts": [linked], "_storageReady": true])
    let window = hostAccountTable(linkedAccounts)
    defer { precondition(!window.isVisible) }
    NativeCore.drain(when: { false }) { fatalError("The fixture Close is still pending") }
    linkedAccounts.refresh(config: ["accounts": [linked], "_storageReady": false])
    func enterButton() -> NSButton {
        descendants(linkedAccounts.view).compactMap { $0 as? NSButton }
            .first { $0.identifier?.rawValue == "action.0.fixture-desktop" }!
    }
    precondition(enterButton().isEnabled)
    choose(enterButton())
    precondition(!enterButton().isEnabled, "A linked Enter click was discarded during a normal Close")
    finishFixtureDesktopLaunch()
    RunLoop.main.run(until: Date().addingTimeInterval(0.05))
    precondition(!enterButton().isEnabled, "Finishing the launch bypassed double-click protection")
    waitFor { enterButton().isEnabled }
    NativeCore.cancelDrain()

    var presentedEditor: NSWindowController?
    let unlinked: [String: Any] = ["id": "unlinked", "username": "unlinked@example.test"]
    let accounts = AccountsController(config: ["accounts": [unlinked]]) { presentedEditor = $0 }
    linkedAccounts.view.removeFromSuperview()
    window.contentView!.addSubview(accounts.view)
    func unlinkedEnter() -> NSButton {
        descendants(accounts.view).compactMap { $0 as? NSButton }
            .first { $0.identifier?.rawValue == "action.0.unlinked" }!
    }
    NativeCore.drain(when: { false }) { fatalError("The fixture Close is still pending") }
    accounts.refresh(config: ["accounts": [unlinked], "_storageReady": false])
    precondition(!unlinkedEnter().isEnabled && presentedEditor == nil)
    NativeCore.cancelDrain()
    accounts.refresh(config: ["accounts": [unlinked], "_storageReady": true])
    choose(unlinkedEnter())
    precondition(presentedEditor?.window?.isVisible == false, "Enter must present the unlinked editor immediately")
    presentedEditor?.close()
    precondition(accounts.canLaunchShortcut)
}
verifyAccountCallbacksAfterClose()
print("Passed account write and Enter replies during normal and cancelled Close")

private func verifyRejectedToggleBatches() {
    let table = AccountsController(config: ["accounts": []])
    var messages: [String] = []
    table.onStatus = { messages.append($0); table.clearToggleWarningOwnership() }
    func submit(_ hasTail: Bool) {
        table.requestToggle("rejected-toggle", enabled: true)
        if hasTail { table.requestToggle("tail-toggle", enabled: false) }
        NativeCore.flushAccountToggles()
        precondition(toggleBatchStarted.wait(timeout: .now() + 3) == .success)
    }
    for barrier in [nil, "accounts.save", "accounts.delete"] as [String?] {
        table.clearToggleWarningOwnership()
        messages.removeAll()
        tailEnabled = true; tailAtBarrier = nil; tailAttempted = false
        submit(true)
        if let barrier {
            NativeCore.request(["op": barrier, "id": "toggle-queue-barrier"]) { _ in }
        }
        table.requestToggle("tail-toggle", enabled: true)
        NativeCore.flushAccountToggles()
        resumeToggleBatch.signal()
        atIdle()
        precondition(tailAttempted == (barrier != nil) && tailEnabled)
        precondition(tailAtBarrier == (barrier == nil ? nil : false), "FIFO barrier missed the pre-barrier OFF")
        precondition(messages == (barrier == nil ? ["Rejected toggle"] : []))
    }
    // A fresh click on the same account in the same segment suppresses the old warning.
    messages.removeAll()
    submit(false)
    table.requestToggle("rejected-toggle", enabled: false)
    NativeCore.flushAccountToggles()
    resumeToggleBatch.signal()
    precondition(toggleBatchStarted.wait(timeout: .now() + 3) == .success)
    waitFor { NativeCore.pending == 1 }
    precondition(messages.isEmpty)
    resumeToggleBatch.signal()
    atIdle()
    precondition(messages == ["Rejected toggle"])
    table.requestToggle("tail-toggle", enabled: false)
    precondition(messages.last == "")
    NativeCore.flushAccountToggles()
    atIdle()
}
verifyRejectedToggleBatches()
print("Passed partial toggle rejection, stale warnings, and Save/Delete ordering barriers")

// Pre-UUID account IDs survive migration. Rust uses the exact UTF-8 spelling,
// even for two names that compare equal as Swift strings.
private func verifyLegacyIDs() {
    let first = "caf\u{e9}", second = "cafe\u{301}"
    precondition(first == second && !first.utf8.elementsEqual(second.utf8))
    let rows = [["id": first, "username": "one@example.test"],
                ["id": second, "username": "two@example.test"]]
    let privateBoard = NSPasteboard.withUniqueName()
    defer { privateBoard.releaseGlobally() }
    var editor: NSWindowController?
    let table = AccountsController(config: ["accounts": rows], pasteboard: privateBoard) { editor = $0 }
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 550, height: 260),
                          styleMask: [.titled], backing: .buffered, defer: false)
    let root = window.contentView!
    root.addSubview(table.view)
    func controls(_ title: String) -> [NSButton] {
        descendants(root).compactMap { $0 as? NSButton }.filter { $0.accessibilityLabel() == title }
    }
    let copyFirst = controls("Copy email")[0]
    choose(copyFirst)
    precondition(copyFirst.toolTip == "Email copied" && controls("Copy email").count == 1)
    let email = descendants(root).compactMap { $0 as? NSTextField }.first { $0.stringValue == "one@example.test" }!
    precondition(email.isSelectable && !email.isEditable)
    email.selectText(nil)
    let selection = email.currentEditor()!
    selection.selectedRange = NSRange(location: 0, length: 3)
    precondition((selection.string as NSString).substring(with: selection.selectedRange) == "one")
    table.requestToggle(first, enabled: false)
    table.requestToggle(second, enabled: true)
    NativeCore.flushAccountToggles()
    atIdle()
    let refreshedEmail = descendants(root).compactMap { $0 as? NSTextField }.first { $0.stringValue == "one@example.test" }!
    precondition(refreshedEmail.currentEditor()?.selectedRange == NSRange(location: 0, length: 3),
                 "Changing an account through a background task must preserve selected email text")
    logLock.lock()
    let intents = requests.last { $0["op"] as? String == "accounts.setEnabled" }!["intents"] as! [[String: Any]]
    logLock.unlock()
    precondition(intents.compactMap { ($0["id"] as? String).map { Array($0.utf8) } } == [Array(first.utf8), Array(second.utf8)])

    let open = controls("Open desktop")[1]
    precondition(open.accessibilityHelp() == "Choose the Windows App device for this account")
    choose(open)
    waitFor { editor != nil }
    let draftFields = descendants(editor!.window!.contentView!).compactMap { $0 as? NSTextField }
    precondition(draftFields.first { $0.accessibilityLabel() == "Email" }?.stringValue == "two@example.test")
    let deviceInfo = descendants(editor!.window!.contentView!).first { $0.accessibilityLabel() == "About VM device" }!
    precondition(deviceInfo.accessibilityHelp()?.contains("With multiple accounts") == true)
    table.refresh(config: ["accounts": [rows[1]]])
    precondition(deviceInfo.accessibilityHelp()?.contains("With one account") == true)
    table.refresh(config: ["accounts": rows])
    precondition(deviceInfo.accessibilityHelp()?.contains("With multiple accounts") == true)
    func addControl() -> NSButton {
        descendants(root).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "addAccount" }!
    }
    precondition(!addControl().isEnabled)
    table.refresh(config: ["accounts": [rows[0]], "_storageReady": false])
    precondition(addControl().isEnabled, "The Add control must allow returning to the removed account's open editor")
    table.refresh(config: ["accounts": [], "_storageReady": false])
    let emptyAdd = addControl()
    let emptyHeading = descendants(root).compactMap { $0 as? NSTextField }.first { $0.stringValue == "No accounts yet" }!
    let tile = descendants(root).compactMap { $0 as? NSImageView }.first { $0.image != nil }!.superview!
    precondition(emptyAdd.isEnabled && emptyAdd.bezelColor != nil && tile.frame.size == NSSize(width: 42, height: 42))
    precondition(tile.frame.maxY <= emptyHeading.frame.minY && emptyHeading.frame.maxY <= emptyAdd.frame.minY)
    table.refresh(config: ["accounts": rows, "_storageReady": true])
    precondition(!addControl().isEnabled)
    editor?.close()

    choose(controls("Delete account")[1])
    table.refresh(config: ["accounts": [rows[0]]])
    precondition(!descendants(root).contains { $0.accessibilityLabel() == "Delete account?" })
    let reserved = ["id": "addAccount", "username": "legacy@example.test"]
    let buttonsID = ["id": "action.1.addAccount", "username": "older@example.test"]
    table.refresh(config: ["accounts": [reserved, buttonsID]])
    let legacySwitch = descendants(root).compactMap { $0 as? NativeSwitch }.first!
    precondition(window.makeFirstResponder(legacySwitch))
    table.refresh(config: ["accounts": [buttonsID, reserved]])
    precondition((window.firstResponder as? NativeSwitch)?.accessibilityLabel() == legacySwitch.accessibilityLabel())
    let copyReserved = controls("Copy email")[1]
    precondition(window.makeFirstResponder(copyReserved))
    table.refresh(config: ["accounts": [buttonsID, reserved, rows[0]]])
    precondition((window.firstResponder as? NSButton)?.identifier == copyReserved.identifier)
    precondition(!window.isVisible && !window.isKeyWindow)
}
verifyLegacyIDs()
print("Passed byte-exact legacy account selection, independent switches, copy feedback, and selectable email")

private func verifyReplacedAccountControls() {
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let old = ["id": "removed", "username": "old@example.test"]
    let current = ["id": "current", "username": "current@example.test"]
    var editors = 0
    let table = AccountsController(config: ["accounts": [old]], pasteboard: board) { _ in editors += 1 }
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 550, height: 260),
                          styleMask: [.titled], backing: .buffered, defer: false)
    let root = window.contentView!
    root.addSubview(table.view)
    func buttons() -> [NSButton] {
        descendants(root).compactMap { $0 as? NSButton }.filter { $0.identifier?.rawValue.hasPrefix("action.") == true }
    }
    let oldButtons = buttons()
    let oldSwitch = descendants(root).compactMap { $0 as? NativeSwitch }.first!
    // Accessibility clients can retain a cell across an account refresh.
    func sendDelayedAction(_ control: NSControl) {
        if let cell = (control as? NSButton)?.cell { _ = cell.accessibilityPerformPress() }
        else if let action = control.action { _ = control.sendAction(action, to: control.target) }
    }
    let oldCopy = oldButtons.first { $0.accessibilityLabel() == "Copy email" }!
    table.refresh(config: ["accounts": [["id": "removed", "username": "renamed@example.test"]]])
    sendDelayedAction(oldCopy)
    precondition(board.string(forType: .string) == "renamed@example.test", "A retained button must use the current email")
    board.clearContents()
    table.refresh(config: ["accounts": [current]])
    sendDelayedAction(oldCopy)
    precondition(board.string(forType: .string) == nil, "A replaced row copied the previous email")
    for button in oldButtons { sendDelayedAction(button) }
    sendDelayedAction(oldSwitch)
    precondition(editors == 0 && !descendants(root).contains { $0.isAccessibilityModal() })
    NativeCore.flushAccountToggles()
    atIdle()
    logLock.lock()
    let staleWrite = requests.contains { ($0["intents"] as? [[String: Any]])?.contains { $0["id"] as? String == "removed" } == true }
    logLock.unlock()
    precondition(!staleWrite)
    let currentCopy = buttons().first { $0.accessibilityLabel() == "Copy email" }!
    choose(currentCopy)
    precondition(board.string(forType: .string) == current["username"] && !window.isVisible)
    table.view.removeFromSuperview()
    board.clearContents()
    sendDelayedAction(currentCopy)
    precondition(board.string(forType: .string) == nil, "A hidden account page must ignore a delayed press")
}
verifyReplacedAccountControls()

private func verifyAccountRowClickProximity() {
    let accounts = (0..<9).map { ["id": "id\($0)", "username": "person\($0)@example.test"] }
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let table = AccountsController(config: ["accounts": accounts], pasteboard: board)
    let window = hostAccountTable(table)
    let root = window.contentView!
    func size(_ height: CGFloat) {
        window.setContentSize(.init(width: 552, height: height))
        table.view.frame = root.bounds
        table.view.layoutSubtreeIfNeeded()
    }
    size(400)
    func action(_ index: Int, row: Int = 0) -> NSButton {
        descendants(table.view).compactMap { $0 as? NSButton }
            .first { $0.identifier?.rawValue == "action.\(index).id\(row)" }!
    }
    let copy = action(1), edit = action(2)
    let tile = copy.convert(copy.bounds, to: nil)
    func hit(_ x: CGFloat, _ y: CGFloat) -> NSView? {
        let point = NSPoint(x: x, y: y)
        return root.hitTest(root.superview?.convert(point, from: nil) ?? point)
    }
    for margin: CGFloat in [1, 3, 5] {
        let point = NSPoint(x: tile.midX, y: tile.maxY + margin)
        precondition(hit(point.x, point.y) === copy)
        board.clearContents()
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 100,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
            if type == .leftMouseDown { copy.mouseDown(with: event) } else { copy.mouseUp(with: event) }
        }
        precondition(board.string(forType: .string) == accounts[0]["username"])
    }
    precondition(hit(tile.midX, tile.maxY + 6) !== copy)
    precondition(hit(tile.maxX + 3, tile.midY) === copy)
    precondition(hit(tile.maxX + 4, tile.midY) === edit, "The later tile wins an exact tie")
    precondition(hit(tile.maxX + 5, tile.midY) === edit)
    precondition(hit(tile.maxX + 3, tile.maxY + 4) === copy)
    let corner = hit(tile.maxX + 4, tile.maxY + 4)
    precondition(corner !== copy && corner !== edit, "The hit radius is circular at the corner")
    copy.isEnabled = false
    precondition(hit(tile.midX, tile.maxY + 1) !== copy)
    copy.isEnabled = true

    let email = descendants(table.view).compactMap { $0 as? NSTextField }
        .first { $0.stringValue == accounts[0]["username"] }!
    let label = email.convert(email.bounds, to: nil)
    precondition(hit(label.midX, label.midY) === email)
    let toggle = descendants(table.view).compactMap { $0 as? NativeSwitch }.first!
    let track = toggle.convert(toggle.bounds, to: nil)
    precondition(hit(track.midX, track.maxY + 3) === toggle)

    size(100)
    let hidden = action(1, row: 1)
    let clipped = hidden.convert(hidden.bounds, to: nil)
    precondition(hidden.visibleRect.isEmpty && hit(clipped.midX, clipped.midY) !== hidden)
    size(400)
    choose(action(3))
    table.view.layoutSubtreeIfNeeded()
    precondition(descendants(root).contains { $0.isAccessibilityModal() })
    precondition(hit(tile.midX, tile.midY) !== copy && hit(tile.midX, tile.maxY + 3) !== copy)
    precondition(!window.isVisible && !window.isKeyWindow)
}
verifyAccountRowClickProximity()

// The native field receives only events explicitly placed in this fixture's
// queue, for an unordered, never-key window. No system mouse event is posted.
private func verifyCopyAcrossRows() {
    let first = "first@example.test", second = "second@example.test"
    let flagEmail = "a🇵🇱b@example.test"
    let records = [["id": "a", "username": first], ["id": "b", "username": second],
                   ["id": "unicode", "username": flagEmail]]
    let table = AccountsController(config: ["accounts": records])
    final class UnorderedWindow: NSWindow {
        let drag = NativeLabelDragSelection()
        override func fieldEditor(_ createFlag: Bool, for object: Any?) -> NSText? {
            drag.fieldEditor(for: object, create: createFlag) ?? super.fieldEditor(createFlag, for: object)
        }
        override var canBecomeKey: Bool { false }
        override var canBecomeMain: Bool { false }
        override func order(_ place: NSWindow.OrderingMode, relativeTo otherWin: Int) {}
    }
    let window = UnorderedWindow(contentRect: .init(x: 0, y: 0, width: 552, height: 280),
                          styleMask: [.titled], backing: .buffered, defer: false)
    let root = window.contentView!
    root.addSubview(table.view)
    table.view.frame = root.bounds
    table.view.layoutSubtreeIfNeeded()
    let drag = window.drag
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    func field(_ value: String) -> NSTextField {
        descendants(root).compactMap { $0 as? NSTextField }.first { $0.stringValue == value }!
    }
    func select(_ start: NSTextField, _ from: Int, _ end: NSTextField, _ to: Int, below: Bool = false,
                observeDrag: Bool = false, shift: Bool = false, clickCount: Int = 1) {
        let time = ProcessInfo.processInfo.systemUptime
        func point(_ field: NSTextField, _ index: Int) -> NSPoint {
            if field.stringValue == flagEmail && [1, 3, 5].contains(index) {
                let flag = field.accessibilityFrame(for: .init(location: 1, length: 4))
                let x = flag.minX + CGFloat(index - 1) / 4 * flag.width
                return window.convertPoint(fromScreen: .init(x: x + 0.1, y: flag.midY))
            }
            let location = field.accessibilityFrame(for: .init(location: index, length: 1))
            return window.convertPoint(fromScreen: .init(x: location.minX + 0.1, y: location.midY))
        }
        func event(_ type: NSEvent.EventType, _ point: NSPoint) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: shift ? .shift : [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: clickCount, pressure: 1)!
        }
        let down = event(.leftMouseDown, point(start, from))
        var finish = point(end, to)
        if below { finish.y = end.convert(end.bounds, to: nil).minY - 2 }
        if !shift { start.selectText(nil) }
        func dispatchDown() {
            if start.currentEditor() == nil { start.selectText(nil) }
            (start.currentEditor() as! NSTextView).mouseDown(with: down)
        }
        let up = event(.leftMouseUp, finish)
        var sawHighlight = false
        if clickCount > 1 {
            NSApp.postEvent(up, atStart: true)
            precondition(!drag.track(down, in: window, dispatch: dispatchDown))
            dispatchDown()
        } else if observeDrag {
            let deadline = ProcessInfo.processInfo.systemUptime + 5
            let check = Timer(timeInterval: 0.01, repeats: true) { timer in
                sawHighlight = end.subviews.contains { String(describing: type(of: $0)) == "LabelHighlight" }
                if sawHighlight || ProcessInfo.processInfo.systemUptime >= deadline {
                    timer.invalidate()
                    NSApp.postEvent(up, atStart: true)
                }
            }
            RunLoop.main.add(check, forMode: .eventTracking)
            NSApp.postEvent(event(.leftMouseDragged, finish), atStart: true)
            precondition(drag.track(down, in: window, dispatch: dispatchDown), "The test drag must begin on a selectable label")
            check.invalidate()
            precondition(sawHighlight, "Cross-label highlighting must appear before mouseUp")
        } else {
            NSApp.postEvent(up, atStart: true)
            NSApp.postEvent(event(.leftMouseDragged, finish), atStart: true)
            precondition(drag.track(down, in: window, dispatch: dispatchDown), "The test drag must begin on a selectable label")
        }
    }

    select(field(first), 2, field(second), 6, observeDrag: true)
    precondition(window.firstResponder === drag && drag.responds(to: NSSelectorFromString("copy:")))
    precondition(drag.copy(to: board) && board.string(forType: .string) == "rst@example.test\n\nsecond")
    let scroll = descendants(table.view).compactMap { $0 as? NativeVerticalScrollView }.first!
    let fullSize = root.bounds.size
    window.setContentSize(.init(width: fullSize.width, height: 141))
    table.view.frame = root.bounds
    table.view.layoutSubtreeIfNeeded()
    func scrollRows(to y: CGFloat) {
        let clip = scroll.contentView
        clip.scroll(to: clip.constrainBoundsRect(clip.bounds.offsetBy(dx: 0, dy: y - clip.bounds.minY)).origin)
        scroll.reflectScrolledClipView(clip)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
    for multiple in [false, true] {
        select(field(first), 2, multiple ? field(second) : field(first), 6)
        scrollRows(to: 23)
        let visible = field(first).bounds.intersection(field(first).visibleRect)
        precondition(!visible.isEmpty && visible.height < field(first).bounds.height)
        let text = multiple ? "rst@example.test\n\nsecond" : "rst@"
        func copiesSelection() -> Bool {
            drag.copy(to: board) || (window.firstResponder as? NativeLabelTextView)?.copy(to: board) == true
        }
        precondition(copiesSelection() && board.string(forType: .string) == text)
        scrollRows(to: 49)
        precondition(field(first).bounds.intersection(field(first).visibleRect).isEmpty)
        precondition(!field(second).bounds.intersection(field(second).visibleRect).isEmpty)
        scrollRows(to: 0)
        precondition(!copiesSelection(), "A selection must be cleared when either end scrolls completely out of view")
        select(field(first), 2, multiple ? field(second) : field(first), 6)
        let moreRows = (0..<8).map { ["id": "extra-\($0)", "username": "extra\($0)@example.test"] }
        table.refresh(config: ["accounts": [records[1]] + moreRows + [records[0], records[2]]])
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        precondition(!copiesSelection(), "A refresh must not restore a selection that moved outside the viewport")
        precondition(scroll.documentVisibleRect.minY == 0)
        table.refresh(config: ["accounts": records])
    }
    window.setContentSize(fullSize)
    table.view.frame = root.bounds
    table.view.layoutSubtreeIfNeeded()
    select(field(first), 2, field(second), 6)
    let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
        windowNumber: window.windowNumber, context: nil, characters: "\u{1b}",
        charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53)!
    _ = drag.track(escape, in: window, dispatch: {})
    precondition(!drag.copy(to: board))
    for type in [NSEvent.EventType.leftMouseDown, .rightMouseDown, .otherMouseDown] {
        for multiple in [true, false] {
            select(field(first), 2, multiple ? field(second) : field(first), 6)
            let outside = NSEvent.mouseEvent(with: type, location: NSPoint(x: 1, y: 1), modifierFlags: [],
                timestamp: 1, windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
            precondition(!drag.track(outside, in: window, dispatch: {}))
            precondition(window.firstResponder !== drag && !(window.firstResponder is NativeLabelTextView),
                         "A press outside the selectable text clears it before mouse-up")
        }
    }
    select(field(second), 6, field(first), 2)
    precondition(drag.copy(to: board) && board.string(forType: .string) == "rst@example.test\n\nsecond")
    // The same partial endpoints and commands are exercised in the egui reference.
    func press(_ code: UInt16, _ modifiers: NSEvent.ModifierFlags) {
        let key: [UInt16: String] = [123: "\u{f702}", 124: "\u{f703}", 115: "\u{f729}", 119: "\u{f72b}"]
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: key[code]!,
            charactersIgnoringModifiers: key[code]!, isARepeat: false, keyCode: code)!
        window.firstResponder!.keyDown(with: event)
    }
    let both = "rst@example.test\n\n" + second
    func expectCopy(_ expected: String) {
        let copied = drag.copy(to: board) || (window.firstResponder as? NativeLabelTextView)?.copy(to: board) == true
        precondition(copied && board.string(forType: .string) == expected,
                     "Expected \(expected), got \(board.string(forType: .string) ?? "")")
    }
    func controlLetter(_ code: UInt16, _ character: String) {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .control,
            timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: character,
            charactersIgnoringModifiers: character, isARepeat: false, keyCode: code)!
        window.firstResponder!.keyDown(with: event)
    }
    select(field(first), 2, field(second), 6)
    controlLetter(11, "и") // physical B moves the caret left into the second email
    precondition(field(second).currentEditor()?.selectedRange == .init(location: 5, length: 0))
    controlLetter(3, "а")  // physical F
    precondition(field(second).currentEditor()?.selectedRange == .init(location: 6, length: 0))
    let flagField = field(flagEmail)
    select(flagField, 1, flagField, 1)
    press(124, .shift)
    expectCopy("🇵")
    let editor = flagField.currentEditor() as! NativeLabelTextView
    func caretX(_ index: Int) -> CGFloat {
        editor.firstRect(forCharacterRange: NSRange(location: index, length: 0), actualRange: nil).minX
    }
    precondition(abs(caretX(3) - (caretX(1) + caretX(5)) / 2) < 2, "The caret inside a flag must follow its scalar positions")
    for (start, end) in [(1, 3), (3, 1)] {
        select(flagField, start, flagField, end)
        expectCopy("🇵")
    }
    for backwards in [false, true] {
        if backwards { select(flagField, 3, field(second), 15) }
        else { select(field(second), 15, flagField, 3) }
        expectCopy("test\n\na🇵")
        // Render only the cross-label highlight into a transparent bitmap, so
        // the second regional indicator's pixels remain measurable.
        let overlay = flagField.subviews.first { String(describing: type(of: $0)) == "LabelHighlight" }!
        let image = NSImage(size: overlay.bounds.size, flipped: overlay.isFlipped) { _ in
            overlay.draw(overlay.bounds)
            return true
        }
        let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
        let flag = flagField.convert(window.convertFromScreen(flagField.accessibilityFrame(for: .init(location: 1, length: 4))), from: nil)
        func painted(_ x: CGFloat) -> Bool {
            let column = Int(x * CGFloat(bitmap.pixelsWide) / overlay.bounds.width)
            return (0..<bitmap.pixelsHigh).contains { (bitmap.colorAt(x: column, y: $0)?.alphaComponent ?? 0) > 0.1 }
        }
        precondition(painted(flag.minX + flag.width * 0.25) && !painted(flag.minX + flag.width * 0.75),
                     "Across rows the highlight must cover only the first regional indicator")
    }
    select(flagField, 1, flagField, 3)
    NativeLabelSelection.updateValue(of: flagField, to: "ae\u{301}b@example.test")
    expectCopy("e")
    press(124, [])
    press(124, .shift)
    expectCopy("\u{301}")
    precondition(abs(caretX(2) - caretX(3)) < 1, "A combining mark has zero horizontal advance")
    NativeLabelSelection.updateValue(of: flagField, to: flagEmail)
    expectCopy("🇱")
    for (count, expected) in [(2, "example"), (3, first)] {
        select(field(first), 9, field(first), 9, clickCount: count)
        expectCopy(expected)
    }
    for (code, expected) in [(124, "mple"), (123, "exa")] {
        select(field(first), 9, field(first), 9)
        press(UInt16(code), [.shift, .option])
        expectCopy(expected)
    }
    for (source, start, end, destination, target, expected) in [
        (first, 2, 2, second, 6, "rst@example.test\n\nsecond"),
        (first, 5, 2, second, 6, "@example.test\n\nsecond"),
        (second, 6, 10, first, 2, "rst@example.test\n\nsecond")
    ] {
        let range = NSRange(location: min(start, end), length: abs(end - start))
        select(field(source), start, field(source), end)
        table.refresh(config: ["accounts": records, "_storageReady": false])
        precondition(field(source).currentEditor()?.selectedRange == range,
                     "A background table refresh must retain the selection anchor")
        select(field(destination), target, field(destination), target, shift: true)
        expectCopy(expected)
        table.refresh(config: ["accounts": records, "_storageReady": true])
    }
    for (code, flags, forward, reverse) in [
        (124, NSEvent.ModifierFlags.shift, "rst@example.test\n\nsecond@", "st@example.test\n\nsecond"),
        (123, .shift, "rst@example.test\n\nsecon", "irst@example.test\n\nsecond"),
        (123, [], both, first), (124, [], second, first + "\n\nsecond"),
        (124, [.shift, .option], "rst@example.test\n\nsecond@example", "@example.test\n\nsecond"),
        (123, [.shift, .option], both, first + "\n\nsecond"),
        (0, .command, both, first),
        (115, .shift, both, first + "\n\nsecond"), (119, .shift, both, first + "\n\nsecond")
    ] {
        for backwards in [false, true] {
            if backwards { select(field(second), 6, field(first), 2) }
            else { select(field(first), 2, field(second), 6) }
            if code == 0 { window.firstResponder!.selectAll(nil) }
            else { press(UInt16(code), flags) }
            expectCopy(backwards ? reverse : forward)
        }
    }
    for backwards in [false, true] {
        for (endpoint, forward, reverse) in [(first, "rs", "t@example.test\n\nsecond"), (second, "rst@example.test\n\nseco", "nd")] {
            if backwards { select(field(second), 6, field(first), 2) }
            else { select(field(first), 2, field(second), 6) }
            select(field(endpoint), 4, field(endpoint), 4, shift: true)
            expectCopy(backwards ? reverse : forward)
        }
    }
    select(field(first), 2, field(second), 6, below: true)
    precondition(drag.copy(to: board) && board.string(forType: .string) == "rst@example.test\n\n" + second)
    select(field(first), 2, field(second), 6)
    let inserted = ["id": "c", "username": "middle@example.test"]
    let middleRows = [records[0], inserted, records[1], records[2]]
    table.refresh(config: ["accounts": middleRows])
    expectCopy("rst@example.test\n\nmiddle@example.test\n\nsecond")
    table.refresh(config: ["accounts": [records[1], inserted, records[0], records[2]]])
    expectCopy("@example.test\n\nmiddle@example.test\n\nfi")
    table.refresh(config: ["accounts": records])
    expectCopy("rst@example.test\n\nsecond")
    var renamedRows = records
    renamedRows[0]["username"] = "😀First@example.test"
    renamedRows[1]["username"] = "Second😀@example.test"
    table.refresh(config: ["accounts": renamedRows])
    expectCopy("irst@example.test\n\nSecond")
    table.refresh(config: ["accounts": records, "_storageReady": false])
    precondition(drag.copy(to: board) && board.string(forType: .string) == "rst@example.test\n\nsecond")
    table.refresh(config: ["accounts": [records[0]], "_storageReady": true])
    precondition(!drag.copy(to: board))
    select(field(first), 0, field(first), 5)
    precondition(!drag.copy(to: board) && field(first).currentEditor()?.selectedRange.length == 5)
    let fieldEditor = field(first).currentEditor() as! NativeLabelTextView
    precondition(fieldEditor.copy(to: board) && board.string(forType: .string) == "first")
    fieldEditor.setSelectedRange(.init(location: 3, length: 0))
    for selector in [#selector(NSText.copy(_:)), #selector(NSText.cut(_:))] {
        precondition(fieldEditor.validateMenuItem(NSMenuItem(title: "", action: selector, keyEquivalent: "")))
    }
    precondition(fieldEditor.copy(to: board) && board.string(forType: .string) == first)
    _ = drag.track(escape, in: window, dispatch: {})
    precondition(field(first).currentEditor() == nil)

    let deleteAction = descendants(root).compactMap { $0 as? NSButton }.first { $0.accessibilityLabel() == "Delete account" }!
    choose(deleteAction)
    root.layoutSubtreeIfNeeded()
    select(field("Delete account?"), 2, field("The password saved in AutoLogin is also deleted."), 8)
    precondition(drag.copy(to: board))
    let dialog = board.string(forType: .string)!
    precondition(dialog.contains("lete account?") && dialog.contains("The pass") && !dialog.contains("ACTIONS"))
    choose(descendants(root).compactMap { $0 as? NSButton }.first { $0.title == "Cancel" }!)
    precondition(!drag.copy(to: board))
    table.refresh(config: ["accounts": records])
    table.view.frame = root.bounds
    table.view.layoutSubtreeIfNeeded()
    for button in [1, 2] {
        func send(_ type: NSEvent.EventType, _ field: NSTextField, at index: Int) {
            let frame = field.accessibilityFrame(for: .init(location: index, length: 1))
            let point = window.convertPoint(fromScreen: .init(x: frame.minX + 0.1, y: frame.midY))
            let event = secondaryEvent(type, button: button, at: point, in: window)
            precondition(drag.track(event, in: window) { preconditionFailure("A text menu must not open") })
        }
        let start: NSEvent.EventType = button == 1 ? .rightMouseDown : .otherMouseDown
        let move: NSEvent.EventType = button == 1 ? .rightMouseDragged : .otherMouseDragged
        let end: NSEvent.EventType = button == 1 ? .rightMouseUp : .otherMouseUp
        send(start, field(first), at: 2)
        send(move, field(first), at: 4)
        expectCopy("rs")
        send(move, field(second), at: 6)
        expectCopy("rst@example.test\n\nsecond")
        send(end, field(second), at: 6)
        expectCopy("rst@example.test\n\nsecond")
    }
    precondition(!window.isVisible && !window.isKeyWindow)
}
verifyCopyAcrossRows()
print("Passed forward, reverse, refreshed and single-label selection in an unordered Accounts window")

private func verifyAccountMonogramColors() {
    func colors(_ records: [[String: String]]) -> [(CGColor, CGColor)] {
        let table = AccountsController(config: ["accounts": records])
        let labels = descendants(table.view).compactMap { $0 as? NSTextField }.filter { $0.stringValue == "AM" }
        precondition(labels.count == records.count)
        return labels.sorted { $0.superview!.frame.minY < $1.superview!.frame.minY }.map {
            ($0.superview!.layer!.backgroundColor!, $0.textColor!.cgColor)
        }
    }
    let firstDevice = colors([
        ["id": "a", "username": "a.morgan@example.test"],
        ["id": "b", "username": "alex.morgan@office.test"]
    ])
    let otherDevice = colors([
        ["id": "d", "username": "  ALEX.MORGAN@OFFICE.TEST "],
        ["id": "c", "username": "A.Morgan@Example.Test"]
    ])
    precondition(firstDevice[0] == (NativeTheme.rgb(232, 238, 255).cgColor, NativeTheme.rgb(65, 84, 155).cgColor))
    precondition(firstDevice[1] == (NativeTheme.rgb(242, 231, 251).cgColor, NativeTheme.rgb(122, 76, 147).cgColor))
    precondition(firstDevice[0] == otherDevice[1] && firstDevice[1] == otherDevice[0],
                 "The same email must keep its badge colors across devices, IDs and row order")
}
verifyAccountMonogramColors()

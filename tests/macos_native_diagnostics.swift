import AppKit

#if WAAL_DIAGNOSTICS
enum DiagnosticsFixture {
    static let runStarted = DispatchSemaphore(value: 0)
    static let statusStarted = DispatchSemaphore(value: 0)
    static let finishRun = DispatchSemaphore(value: 0)
    static let finishStatus = DispatchSemaphore(value: 0)
    static let output = Array(repeating: "simulated window description", count: 100).joined(separator: "\n")
    static var failStatus = false

    static func reply(to command: [String: Any]) -> String? {
        let result: [String: Any]
        switch command["op"] as? String {
        case "diagnostics.run":
            precondition(!Thread.isMainThread)
            runStarted.signal()
            precondition(finishRun.wait(timeout: .now() + 3) == .success)
            result = ["output": output]
        case "diagnostics.status":
            precondition(!Thread.isMainThread)
            let config = command["snapshot"] as! [String: Any]
            precondition(config["accounts"] as? [String] == ["example"])
            statusStarted.signal()
            precondition(finishStatus.wait(timeout: .now() + 3) == .success)
            result = failStatus ? ["error": "fixture failure"] : ["fields": [["test_field", "first"]]]
        default: return nil
        }
        return String(decoding: try! JSONSerialization.data(withJSONObject: result), as: UTF8.self)
    }
}

// Reproduce the two partial endpoints of the egui scroll-boundary selection.
private func verifyReportSelectionAcrossScrollView() {
    final class UnorderedWindow: NSWindow {
        let drag = NativeLabelDragSelection()
        override var canBecomeKey: Bool { false }
        override var canBecomeMain: Bool { false }
        override func order(_ place: NSWindow.OrderingMode, relativeTo otherWin: Int) {}
        override func fieldEditor(_ create: Bool, for object: Any?) -> NSText? {
            drag.fieldEditor(for: object, create: create) ?? super.fieldEditor(create, for: object)
        }
    }
    let window = UnorderedWindow(contentRect: NSRect(x: 0, y: 0, width: 380, height: 180),
                                 styleMask: [.borderless], backing: .buffered, defer: false)
    let root = window.contentView!
    let caption = NSTextField(labelWithString: "external")
    caption.isSelectable = true
    caption.frame = NSRect(x: 12, y: 145, width: 90, height: 18)
    root.addSubview(caption)
    let scroll = NSScrollView(frame: NSRect(x: 12, y: 10, width: 355, height: 128))
    scroll.hasVerticalScroller = true
    let report = NativeLabelTextView(frame: NSRect(origin: .zero, size: scroll.contentSize))
    report.isEditable = false
    report.isSelectable = true
    report.string = "report line"
    scroll.documentView = report
    root.addSubview(scroll)
    window.layoutIfNeeded()
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }

    func cursor(_ field: NSView, at index: Int) -> NSPoint {
        let r = field.accessibilityFrame(for: NSRange(location: index, length: 1))
        return window.convertPoint(fromScreen: NSPoint(x: r.minX + 0.1, y: r.midY))
    }
    func selectReport(at end: Int, backwards: Bool, separator: String) {
        let outside = cursor(caption, at: 2), inside = cursor(report, at: end)
        let a = backwards ? inside : outside, b = backwards ? outside : inside
        if backwards { window.makeFirstResponder(report) } else { caption.selectText(nil) }
        func event(_ type: NSEvent.EventType, _ point: NSPoint) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                               windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        let down = event(.leftMouseDown, a)
        let up = event(.leftMouseUp, b)
        var current: NSEvent? = down
        precondition(window.drag.track(down, in: window, currentEvent: { current }) { current = up })
        let expected = "ternal" + separator + (report.string as NSString).substring(to: end)
        precondition(window.drag.copy(to: board) && board.string(forType: .string) == expected,
                     "Crossing the report scroll boundary must copy both partial endpoints")
        precondition(!window.isVisible && !window.isKeyWindow)
    }
    for direction in [false, true] {
        selectReport(at: 4, backwards: direction, separator: "\n\n")
        NativeLabelSelection.updateValue(of: caption, to: "x🦊updated")
        precondition(window.drag.copy(to: board) && board.string(forType: .string) == "updated\n\nrepo")
        NativeLabelSelection.updateValue(of: caption, to: "external")
    }

    // Copy a triple-clicked logical line. AppKit's default paragraph selection
    // includes the newline, which would add a blank line when pasted elsewhere.
    report.string = "first row\n🦊 second row\nlast row"
    window.makeFirstResponder(report)
    for (index, expected) in [(3, "first row"), (17, "🦊 second row"), (27, "last row")] {
        let point = cursor(report, at: index)
        let time = ProcessInfo.processInfo.systemUptime
        func click(_ type: NSEvent.EventType) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                               timestamp: time + (type == .leftMouseUp ? 0.01 : 0),
                               windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 3, pressure: 1)!
        }
        NSApp.postEvent(click(.leftMouseUp), atStart: true)
        report.mouseDown(with: click(.leftMouseDown))
        precondition(report.copy(to: board) && board.string(forType: .string) == expected)
    }

    // Home and End move the active endpoint within the middle line, while
    // Shift keeps the other endpoint in place, including a reversed selection.
    for (code, flags, expected) in [
        (UInt16(115), NSEvent.ModifierFlags(), NSRange(location: 10, length: 0)),
        (119, [], NSRange(location: 23, length: 0)),
        (115, [.shift], NSRange(location: 10, length: 9)),
        (119, [.shift], NSRange(location: 19, length: 4)),
        (115, [.control, .shift], NSRange(location: 0, length: 19)),
        (119, [.control, .shift], NSRange(location: 19, length: 13)),
    ] {
        report.setSelectedRange(.init(location: 16, length: 3), affinity: .upstream, stillSelecting: false)
        let char = code == 115 ? "\u{f729}" : "\u{f72b}"
        let key = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 1,
                                   windowNumber: window.windowNumber, context: nil, characters: char,
                                   charactersIgnoringModifiers: char, isARepeat: false, keyCode: code)!
        report.keyDown(with: key)
        precondition(report.selectedRange() == expected, "Unexpected range for Home/End: \(report.selectedRange())")
    }

    let rows = String(repeating: "earlier row\n", count: 60)
    report.isVerticallyResizable = true
    report.string = rows + "report line"
    let nearBottom = (rows as NSString).length + 4
    report.scrollRangeToVisible(NSRange(location: nearBottom, length: 1))
    precondition(scroll.contentView.bounds.minY > 0)
    for direction in [false, true] { selectReport(at: nearBottom, backwards: direction, separator: " ") }
}
#endif

func verifyDiagnosticsPresentation(in app: NSApplication, timing: PanelTiming) {
    func children(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(children) }
    let title = "Offscreen diagnostic navigation"
    let owner = NativePanel(["title": title, "mode": "window", "tab": "diagnose", "fullWindowHeight": 500,
                             "config": ["accounts": [], "settings": [:], "_storageReady": true],
                             "status": ["known": true, "accessibility": true,
                                        "lastFill": ["attempt": "1", "fields": [["fill_status", "ready"]]]]], timing: timing)
    owner.prepareContent()
    let window = app.windows.first { $0.title == title }!
    let content = window.contentView!
    let tabs = children(content).compactMap { $0 as? NSSegmentedControl }.first!
    let pages = (0..<tabs.segmentCount).compactMap(tabs.label(forSegment:))
    #if WAAL_DIAGNOSTICS
    verifyReportSelectionAcrossScrollView()
    precondition(pages == ["Accounts", "Settings", "Diagnose"] && tabs.selectedSegment == 2)
    let reportView = children(content).compactMap { $0 as? NSTextView }.first!
    let initialFields = children(content).compactMap { $0 as? NSTextField }
    precondition(initialFields.contains { $0.stringValue == "fill_status:" } && initialFields.contains { $0.stringValue == "ready" },
                 "Each diagnostic key and value must be selectable individually")
    precondition(reportView.string.isEmpty && !reportView.isEditable && reportView.isSelectable)
    window.layoutIfNeeded()
    precondition(abs(content.bounds.height - 500) < 1)
    precondition(reportView.enclosingScrollView!.isHidden)
    let labelBoard = NSPasteboard.withUniqueName()
    defer { labelBoard.releaseGlobally() }
    for expected in ["fill_status:", "ready"] {
        let field = initialFields.first { $0.stringValue == expected }!
        field.selectText(nil)
        let editor = field.currentEditor() as! NativeLabelTextView
        editor.setSelectedRange(NSRange(location: 1, length: 0))
        precondition(editor.copy(to: labelBoard) && labelBoard.string(forType: .string) == expected)
    }
    for segment in [0, 2] {
        tabs.selectedSegment = segment
        precondition(app.sendAction(tabs.action!, to: tabs.target, from: tabs))
    }
    precondition(children(content).contains(reportView) && !window.isVisible)

    let probe = DiagnosticsController()
    final class ReportWindow: NSWindow {
        private let selection = NativeLabelDragSelection()
        override func fieldEditor(_ create: Bool, for object: Any?) -> NSText? {
            selection.fieldEditor(for: object, create: create) ?? super.fieldEditor(create, for: object)
        }
    }
    let wrapping = DiagnosticFields(placeholder: "")
    let wrapped = ReportWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 480),
                               styleMask: [.borderless], backing: .buffered, defer: true)
    wrapped.contentView = wrapping
    let value = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau"
    wrapping.show([["fill_status", value], ["next", "ready"]])
    wrapped.layoutIfNeeded()
    let labels = children(wrapping).compactMap { $0 as? NSTextField }
    let key = labels.first { $0.stringValue == "fill_status:" }!
    let reading = labels.first { $0.stringValue == value }!
    let following = labels.first { $0.stringValue == "next:" }!
    func glyph(_ field: NSTextField, _ index: Int) -> NSRect {
        wrapped.convertFromScreen(field.accessibilityFrame(for: NSRange(location: index, length: 1)))
    }
    let keyStart = glyph(key, 0), first = glyph(reading, 0)
    let final = glyph(reading, (value as NSString).length - 1)
    precondition(abs(first.midY - keyStart.midY) < 3 && first.minX > glyph(key, 11).minX,
                 "At 200 logical points the value must start on the key's row")
    let secondLine = (1..<(value as NSString).length).first { glyph(reading, $0).midY < first.midY - 5 }!
    precondition(abs(glyph(reading, secondLine).minX - keyStart.minX) < 4 && glyph(following, 0).midY < final.midY - 5,
                 "A continuation starts at the left edge and the next key follows the entire value")
    precondition(wrapped.contentView!.hitTest(wrapped.contentView!.superview!.convert(NSPoint(x: keyStart.midX, y: keyStart.midY), from: nil)) === key)
    reading.selectText(nil)
    let text = reading.currentEditor() as! NativeLabelTextView
    let editingFirst = wrapped.convertFromScreen(text.firstRect(forCharacterRange: NSRange(location: 0, length: 1),
                                                                actualRange: nil))
    precondition(abs(editingFirst.minX - first.minX) < 4 && abs(editingFirst.midY - first.midY) < 4,
                 "Selecting a wrapped value must retain its first-line indentation")
    let selection = NSRange(location: secondLine - 1, length: 7)
    text.setSelectedRange(selection)
    let wrappingBoard = NSPasteboard.withUniqueName()
    defer { wrappingBoard.releaseGlobally() }
    precondition(text.copy(to: wrappingBoard) && wrappingBoard.string(forType: .string) == (value as NSString).substring(with: selection))
    wrapped.setContentSize(NSSize(width: 90, height: 480))
    wrapped.layoutIfNeeded()
    wrapping.layoutSubtreeIfNeeded()
    precondition(reading.currentEditor() === text && text.selectedRange() == selection,
                 "Resizing a diagnostic field preserves the selected characters")
    wrapped.makeFirstResponder(nil)
    let narrowFirst = glyph(reading, 0), narrowKeyEnd = glyph(key, key.stringValue.utf16.count - 1)
    precondition(abs(narrowFirst.minX - glyph(key, 0).minX) < 4 && narrowFirst.midY < narrowKeyEnd.midY - 5,
                 "A word that cannot fit after a wrapped key starts on the next row")
    wrapped.setContentSize(NSSize(width: 130, height: 480))
    wrapping.show([["password_lookup_start_ms", value], ["next", "ready"]])
    wrapped.layoutIfNeeded()
    wrapping.layoutSubtreeIfNeeded()
    let newFields = children(wrapping).compactMap { $0 as? NSTextField }
    let longKey = newFields.first { $0.stringValue == "password_lookup_start_ms:" }!
    let shared = newFields.first { $0.stringValue == value }!
    let lastKeyGlyph = glyph(longKey, longKey.stringValue.utf16.count - 1), sharedFirst = glyph(shared, 0)
    precondition(abs(lastKeyGlyph.midY - sharedFirst.midY) < 4 && sharedFirst.minX > lastKeyGlyph.maxX,
                 "A wrapped key shares its last row when the first value word fits")
    longKey.selectText(nil)
    let keyEditor = longKey.currentEditor() as! NativeLabelTextView
    precondition(keyEditor.copy(to: wrappingBoard) && wrappingBoard.string(forType: .string) == "password_lookup_start_ms:",
                 "Copying a wrapped diagnostic key retains its spelling without visual breaks")
    precondition(!wrapped.isVisible && !wrapped.isKeyWindow)
    let host = ReportWindow(contentRect: NSRect(x: 0, y: 0, width: 552, height: 500),
                        styleMask: [.borderless], backing: .buffered, defer: true)
    host.contentView = probe.view
    let pageControls = children(probe.view)
    let headerRefresh = pageControls.compactMap { $0 as? NSButton }.first { $0.title == "Refresh Status" }!
    let actions = headerRefresh.superview!.subviews.compactMap { $0 as? NSButton }
    precondition(actions.map(\.title) == ["Refresh Status", "Run Diagnosis", "Copy Output", "Clear Diagnosis"])
    precondition(pageControls.compactMap { $0 as? NSTextField }.allSatisfy(\.isSelectable))
    precondition(host.makeFirstResponder(headerRefresh))
    let subtitle = pageControls.compactMap { $0 as? NSTextField }.first { $0.stringValue.hasPrefix("Inspect Windows App") }!
    for width in [552, 270, 689, 690, 960, 552] {
        host.setContentSize(NSSize(width: width, height: 500))
        host.layoutIfNeeded()
        probe.view.layoutSubtreeIfNeeded()
        let rectangles = actions.map { $0.convert($0.bounds, to: probe.view) }
        if width >= 500 { precondition(rectangles.allSatisfy { probe.view.bounds.contains($0) }) }
        precondition(zip(actions, rectangles).allSatisfy { $1.width >= $0.intrinsicContentSize.width || $1.height > 28 })
        precondition(Set(rectangles.map { $0.maxY.rounded() }).count == 1)
        if width == 552 {
            let first = rectangles[0], last = rectangles[3]
            precondition(abs(first.minX - 35) < 1 && abs(probe.view.bounds.height - first.maxY - 104) < 1 &&
                         abs(last.minX - 399.6) < 1 && abs(last.width - 89.4) < 1 && last.height == 44,
                         "The Rust header wraps Clear Diagnosis in the remaining space on this row")
        } else if width == 690 {
            let first = rectangles[0]
            precondition(abs(first.minX - 533.9) < 1 && abs(probe.view.bounds.height - first.maxY - 61.5) < 1,
                         "The wide Rust header centers its actions next to the text")
        } else if width == 270 {
            let expected: [(CGFloat, CGFloat, CGFloat)] = [(35, 121.1, 28), (164.1, 66.8, 58),
                                                           (238.8, 34.7, 197), (281.6, 34.2, 265)]
            for (rect, (x, width, height)) in zip(rectangles, expected) {
                precondition(abs(rect.minX - x) < 1 && abs(rect.width - width) < 1 && rect.height == height &&
                             abs(probe.view.bounds.height - rect.maxY - 148) < 1, "Narrow Rust action rectangle: \(rect)")
            }
            let viewport = probe.view.bounds
            precondition(probe.view.clipsToBounds && viewport.intersection(rectangles[2]).width > 0 &&
                         viewport.intersection(rectangles[2]).width < rectangles[2].width && !viewport.intersects(rectangles[3]),
                         "The viewport clips Copy partially and Clear completely")
        }
        let description = subtitle.convert(subtitle.bounds, to: probe.view)
        if width >= 690 {
            precondition(rectangles.first!.midX > rectangles.last!.midX &&
                         rectangles.first!.minX >= description.maxX,
                         "Wide diagnostics places its actions beside the description, with Refresh at the right edge")
        } else {
            precondition(rectangles.first!.midX < rectangles[1].midX &&
                         rectangles.allSatisfy { $0.maxY <= description.minY + 1 })
        }
        precondition(host.firstResponder === headerRefresh && !host.isVisible)
    }

    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let diagnostics = DiagnosticsController(pasteboard: board)
    host.setContentSize(NSSize(width: 552, height: 500))
    host.contentView = diagnostics.view
    var notices: [String] = []
    diagnostics.onStatus = { notices.append($0) }
    diagnostics.snapshot = { ["accounts": ["example"]] }
    let controls = children(diagnostics.view)
    let report = controls.compactMap { $0 as? NSTextView }.first!
    let buttons = controls.compactMap { $0 as? NSButton }
    let run = buttons.filter { $0.title == "Run Diagnosis" }
    let refresh = buttons.first { $0.title == "Refresh Status" }!
    let copy = buttons.first { $0.title == "Copy Output" }!
    let clear = buttons.first { $0.title == "Clear Diagnosis" }!
    func press(_ button: NSButton) {
        precondition(button.isEnabled && app.sendAction(button.action!, to: button.target, from: button))
    }
    func section(_ text: String) -> NSTextField {
        children(diagnostics.view).compactMap { $0 as? NSTextField }.first { !$0.isHiddenOrHasHiddenAncestor && $0.stringValue.contains(text) }!
    }
    func awaitNotice(_ text: String) {
        let deadline = Date().addingTimeInterval(3)
        while !notices.contains(text) && Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(notices.contains(text), text)
    }
    precondition(run.count == 2 && !copy.isEnabled && !clear.isEnabled && notices.isEmpty)
    host.layoutIfNeeded()
    let emptyHint = section("Run a diagnosis to inspect")
    let hintRect = emptyHint.convert(emptyHint.bounds, to: nil)
    let emptyRun = run.first { $0.superview !== refresh.superview }!
    let emptyRect = emptyRun.convert(emptyRun.bounds, to: nil)
    precondition(abs(emptyRect.midX - diagnostics.view.bounds.midX) < 1 && (0...20).contains(hintRect.minY - emptyRect.maxY),
                 "The fallback Run action belongs directly below the empty-state instructions")
    press(run[1])
    press(refresh)
    precondition(DiagnosticsFixture.runStarted.wait(timeout: .now() + 3) == .success)
    precondition(DiagnosticsFixture.statusStarted.wait(timeout: .now() + 3) == .success)
    precondition(run.allSatisfy { !$0.isEnabled } && !refresh.isEnabled && !copy.isEnabled)
    precondition(section("Running diagnosis...").isSelectable && section("Refreshing status...").isSelectable)
    DiagnosticsFixture.finishStatus.signal()
    awaitNotice("Runtime status refreshed")
    precondition(section("test_field:").enclosingScrollView == nil && refresh.isEnabled && !run[0].isEnabled)
    DiagnosticsFixture.finishRun.signal()
    awaitNotice("Diagnosis complete")
    precondition(report.string == DiagnosticsFixture.output && run[1].isHidden && clear.isEnabled)
    host.layoutIfNeeded()
    let outputScroll = report.enclosingScrollView!
    let clip = outputScroll.contentView
    let origin = section("test_field:").accessibilityFrame()
    host.setContentSize(NSSize(width: 270, height: 500))
    host.layoutIfNeeded()
    let copyFrame = copy.convert(copy.bounds, to: diagnostics.view)
    let exposed = NSPoint(x: diagnostics.view.bounds.maxX - 6, y: copyFrame.midY)
    let target = diagnostics.view.hitTest(diagnostics.view.convert(exposed, to: diagnostics.view.superview))
    precondition(target === copy, "The painted part of the narrow Copy action must remain clickable")
    press(copy)
    precondition(board.string(forType: .string) == DiagnosticsFixture.output)
    precondition(host.makeFirstResponder(copy))
    let tab = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 1,
        windowNumber: host.windowNumber, context: nil, characters: "\t", charactersIgnoringModifiers: "\t", isARepeat: false, keyCode: 48)!
    precondition(NativeNavigationControl.handleKey(tab, in: host) && host.firstResponder === clear,
                 "The clipped Clear action remains next in keyboard order")
    host.setContentSize(NSSize(width: 552, height: 500))
    host.layoutIfNeeded()
    _ = emptyRun.accessibilityPerformPress()
    precondition(report.string == DiagnosticsFixture.output && copy.isEnabled,
                 "A retained empty-state action must not rerun a finished report")
    host.contentView = NSView()
    board.clearContents()
    for detached in [copy, clear, refresh, run[0]] {
        _ = detached.accessibilityPerformPress()
    }
    precondition(board.string(forType: .string) == nil && report.string == DiagnosticsFixture.output
                 && refresh.isEnabled && run[0].isEnabled,
                 "Controls from a previously displayed diagnostics page must not dispatch actions")
    host.contentView = diagnostics.view
    host.layoutIfNeeded()
    clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: NSPoint(x: 0, y: 80), size: clip.bounds.size)).origin)
    precondition(clip.bounds.minY > 0 && section("test_field:").accessibilityFrame() == origin,
                 "Output scrolls independently of Runtime status and Last fill attempt")
    press(copy)
    precondition(board.string(forType: .string) == DiagnosticsFixture.output)
    let selected = (report.string as NSString).range(of: "simulated window description", options: .backwards)
    precondition(host.makeFirstResponder(report))
    for range in [selected, NSRange(location: selected.location, length: 0)] {
        report.setSelectedRange(range)
        for selector in [#selector(NSText.copy(_:)), #selector(NSText.cut(_:))] {
            let menuItem = NSMenuItem(title: "", action: selector, keyEquivalent: "")
            precondition(report.validateMenuItem(menuItem), "A selected report label accepts both Copy and Cut")
            board.clearContents()
            precondition(app.sendAction(selector, to: report, from: menuItem))
            let expected = range.length == 0 ? DiagnosticsFixture.output : (report.string as NSString).substring(with: range)
            precondition(board.string(forType: .string) == expected && report.string == DiagnosticsFixture.output)
        }
    }
    report.setSelectedRange(selected)
    let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                                  windowNumber: host.windowNumber, context: nil, characters: "\u{1b}",
                                  charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53)!
    _ = NativeLabelDragSelection().track(escape, in: host) { preconditionFailure("Unexpected pointer tracking") }
    precondition(host.firstResponder !== report && report.selectedRange().length == 0 && !host.isVisible)
    report.setSelectedRange(selected)
    diagnostics.updateLastFill(["attempt": "abc", "fields": [["fill_status", "one"]]])
    precondition((report.string as NSString).substring(with: report.selectedRange()) == "simulated window description",
                 "A new fill attempt discarded the user's selection in diagnostic output")
    diagnostics.updateLastFill(["attempt": "abc", "fields": [["fill_status", "different"]]])
    diagnostics.updateLastFill(nil)
    precondition(section("one").enclosingScrollView == nil && !children(diagnostics.view).compactMap { $0 as? NSTextField }.contains { $0.stringValue == "different" })
    let changing = section("one")
    diagnostics.updateLastFill(["attempt": "def", "fields": [["fill_status", "ready"]]])
    changing.selectText(nil)
    (changing.currentEditor() as! NSTextView).setSelectedRange(NSRange(location: 1, length: 3),
                                                              affinity: .upstream, stillSelecting: false)
    for (attempt, value, selectedText) in [("ghi", "x🦊yz!", "🦊yz"), ("jkl", "no", "o"), ("again", "again", "gai")] {
        diagnostics.updateLastFill(["attempt": attempt, "fields": [["fill_status", value]]])
        guard let text = changing.currentEditor() as? NSTextView else {
            preconditionFailure("Refreshing a diagnostic value discarded its selection")
        }
        precondition((text.string as NSString).substring(with: text.selectedRange()) == selectedText
                     && text.selectionAffinity == .upstream)
    }
    (changing.currentEditor() as! NSTextView).setSelectedRange(NSRange(location: 0, length: 1))
    diagnostics.updateLastFill(["attempt": "mno", "fields": [["fill_status", "two"]]])
    precondition(changing.currentEditor()?.selectedRange == NSRange(location: 0, length: 1))
    DiagnosticsFixture.failStatus = true
    press(refresh)
    DiagnosticsFixture.finishStatus.signal()
    awaitNotice("Runtime status failed")
    precondition(section("test_field:").isSelectable)
    host.layoutIfNeeded()
    clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: NSPoint(x: 0, y: 220), size: clip.bounds.size)).origin)
    let offsetBeforeClear = clip.bounds.minY
    precondition(offsetBeforeClear > 0)
    press(clear)
    precondition(!copy.isEnabled && !clear.isEnabled && !run[1].isHidden && section("two").isSelectable)
    precondition(!report.string.contains(DiagnosticsFixture.output))
    // A write can keep the window usable after Close. Report reads neither block
    // termination nor manufacture a worker error while that write drains.
    DiagnosticsFixture.failStatus = false
    notices.removeAll()
    NativeCore.drain(when: { false }) { preconditionFailure("Still draining") }
    press(run[0])
    press(refresh)
    precondition(DiagnosticsFixture.runStarted.wait(timeout: .now() + 3) == .success)
    DiagnosticsFixture.finishRun.signal()
    DiagnosticsFixture.finishStatus.signal()
    awaitNotice("Diagnosis complete")
    awaitNotice("Runtime status refreshed")
    host.layoutIfNeeded()
    precondition(abs(clip.bounds.minY - offsetBeforeClear) < 1,
                 "Replacing the diagnostic output reset its scroll position")
    NativeCore.cancelDrain()
    #else
    precondition(pages == ["Accounts", "Settings"] && tabs.selectedSegment == 0 && !window.isVisible)
    #endif
}

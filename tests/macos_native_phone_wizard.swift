// Run with script/test_native_phone_wizard.sh.
import AppKit

private func verifyPickerClick(in window: NSWindow) {
    final class Probe: NativeChoiceButton {
        var opened = 0
        override func performClick(_ sender: Any?) { opened += 1 }
    }
    let picker = Probe(frame: NSRect(x: 8, y: 8, width: 120, height: 30), pullsDown: false)
    window.contentView!.addSubview(picker)
    defer { picker.removeFromSuperview() }
    func event(_ type: NSEvent.EventType, x: CGFloat = 12, time: TimeInterval) -> NSEvent {
        let location = picker.convert(NSPoint(x: x, y: 12), to: nil)
        return NSEvent.mouseEvent(with: type, location: location, modifierFlags: [], timestamp: time,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    picker.mouseDown(with: event(.leftMouseDown, time: 1))
    precondition(picker.opened == 0)
    picker.mouseUp(with: event(.leftMouseUp, time: 2))
    picker.mouseDown(with: event(.leftMouseDown, time: 3))
    picker.mouseDragged(with: event(.leftMouseDragged, x: 21, time: 3.1))
    picker.mouseUp(with: event(.leftMouseUp, time: 3.2))
    precondition(picker.opened == 0, "A hold or drag must not open the device list")
    picker.mouseDown(with: event(.leftMouseDown, time: 4))
    picker.mouseUp(with: event(.leftMouseUp, x: 14, time: 4.2))
    precondition(picker.opened == 1 && !window.isVisible && !window.isKeyWindow)
}

enum NativeZoom { static let factor: CGFloat = 1 }

enum NativeCore {
    static var calls: [(String, String?)] = []
    static var available = ["a", "b"]
    static var selected = "a"
    static var page = "phones"
    static var backEnabled = true
    static var choicesEnabled = true
    static let signingName = "Long account name with an organization, department and signing team identifier · Team ID"
    static var cleanup = false
    static var detail = "Checking connection"
    static var noPhones = false
    static var canOpenPairing = false
    static var pairingError: String?
    static var instructions = false
    static var preparing = false
    static let deviceName = String(repeating: "Fixture iPhone ", count: 6)
    static let scopeCaption = "Used by all accounts on this Mac."
    static let pairingInstruction = "Unlock your iPhone. In Device Hub, choose + → Pair Nearby Device and confirm Trust on the phone."

    static func phoneWizard(_ action: String, value: String?) throws -> [String: Any] {
        precondition(Thread.isMainThread)
        calls.append((action, value))
        switch action {
        case "open": page = value ?? "phones"
        case "pick": selected = value!
        case "connect": page = "helper"; backEnabled = false
        case "back": precondition(backEnabled); page = "closed"
        case "leave": page = "closed"; cleanup = true
        case "focus", "tick", "refreshDevice": break
        default: fatalError("Unexpected fixture action")
        }
        if preparing {
            return ["page": "helper", "title": "Set up iPhone automation", "backTitle": "Back", "backEnabled": false,
                    "blocks": [["title": "PREPARE AUTOMATION", "rows": [
                        ["kind": "progress", "text": "Preparing the iPhone helper…", "inlineActions": true],
                        ["kind": "button", "text": "Cancel", "action": "cancel", "enabled": true]
                    ]]]]
        }
        if instructions {
            return ["page": "details", "title": "iPhone sign-in", "backTitle": "Back to Settings",
                    "backEnabled": true, "blocks": [["title": "SHARED IPHONE", "rows": [
                        ["kind": "text", "text": deviceName, "help": deviceName, "truncate": true],
                        ["kind": "text", "text": "Connected over Wi-Fi", "muted": true]
                    ], "trailingActions": [
                        ["kind": "button", "action": "phones", "text": "Connect iPhone…"],
                        ["kind": "button", "action": "refreshDevice", "text": "Refresh"]
                    ]], ["title": "SIGNING ACCOUNT", "rows": [
                        ["kind": "choice", "text": "Signing account", "action": "pick", "showsLabel": false, "selected": "a",
                         "options": [["id": "a", "title": signingName, "shortTitle": "Long account name"]]],
                        ["kind": "step", "label": "Before sign-in", "text": "Unlock your iPhone on the same Wi-Fi as your Mac."]
                    ]], ["title": "", "rows": [["kind": "text", "text": "Footer", "muted": true]]]]]
        }
        var connection: [[String: Any]] = [["kind": "text", "text": scopeCaption, "muted": true]]
        if noPhones {
            connection.append(["kind": "text", "text": "No paired iPhones found."])
        } else {
            connection.append(["kind": "choice", "text": "Paired iPhone", "action": "pick", "selected": selected,
                               "enabled": choicesEnabled, "showsLabel": false, "wrapsOptions": false, "placeholder": "Choose iPhone…",
                               "options": available.map { ["id": $0, "title": "Fixture iPhone", "help": "Fixture iPhone", "shortTitle": "Phone " + $0] }])
            connection.append(["kind": "progress", "labelID": "prepareProgress", "text": detail])
        }
        connection.append(["kind": "button", "text": "Refresh iPhones", "action": "refreshPhones", "startSides": true])
        connection.append(["kind": "button", "action": "connect", "text": "Connect iPhone", "enabled": !noPhones, "primary": true,
                           "help": "Connect over Wi-Fi and prepare the sign-in helper if needed."])
        if let pairingError { connection.append(["kind": "text", "text": pairingError, "labelID": "connectionFeedback"]) }
        let steps: [[String: Any]] = [
            ["kind": "step", "label": "Device Hub", "text": pairingInstruction],
            ["kind": "step", "label": "Older Xcode", "text": "Window → Devices and Simulators"],
            ["kind": "step", "label": "Wi-Fi", "text": "Fixture pairing help"],
            ["kind": "button", "text": "Open device pairing…", "action": "pair", "enabled": canOpenPairing],
            ["kind": "link", "text": "Get Xcode", "url": "https://apps.apple.com/app/xcode/id497799835"]
        ]
        let pairing: [String: Any] = noPhones ? ["title": "PAIR YOUR IPHONE", "rows": steps] :
            ["title": "", "card": true, "rows": [["kind": "disclosure", "text": "Pair another iPhone", "rows": steps]]]
        return [
            "page": page, "pendingExit": cleanup, "title": page == "phones" ? "iPhone connection" : "Set up automation",
            "backTitle": "Back to Settings", "backEnabled": backEnabled,
            "blocks": [["title": "SHARED IPHONE", "rows": connection], pairing]
        ]
    }
}

@main
private enum WizardTest {
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        let navigation = NativePhoneWizard.NavigationState()
        let wizard = NativePhoneWizard(navigation: navigation)
        final class TestPanel: NSPanel {
            private let labels = NativeLabelDragSelection()
            override func fieldEditor(_ createFlag: Bool, for object: Any?) -> NSText? {
                labels.fieldEditor(for: object, create: createFlag) ?? super.fieldEditor(createFlag, for: object)
            }
        }
        let window = TestPanel(contentRect: NSRect(x: 0, y: 0, width: 552, height: 230),
                             styleMask: [.borderless], backing: .buffered, defer: true)
        let container = NSView(frame: NSRect(x: 0, y: 0, width: 552, height: 230))
        window.contentView = container
        verifyPickerClick(in: window)
        container.addSubview(wizard.view)
        wizard.popupHost = container
        var closed = 0
        wizard.onClosed = { closed += 1 }
        func flatten(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(flatten) }
        func controls() -> [NSView] { flatten(wizard.view) }
        func button(_ title: String) -> NSButton { controls().compactMap { $0 as? NSButton }.first { $0.title == title }! }
        func picker() -> NativeChoiceButton { controls().compactMap { $0 as? NativeChoiceButton }.first! }
        func click(_ button: NSButton) { _ = app.sendAction(button.action!, to: button.target, from: button) }
        func hasText(_ text: String) -> Bool { controls().compactMap { $0 as? NSTextField }.contains { $0.stringValue == text } }
        func accessibleCell(_ control: NSControl) -> NSCell {
            let cell = control.cell!
            precondition((control.superview?.accessibilityChildren() ?? []).contains { ($0 as AnyObject) === cell })
            return cell
        }
        wizard.open()
        precondition(NativeCore.calls.last?.0 == "open" && NativeCore.calls.last?.1 == nil)
        wizard.view.layoutSubtreeIfNeeded()
        precondition(!hasText("Paired iPhone") && picker().selectedItem?.representedObject as? String == "a")
        for caption in ["iPhone connection", "SHARED IPHONE", NativeCore.scopeCaption] {
            let label = controls().compactMap { $0 as? NSTextField }.first { $0.stringValue == caption }!
            precondition(label.isSelectable && !label.isEditable)
            if caption == NativeCore.scopeCaption { precondition(label.textColor == NativeTheme.muted) }
        }
        precondition(picker().cell?.title == "Phone a" && picker().selectedItem?.title == "Fixture iPhone")
        precondition(accessibleCell(picker()).accessibilityLabel() == "Paired iPhone")
        precondition(accessibleCell(picker()).accessibilityValue() as? String == "Phone a")
        let cards = controls().compactMap { $0 as? NSBox }
        precondition(cards.count == 2)
        let connectionCard = cards.first { picker().isDescendant(of: $0) }!
        let pairingCard = cards.first { button("Pair another iPhone").isDescendant(of: $0) }!
        let originalPhoneSize = wizard.view.frame.size
        for width: CGFloat in [552, 340, 230] {
            wizard.view.setFrameSize(NSSize(width: width, height: originalPhoneSize.height))
            wizard.view.layoutSubtreeIfNeeded()
            func frame(_ view: NSView) -> NSRect { view.convert(view.bounds, to: wizard.view) }
            let field = frame(picker()), card = frame(connectionCard)
            let connect = button("Connect iPhone"), refresh = button("Refresh iPhones")
            precondition(connectionCard !== pairingCard && card.minY > frame(pairingCard).maxY)
            precondition(refresh.isDescendant(of: connectionCard) && connect.isDescendant(of: connectionCard))
            precondition(abs(field.minX - card.minX - (card.maxX - field.maxX)) < 1 &&
                         field.width >= card.width - 22, "The phone menu should span the padded card")
            precondition(frame(refresh).maxY < field.minY && frame(connect).maxY < field.minY)
        }
        wizard.view.setFrameSize(originalPhoneSize)
        wizard.view.layoutSubtreeIfNeeded()
        let spinner = controls().compactMap { $0 as? NativeSpinner }.first!
        precondition(spinner.bounds.size == NSSize(width: 28, height: 28) && spinner.accessibilityRole() == .progressIndicator)
        let arc = spinner.arc(at: 0.25)
        var arcPoint = NSPoint.zero
        _ = arc.element(at: 0, associatedPoints: &arcPoint)
        precondition(arc.elementCount == 12 && arc.lineWidth == 3 && abs(arcPoint.x - 14) < 0.001 && abs(arcPoint.y - 26) < 0.001)
        _ = arc.element(at: 11, associatedPoints: &arcPoint)
        let lastAngle = Double.pi / 2 + 4 * Double.pi / 3 * sin(0.25) * 11 / 12
        precondition(abs(arcPoint.x - (14 + 12 * cos(lastAngle))) < 0.001 && abs(arcPoint.y - (14 + 12 * sin(lastAngle))) < 0.001)

        precondition(button("Connect iPhone").toolTip == "Connect over Wi-Fi and prepare the sign-in helper if needed.")
        let primary = button("Connect iPhone")
        let bitmap = primary.bitmapImageRepForCachingDisplay(in: primary.bounds)!
        primary.cacheDisplay(in: primary.bounds, to: bitmap)
        let fill = bitmap.colorAt(x: 7, y: Int(bitmap.pixelsHigh / 2))!.usingColorSpace(.sRGB)!
        precondition(!primary.isBordered && primary.font == NativeTheme.font(13, semibold: true) &&
                     fill.blueComponent > max(fill.redComponent, fill.greenComponent) + 0.35 &&
                     fill.alphaComponent > 0.99, "The connection action must render as the filled primary button")
        precondition(wizard.preferredContentSize.height > 100)
        let collapsedHeight = wizard.preferredContentSize.height
        let pairingHeader = button("Pair another iPhone")
        let headerPoint = pairingHeader.convert(NSPoint(x: pairingHeader.bounds.midX, y: pairingHeader.bounds.midY), to: nil)
        func headerEvent(_ type: NSEvent.EventType, at time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: headerPoint, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        pairingHeader.mouseDown(with: headerEvent(.leftMouseDown, at: 1))
        NativeCore.canOpenPairing = true
        wizard.tick()
        pairingHeader.mouseUp(with: headerEvent(.leftMouseUp, at: 1.1))
        precondition(hasText("Fixture pairing help"), "A pairing result must not swallow the click on its disclosure")
        precondition(button("Open device pairing…").isEnabled)
        precondition(hasText("Fixture pairing help") && accessibleCell(button("Get Xcode")).accessibilityRole() == .link)
        // Replace only the external URL action. Route the simulated click through the live link button.
        final class LinkTarget: NSObject {
            var opens = 0
            @objc func open() { opens += 1 }
        }
        let xcodeLink = button("Get Xcode"), linkTarget = LinkTarget()
        let originalTarget = xcodeLink.target, originalAction = xcodeLink.action
        xcodeLink.target = linkTarget
        xcodeLink.action = #selector(LinkTarget.open)
        let linkPoint = xcodeLink.convert(NSPoint(x: xcodeLink.bounds.midX, y: xcodeLink.bounds.midY), to: nil)
        func pointer(_ type: NSEvent.EventType, _ time: TimeInterval, _ number: Int64, _ dx: CGFloat = 0) -> NSEvent {
            let synthetic = NSEvent.mouseEvent(with: type, location: NSPoint(x: linkPoint.x + dx, y: linkPoint.y),
                modifierFlags: [], timestamp: time, windowNumber: window.windowNumber, context: nil,
                eventNumber: 1, clickCount: 1, pressure: 1)!.cgEvent!
            synthetic.setIntegerValueField(.mouseEventButtonNumber, value: number)
            return NSEvent(cgEvent: synthetic)!
        }
        xcodeLink.otherMouseDown(with: pointer(.otherMouseDown, 1, 2))
        xcodeLink.otherMouseUp(with: pointer(.otherMouseUp, 1.1, 2))
        precondition(linkTarget.opens == 1, "Middle click must open the Xcode link once")
        xcodeLink.otherMouseDown(with: pointer(.otherMouseDown, 2, 2))
        xcodeLink.otherMouseDragged(with: pointer(.otherMouseDragged, 2.1, 2, 10))
        xcodeLink.otherMouseUp(with: pointer(.otherMouseUp, 2.2, 2))
        xcodeLink.otherMouseDown(with: pointer(.otherMouseDown, 3, 3))
        xcodeLink.otherMouseUp(with: pointer(.otherMouseUp, 3.1, 3))
        precondition(linkTarget.opens == 1)
        // Route events through the same label tracker as the application window.
        _ = xcodeLink.scrollToVisible(xcodeLink.bounds)
        let linkSelection = NativeLabelDragSelection()
        let caption = (xcodeLink as! NativeSelectableLink).captionField
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        func linkEvent(_ kind: NSEvent.EventType, _ fraction: CGFloat, _ time: TimeInterval) {
            let point = xcodeLink.convert(NSPoint(x: fraction * xcodeLink.bounds.width, y: xcodeLink.bounds.midY), to: nil)
            let event = NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
            precondition(linkSelection.track(event, in: window, dispatch: {}), "The visible link participates in label selection")
        }
        linkEvent(.leftMouseDown, 0.5, 4)
        linkEvent(.leftMouseUp, 0.5, 4.1)
        precondition(linkTarget.opens == 2, "A primary click opens the link exactly once")
        linkEvent(.leftMouseDown, 0.01, 5)
        linkEvent(.leftMouseDragged, 0.99, 5.1)
        linkEvent(.leftMouseUp, 0.99, 5.2)
        guard let editor = caption.currentEditor() as? NativeLabelTextView else {
            preconditionFailure("The link caption must acquire a text selection after dragging")
        }
        precondition(editor.copy(to: board) && board.string(forType: .string) == "Get Xcode" && linkTarget.opens == 2,
                     "Dragging the link copies its caption without following the URL")
        window.makeFirstResponder(nil)
        xcodeLink.target = originalTarget
        xcodeLink.action = originalAction
        let disclosure = accessibleCell(button("Pair another iPhone"))
        precondition(disclosure.accessibilityRole() == .disclosureTriangle && disclosure.isAccessibilityExpanded())
        precondition(wizard.preferredContentSize.height > collapsedHeight)
        func helpLabel() -> NSTextField {
            controls().compactMap { $0 as? NSTextField }.first { $0.stringValue == "Fixture pairing help" }!
        }
        let disclosureFrame = button("Pair another iPhone").convert(button("Pair another iPhone").bounds, to: wizard.view)
        let stepTitle = controls().compactMap { $0 as? NSTextField }.first { $0.stringValue == "Device Hub" }!
        let helpAlignment = stepTitle.superview!.convert(stepTitle.alignmentRect(forFrame: stepTitle.frame), to: wizard.view)
        precondition(abs(helpAlignment.minX - disclosureFrame.minX - 18) < 0.01, "Expanded help uses the Rust disclosure indent")
        let linkHover = NSEvent.enterExitEvent(with: .mouseEntered, location: linkPoint, modifierFlags: [], timestamp: 1,
            windowNumber: window.windowNumber, context: nil, eventNumber: 1, trackingNumber: 0, userData: nil)!
        xcodeLink.mouseEntered(with: linkHover)
        precondition(xcodeLink.attributedTitle.attribute(.underlineStyle, at: 0, effectiveRange: nil) as? Int == 1)
        xcodeLink.mouseExited(with: linkHover)
        precondition(xcodeLink.attributedTitle.attribute(.underlineStyle, at: 0, effectiveRange: nil) as? Int == 0)
        helpLabel().selectText(nil)
        let range = ("Fixture pairing help" as NSString).range(of: "pairing")
        (helpLabel().currentEditor() as! NSTextView).setSelectedRange(range)
        NativeCore.detail = "Pairing status updated"
        wizard.tick()
        precondition((helpLabel().currentEditor() as? NSTextView)?.selectedRange() == range)
        func progressLabel() -> NSTextField {
            controls().compactMap { $0 as? NSTextField }.first { $0.stringValue == NativeCore.detail }!
        }
        _ = progressLabel().scrollToVisible(progressLabel().bounds)
        progressLabel().selectText(nil)
        (progressLabel().currentEditor() as! NSTextView).setSelectedRange(.init(location: 1, length: 3),
                                                                          affinity: .upstream, stillSelecting: false)
        for (value, expected) in [("x🦊yz!", "🦊yz"), ("no", "o"), ("again", "gai")] {
            NativeCore.detail = value
            wizard.tick()
            guard let editor = progressLabel().currentEditor() as? NSTextView else {
                preconditionFailure("Progress updates must preserve the selected characters")
            }
            precondition((editor.string as NSString).substring(with: editor.selectedRange()) == expected &&
                         editor.selectionAffinity == .upstream)
        }
        NativeCore.selected = ""
        wizard.tick()
        let first = picker()
        let pointInPicker = first.convert(NSPoint(x: first.bounds.midX, y: first.bounds.midY), to: nil)
        first.mouseDown(with: NSEvent.mouseEvent(with: .leftMouseDown, location: pointInPicker, modifierFlags: [],
            timestamp: 1, windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!)
        // The phone list can arrive before the saved device is known.
        NativeCore.selected = "a"
        wizard.tick()
        precondition(picker() === first && first.cell?.title == "Phone a",
                     "Resolving the saved device must keep the pressed picker attached")
        // Release outside to avoid opening a system menu in an offscreen test.
        first.mouseUp(with: NSEvent.mouseEvent(with: .leftMouseUp, location: .init(x: -100, y: -100), modifierFlags: [],
            timestamp: 1.1, windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!)
        let menu = first.menu!
        let existing = menu.items[0]
        NativeCore.available += (0..<24).map { "extra-\($0)" }
        wizard.tick()
        let anchor = first.superview!
        let originalSize = container.bounds.size
        let originalOrigin = wizard.view.frame.origin
        window.setContentSize(NSSize(width: 552, height: 650))
        wizard.view.setFrameOrigin(NSPoint(x: 0, y: 420))
        _ = first.scrollToVisible(first.bounds)
        first.performClick(nil)
        precondition(first.popupIsOpen)
        let menuView = container.subviews.compactMap { $0 as? NativeChoicePopup }.first!
        let optionList = flatten(menuView).compactMap { $0 as? NSScrollView }.first!
        func popupBounds() -> NSRect { menuView.convert(menuView.bounds, to: container) }
        func pickerBounds() -> NSRect { first.convert(first.bounds, to: container) }
        precondition(optionList.bounds.height == 180 && optionList.documentView!.bounds.height > 180)
        precondition(popupBounds().height == 194 && popupBounds().width == pickerBounds().width)
        precondition(abs(popupBounds().maxY - pickerBounds().minY) < 1, "With room below, the paired phones open below the picker")
        wizard.view.setFrameOrigin(.zero)
        precondition(abs(popupBounds().minY - pickerBounds().maxY) < 1, "With room only above, the popup flips above the picker")
        window.setContentSize(NSSize(width: 552, height: 180))
        precondition(popupBounds().height == 180 && popupBounds().minY == 0,
                     "A long menu in a short viewport covers the anchor and uses the available window height")
        window.setContentSize(originalSize)
        wizard.view.setFrameOrigin(originalOrigin)
        NativeCore.detail = "A background job updated"
        NativeCore.pairingError = "Couldn’t open device pairing. Try again."
        NativeCore.available = ["a", "c"]
        wizard.tick()
        precondition(picker() === first && first.superview === anchor && anchor.window === window &&
                     hasText(NativeCore.detail) && hasText(NativeCore.pairingError!),
                     "Background results must appear while the chooser is open")
        precondition(menu.items.compactMap { $0.representedObject as? String } == ["a", "c"]
                     && menu.items[0] === existing, "The open picker should show the latest devices")
        let callCount = NativeCore.calls.count
        wizard.goBack()
        click(button("Connect iPhone"))
        precondition(NativeCore.calls.count == callCount)
        let choice = optionList.documentView!.subviews.compactMap { $0 as? NSButton }[1]
        precondition(choice.toolTip == "Fixture iPhone" && choice.isEnabled)
        let center = choice.convert(NSPoint(x: choice.bounds.midX, y: choice.bounds.midY), to: nil)
        func chooseEvent(_ kind: NSEvent.EventType, _ time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: kind, location: center, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        choice.mouseDown(with: chooseEvent(.leftMouseDown, 10))
        NativeCore.available.append("d")
        wizard.tick()
        choice.mouseUp(with: chooseEvent(.leftMouseUp, 10.1))
        precondition(!first.popupIsOpen && NativeCore.selected == "c",
                     "An unchanged row pressed before discovery refresh must select its phone on release")
        RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        precondition(hasText(NativeCore.detail) && hasText("Fixture pairing help") && picker() === first)
        picker().selectItem(at: 1)
        click(picker())
        precondition(NativeCore.selected == "c")
        first.performClick(nil)
        NativeCore.choicesEnabled = false
        wizard.tick()
        RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        precondition(!first.popupIsOpen && !picker().isEnabled)
        picker().performClick(nil)
        precondition(!picker().popupIsOpen, "A busy wizard cannot reopen the choice menu")
        NativeCore.choicesEnabled = true
        wizard.tick()
        wizard.focused()
        precondition(NativeCore.calls.last?.0 == "focus")

        wizard.view.setFrameSize(NSSize(width: 500, height: 125))
        wizard.view.layoutSubtreeIfNeeded()
        let scroll = controls().compactMap { $0 as? NSScrollView }.first!
        let clip = scroll.contentView
        clip.scroll(to: NSPoint(x: 0, y: 15))
        let priorOffset = clip.bounds.origin.y
        precondition(priorOffset > 0 && wizard.preferredContentSize.width == 500)
        let connectPress = button("Connect iPhone")
        let point = connectPress.convert(NSPoint(x: connectPress.bounds.midX, y: connectPress.bounds.midY), to: nil)
        func event(_ type: NSEvent.EventType, time: TimeInterval) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: time,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
        }
        connectPress.mouseDown(with: event(.leftMouseDown, time: 1))
        NativeCore.detail = "Device status updated during click"
        wizard.tick()
        button("Connect iPhone").mouseUp(with: event(.leftMouseUp, time: 1.2))
        precondition(hasText("Set up automation") && !button("Back to Settings").isEnabled)
        let selectionCount = NativeCore.calls.count
        first.selectItem(at: 0)
        click(first)
        precondition(NativeCore.calls.count == selectionCount, "A picker from a previous page cannot change the refreshed form")
        precondition(!accessibleCell(button("Pair another iPhone")).isAccessibilityExpanded() && clip.bounds.origin.y == 0)
        let busyCount = NativeCore.calls.count
        wizard.goBack()
        precondition(NativeCore.calls.count == busyCount)
        NativeCore.backEnabled = true
        wizard.tick()
        precondition(button("Back to Settings").keyEquivalent == "\u{1B}")
        wizard.goBack()
        precondition(closed == 1)
        wizard.open(pageHint: "details")
        precondition(NativeCore.page == "details" && NativeCore.calls.last?.1 == "details")
        wizard.leave()
        precondition(closed == 2 && wizard.pendingExit)
        NativeCore.cleanup = false
        wizard.tick()
        precondition(!wizard.pendingExit && closed == 2 && !window.isVisible)
        let reopened = NativePhoneWizard(navigation: navigation)
        wizard.view.removeFromSuperview()
        container.addSubview(reopened.view)
        reopened.view.setFrameSize(NSSize(width: 500, height: 125))
        reopened.view.layoutSubtreeIfNeeded()
        NativeCore.selected = "missing"
        reopened.open(pageHint: "phones")
        reopened.view.layoutSubtreeIfNeeded()
        let rebuilt = flatten(reopened.view)
        let reopenedScroll = rebuilt.compactMap { $0 as? NSScrollView }.first!
        precondition(reopenedScroll.contentView.bounds.origin.y == priorOffset)
        precondition(accessibleCell(rebuilt.compactMap { $0 as? NSButton }.first { $0.title == "Pair another iPhone" }!).isAccessibilityExpanded())
        let unselected = rebuilt.compactMap { $0 as? NSPopUpButton }.first!
        let options = unselected.menu!
        options.update()
        precondition(unselected.cell?.title == "Choose iPhone…" && unselected.selectedItem == nil)
        precondition(accessibleCell(unselected).accessibilityValue() as? String == "Choose iPhone…",
                     "VoiceOver announces the picker caption when no device has been selected")
        precondition(options.items.count == NativeCore.available.count && options.items.allSatisfy { $0.isEnabled && $0.representedObject != nil },
                     "The placeholder is only a caption. The menu must offer exactly the available devices or accounts.")
        options.performActionForItem(at: 0)
        precondition(NativeCore.selected == NativeCore.available[0])
        NativeCore.noPhones = true
        reopened.tick()
        let actions = flatten(reopened.view).compactMap { $0 as? NSButton }
        let fields = flatten(reopened.view).compactMap { $0 as? NSTextField }
        let note = fields.first { $0.stringValue == NativeCore.pairingInstruction }!
        let stepLabel = fields.first { $0.stringValue == "Device Hub" }!
        let pair = actions.first { $0.title == "Open device pairing…" }!
        let link = actions.first { $0.title == "Get Xcode" }!
        let refresh = actions.first { $0.title == "Refresh iPhones" }!
        let connect = actions.first { $0.title == "Connect iPhone" }!
        let emptyCards = flatten(reopened.view).compactMap { $0 as? NSBox }
        precondition(emptyCards.count == 2 && !actions.contains { $0.title == "Pair another iPhone" } &&
                     fields.contains { $0.stringValue == "PAIR YOUR IPHONE" })
        let guide = emptyCards.first { pair.isDescendant(of: $0) }!
        precondition(note.isDescendant(of: guide) && link.isDescendant(of: guide) && !connect.isDescendant(of: guide))
        precondition(!connect.isEnabled && connect.toolTip == nil,
                     "The connection action's hover hint applies only when a device can be connected")
        func rect(_ control: NSView) -> NSRect { control.convert(control.bounds, to: reopened.view) }
        for width in [552, 340, 230, 552] {
            reopened.view.setFrameSize(NSSize(width: width, height: 200))
            reopened.view.layoutSubtreeIfNeeded()
            let wrapped = note.cell!.cellSize(forBounds: NSRect(x: 0, y: 0, width: note.bounds.width, height: 10000))
            precondition(note.bounds.height >= wrapped.height, "The last lines of pairing instructions must remain readable")
            precondition(rect(refresh).minY > rect(guide).maxY && rect(connect).minY > rect(guide).maxY,
                         "Connection actions must precede the pairing guide")
            if width == 230 {
                precondition(rect(note).maxY <= rect(stepLabel).minY && abs(rect(note).minX - rect(stepLabel).minX) <= 1,
                             "Narrow pairing instructions must wrap below the step title")
            } else {
                precondition(rect(stepLabel).maxX < rect(note).minX)
            }
            for control in [pair, link, refresh, connect] {
                precondition(rect(control).minX >= 10 && rect(control).maxX <= CGFloat(width) - 10, "Action clipped at width \(width): \(control.title)")
            }
            if width >= 340 {
                precondition(rect(refresh).midY == rect(connect).midY && rect(refresh).maxX < rect(connect).minX)
                precondition(abs(rect(pair).minX - rect(refresh).minX) <= 1 && rect(connect).maxX > CGFloat(width - 32))
            }
        }
        NativeCore.noPhones = false
        NativeCore.instructions = true
        reopened.tick()
        for width in [552, 300, 230, 552] {
            reopened.view.setFrameSize(NSSize(width: width, height: 200))
            reopened.view.layoutSubtreeIfNeeded()
            let all = flatten(reopened.view)
            let fields = all.compactMap { $0 as? NSTextField }
            let name = fields.first { $0.stringValue == NativeCore.deviceName }!
            let refresh = all.compactMap { $0 as? NSButton }.first { $0.title == "Refresh" }
            let connect = all.compactMap { $0 as? NSButton }.first { $0.title == "Connect iPhone…" }
            guard let refresh, let connect else { preconditionFailure("The shared iPhone must offer both device actions") }
            precondition(name.toolTip == NativeCore.deviceName && rect(name).maxX <= CGFloat(width - 17))
            if width == 552 {
                precondition(rect(name).maxX <= rect(refresh).minX && rect(refresh).maxX < rect(connect).minX)
                precondition(abs(rect(name).midY - rect(connect).midY) < rect(connect).height)
                precondition(rect(connect).maxX > CGFloat(width - 32))
            }
            let back = all.compactMap { $0 as? NSButton }.first { $0.title == "Back to Settings" }!
            precondition(window.makeFirstResponder(back))
            let tab = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                windowNumber: window.windowNumber, context: nil, characters: "\t", charactersIgnoringModifiers: "\t",
                isARepeat: false, keyCode: 48)!
            for next in [connect, refresh] {
                precondition(NativeNavigationControl.handleKey(tab, in: window) && window.firstResponder === next,
                             "Tab after Back visits Connect iPhone, then Refresh, including after reflow")
            }
            precondition(rect(connect).maxX <= CGFloat(width - 19))
            let signing = all.compactMap { $0 as? NSPopUpButton }.first!
            precondition(accessibleCell(signing).accessibilityLabel() == "Signing account")
            precondition(accessibleCell(signing).accessibilityValue() as? String == "Long account name" &&
                         signing.selectedItem?.title == NativeCore.signingName)
            precondition(!fields.contains { $0.stringValue == "Signing account" } && signing.bounds.width >= CGFloat(width - 48))
            if width == 230 {
                let picker = signing as! NativeChoiceButton
                picker.performClick(nil)
                let popup = picker.popupHost!.subviews.compactMap { $0 as? NativeChoicePopup }.first!
                let row = flatten(popup).compactMap { $0 as? NSButton }.first { $0.title == NativeCore.signingName }!
                precondition(row.bounds.height > 28 && row.toolTip == nil, "The full signing team name wraps in the menu")
                picker.closePopup()
            }
            let title = fields.first { $0.stringValue == "Before sign-in" }!
            let step = fields.first { $0.stringValue.hasPrefix("Unlock your iPhone") }!
            precondition(title.isSelectable && step.isSelectable && rect(title).maxX < rect(step).minX)
            let wrapped = step.cell!.cellSize(forBounds: NSRect(x: 0, y: 0, width: step.bounds.width, height: 10000))
            precondition(step.bounds.height >= wrapped.height && rect(step).maxX <= CGFloat(width - 17))
            let footer = fields.first { $0.stringValue == "Footer" }!
            precondition(footer.textColor == NativeTheme.muted && footer.font == NativeTheme.font(12.5) && all.compactMap { $0 as? NSBox }.count == 2)
        }
        NativeCore.preparing = true
        reopened.tick()
        for width in [552, 220, 552] {
            reopened.view.setFrameSize(NSSize(width: width, height: 220))
            reopened.view.layoutSubtreeIfNeeded()
            let contents = flatten(reopened.view)
            let card = contents.compactMap { $0 as? NSBox }.first!
            let labels = contents.compactMap { $0 as? NSTextField }
            let heading = labels.first { $0.stringValue == "PREPARE AUTOMATION" }!
            let status = labels.first { $0.stringValue == "Preparing the iPhone helper…" }!
            let cancel = contents.compactMap { $0 as? NSButton }.first { $0.title == "Cancel" }!
            precondition(rect(heading).minY >= rect(card).maxY && !heading.isDescendant(of: card),
                         "The section heading belongs above its card")
            if width == 552 {
                precondition(abs(rect(cancel).midY - rect(status).midY) < 2 && rect(cancel).minX >= rect(status).maxX,
                             "Cancel must sit beside the active preparation step when it fits")
            } else {
                precondition(rect(cancel).maxY <= rect(status).minY && rect(cancel).minX >= rect(card).minX,
                             "Cancel must wrap below the progress message at a narrow width")
            }
        }
        NativeCore.preparing = false
        reopened.tick()
        // The panel keeps this wizard active while it displays the macOS permission page.
        let activeControls = flatten(reopened.view)
        let savedPicker = activeControls.compactMap { $0 as? NSPopUpButton }.first!
        let savedBack = activeControls.compactMap { $0 as? NSButton }.first { $0.title == "Back to Settings" }!
        let savedAction = activeControls.compactMap { $0 as? NSButton }.first { $0.title == "Refresh" }!
        reopened.view.removeFromSuperview()
        let callsBeforeDetach = NativeCore.calls.count
        _ = savedBack.accessibilityPerformPress()
        _ = savedAction.accessibilityPerformPress()
        savedPicker.selectItem(at: 0)
        click(savedPicker)
        precondition(NativeCore.calls.count == callsBeforeDetach, "A detached wizard must ignore queued button and picker input")
        container.addSubview(reopened.view)
        click(savedPicker)
        precondition(NativeCore.calls.count == callsBeforeDetach + 1 && NativeCore.calls.last?.0 == "pick")
        NativeCore.instructions = false
        for flags: NSEvent.ModifierFlags in [.command, .control, .shift, .option, [.option, .shift], []] {
            reopened.open(pageHint: "phones")
            let before = NativeCore.calls.count
            let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
                timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: "\u{1b}",
                charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53)!
            _ = reopened.view.performKeyEquivalent(with: escape)
            let shouldGoBack = flags.intersection([.command, .control]).isEmpty
            precondition(NativeCore.calls.count == before + (shouldGoBack ? 1 : 0),
                         "Unexpected Back response to Escape with \(flags)")
        }
        print("Offscreen wizard passed layout, disclosure, picker refresh, selection, focus, busy Back and pending exit")
    }
}

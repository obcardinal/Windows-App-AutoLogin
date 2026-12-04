import AppKit

enum NativeZoom {
    static let didChange = Notification.Name("AutoLoginInterfaceZoomChanged")
    private(set) static var factor: CGFloat = 1

    static func handle(_ event: NSEvent) -> Bool {
        let next: CGFloat
        switch event.nativeCommandKey {
        case UInt8(ascii: "+"): next = factor + 0.1
        case UInt8(ascii: "-"): next = factor - 0.1
        case UInt8(ascii: "0"): next = 1
        default: return false
        }
        let bounded = min(5, max(0.2, (next * 10).rounded() / 10))
        if bounded != factor {
            factor = bounded
            NotificationCenter.default.post(name: didChange, object: nil)
        }
        return true
    }
}

// A modal's click-and-drag background owns every gap between its buttons.
protocol NativeExactClickRegion: AnyObject {}

class NativeClickSurface: NSView {
    var hitContent: NSView { self }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let direct = super.hitTest(point) else { return nil }
        if direct is NSControl || direct is NSTextView || (direct is NativeClickSurface && direct !== self) { return direct }
        var ancestor: NSView? = direct
        while let view = ancestor {
            if view is NativeChoicePopup { return direct }
            ancestor = view.superview
        }
        let content = hitContent
        let local = content.convert(point, from: superview)
        guard content.bounds.contains(local) else { return direct }

        // egui picks the nearest interactive rectangle in logical points. Keep
        // AppKit's direct hits and never route across a scroll clip or modal.
        let scroll = direct as? NSScrollView ?? direct.enclosingScrollView
        var nearest: NSView = direct
        var limit = NativePointerClick.radiusSquared
        func visit(_ view: NSView) {
            guard !view.isHidden, !view.coveredByNativeModal else { return }
            if view is NativeExactClickRegion || (view is NativeClickSurface && view !== self) { return }
            let frame = view.convert(view.bounds.intersection(view.visibleRect), to: content)
            let frameDistance = frame.distanceSquared(to: local)
            guard !frame.isEmpty, frameDistance <= limit else { return }
            if let area = view as? NSScrollView, area !== scroll,
               scroll?.isDescendant(of: area) != true { return }
            if view is NSClipView && !frame.contains(local) { return }
            if let control = view as? NSControl {
                guard control.isEnabled, control.enclosingScrollView === scroll else { return }
                let point = control.convert(local, from: content)
                let distance: CGFloat
                if let navigation = control as? NativeNavigationControl {
                    guard let segment = navigation.nearbySegment(at: point) else { return }
                    distance = segment.distance
                } else if control is NativeClickButton || control is NativeSwitch || control is NativeChoiceButton {
                    distance = frameDistance
                } else if let field = control as? NSTextField,
                          field.isEditable || (field.isSelectable && !field.stringValue.isEmpty) {
                    // A closer text field keeps this gap available for selection.
                    nearest = direct
                    limit = frameDistance
                    return
                } else { return }
                if distance <= limit {
                    nearest = control
                    limit = distance
                }
                return
            }
            for child in view.subviews { visit(child) }
        }
        visit(content)
        return nearest
    }

}

// The window and its title bar use native points. Only the content's local
// coordinates change scale, so AppKit keeps hit testing and text editing aligned.
final class NativeZoomHost: NativeClickSurface {
    let content: NSView
    override var hitContent: NSView { content }

    init(content: NSView) {
        self.content = content
        super.init(frame: .zero)
        addSubview(content)
    }
    required init?(coder: NSCoder) { fatalError("Use init(content:)") }

    override func layout() {
        super.layout()
        let size = NSSize(width: bounds.width / NativeZoom.factor, height: bounds.height / NativeZoom.factor)
        if content.frame != bounds { content.frame = bounds }
        if content.bounds.size != size { content.setBoundsSize(size) }
    }
}

// A Rust ScrollArea accepts a drag on its background or a click-only button.
// Text selection, editable fields and the scrollbar own their own drags.
final class NativeScrollDrag {
    private weak var scroll: NSScrollView?
    private weak var origin: NSView?
    private var samples: [(time: TimeInterval, position: CGFloat)] = []
    private var coast: Timer?
    private var button: Int?
    private var remainder: CGFloat = 0
    deinit { coast?.invalidate() }

    func track(_ event: NSEvent, in window: NSWindow) {
        switch event.type {
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            stop()
            guard let root = window.contentView,
                  let hit = root.hitTest(root.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow)
            else { return }
            var ancestor: NSView? = hit
            while let view = ancestor {
                if view is NSScroller || view is NSTextView { return }
                if let field = view as? NSTextField, field.isEditable || field.isSelectable { return }
                if let area = view as? NSScrollView {
                    let clip = area.contentView
                    guard let document = area.documentView, document.bounds.height > area.documentVisibleRect.height,
                          clip.bounds.contains(clip.convert(event.locationInWindow, from: nil)) else { return }
                    scroll = area
                    origin = hit
                    button = event.buttonNumber
                    samples = [(event.timestamp, position(of: event, in: area))]
                    return
                }
                ancestor = view.superview
            }
        case .leftMouseDragged, .rightMouseDragged, .otherMouseDragged:
            guard button == event.buttonNumber, let scroll, let last = samples.last else { return }
            let point = position(of: event, in: scroll)
            move(by: point - last.position, in: scroll)
            record(event.timestamp, point)
        case .leftMouseUp, .rightMouseUp, .otherMouseUp:
            guard button == event.buttonNumber, let scroll else { return }
            button = nil
            record(event.timestamp, position(of: event, in: scroll))
            if samples.count >= 3, let first = samples.first, let last = samples.last,
               last.time - first.time > 0.01 {
                startCoasting(velocity: (last.position - first.position) / (last.time - first.time), in: scroll)
            }
            samples.removeAll(keepingCapacity: true)
        case .scrollWheel: stop()
        case .keyDown where event.keyCode == 53: stop()
        default: break
        }
    }

    private func position(of event: NSEvent, in scroll: NSScrollView) -> CGFloat {
        let y = scroll.convert(event.locationInWindow, from: nil).y
        return scroll.isFlipped == scroll.contentView.isFlipped ? -y : y
    }

    private func record(_ time: TimeInterval, _ point: CGFloat) {
        samples.removeAll { time - $0.time > 0.1 }
        samples.append((time, point))
    }

    @discardableResult private func move(by delta: CGFloat, in scroll: NSScrollView) -> Bool {
        guard let origin, origin.isDescendant(of: scroll), !origin.isHiddenOrHasHiddenAncestor,
              scroll.window != nil else { return false }
        let clip = scroll.contentView
        let old = clip.bounds.minY
        let limits = clip.documentRect
        let target = min(max(limits.minY, old + delta + remainder), max(limits.minY, limits.maxY - clip.bounds.height))
        let next = clip.constrainBoundsRect(clip.bounds.offsetBy(dx: 0, dy: target - old)).origin
        clip.scroll(to: next)
        scroll.reflectScrolledClipView(clip)
        // AppKit can align the origin to a backing pixel. Carry that fraction
        // into the next event so a slow drag also works on a 1× display.
        remainder = target - clip.bounds.minY
        return target != old
    }

    private func startCoasting(velocity: CGFloat, in scroll: NSScrollView) {
        // Match egui's kinetic scroll speed cutoff and friction, in logical points.
        guard abs(velocity) >= 20 else { return }
        var speed = velocity
        var last = ProcessInfo.processInfo.systemUptime
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self, weak scroll] timer in
            let now = ProcessInfo.processInfo.systemUptime
            let elapsed = min(0.1, now - last)
            last = now
            let friction = 1000 * elapsed
            guard let self, let scroll, scroll.window?.isVisible == true,
                  abs(speed) >= 20, abs(speed) > friction else { timer.invalidate(); return }
            speed += speed > 0 ? -friction : friction
            if !self.move(by: speed * elapsed, in: scroll) { timer.invalidate() }
        }
        coast = timer
        RunLoop.main.add(timer, forMode: .common)
    }

    private func stop() {
        coast?.invalidate()
        coast = nil
        scroll = nil
        origin = nil
        button = nil
        remainder = 0
        samples.removeAll(keepingCapacity: true)
    }
}

// egui releases keyboard focus on a completed click outside the focused
// widget. AppKit push buttons can leave the previous responder active.
final class NativeClickFocus {
    private var click = NativePointerClick()
    private weak var previous: NSResponder?
    private var button = -1

    func track(_ event: NSEvent, in window: NSWindow) {
        guard let content = window.contentView else { return }
        let root = (content as? NativeZoomHost)?.content ?? content
        switch event.type {
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            previous = window.firstResponder
            button = event.buttonNumber
            click.begin(event, in: root)
        case .leftMouseDragged, .rightMouseDragged, .otherMouseDragged:
            if event.buttonNumber == button { _ = click.track(event, in: root) }
        case .leftMouseUp, .rightMouseUp, .otherMouseUp:
            guard event.buttonNumber == button else { return }
            defer { previous = nil; button = -1 }
            guard click.finish(event, in: root), let previous, previous === window.firstResponder else { return }
            let control = previous as? NSControl ?? (previous as? NSTextView)?.delegate as? NSTextField
            guard let control, control.window === window else { return }
            let point = content.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow
            let hit = content.hitTest(point)
            if hit === control || hit?.isDescendant(of: control) == true { return }
            if let editor = hit as? NSTextView, editor === previous || editor.delegate === control { return }
            window.makeFirstResponder(nil)
        default:
            break
        }
    }
}

extension NSWindow {
    func activateFocusedButton(with event: NSEvent) -> Bool {
        guard event.activatesFocusedControl, let button = firstResponder as? NSButton, let contentView,
              button.isDescendant(of: contentView) else { return false }
        if button.isEnabled, !button.isHiddenOrHasHiddenAncestor {
            button.performClick(nil)
        }
        return true
    }
}

final class NativePasswordField: WAALPasswordField {
    override var alignmentRectInsets: NSEdgeInsets { .init() }

    override func textDidChange(_ notification: Notification) {
        waal_normalize_password_field(self)
        super.textDidChange(notification)
    }

    override func becomeFirstResponder() -> Bool {
        let focused = super.becomeFirstResponder()
        if let editor = currentEditor() as? NSTextView {
            editor.allowsUndo = false
            editor.isAutomaticTextReplacementEnabled = false
            editor.isAutomaticSpellingCorrectionEnabled = false
            editor.isContinuousSpellCheckingEnabled = false
            editor.isAutomaticQuoteSubstitutionEnabled = false
            editor.isAutomaticDashSubstitutionEnabled = false
            editor.smartInsertDeleteEnabled = false
        }
        return focused
    }
}

private final class SecretBytes: @unchecked Sendable {
    var bytes: UnsafeMutablePointer<UInt8>?
    var count = 0
    init(field: NSSecureTextField?) throws {
        guard let field else { return }
        bytes = waal_copy_native_password(field, &count)
        if count > 0 && bytes == nil { throw NativeFailure("Could not read the password field.") }
        field.currentEditor()?.string = ""
        field.stringValue = ""
    }
    func erase() { waal_clear_native_password(bytes, count); bytes = nil; count = 0 }
    deinit { erase() }
}

struct NativeFailure: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

// Swift owns presentation. Only the authenticated Rust UI process performs
// operations and handles its exclusively held settings session.
enum NativeCore {
    static var didLoadConfig: (([String: Any]) -> Void)?
    static var shortcutsChanged: () -> Void = {}
    static var flushAccountToggles: () -> Void = {}
    static var sealAccountToggles: () -> Void = {}
    static var flushSettings: () -> Void = {}
    static var openIPhoneSetup: (String) -> Void = { _ in }
    private static let configWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.configuration", qos: .userInitiated)
    private static let desktopWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.desktop-launch", qos: .userInitiated)
    // A slow account or device operation must not delay a user-requested Stop.
    private static let monitorWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.monitor-control", qos: .userInitiated)
    private static let statusWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.status", qos: .userInitiated)
    // A status refresh may promote a pending Telegram link in Keychain. Keep
    // every Telegram request in order, independently of account and settings saves.
    private static let telegramWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.telegram", qos: .userInitiated)
    private static let systemWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.system-actions", qos: .userInitiated,
                                                   attributes: .concurrent)
    private static let remotePCWorker = DispatchQueue(label: "com.obcardinal.AutoLogin.remote-pc", qos: .userInitiated)
    private static var drainCompletion: (() -> Void)?
    private static var drainReady: () -> Bool = { true }
    private struct ConfigWrite {
        let isAccountTransaction: Bool
        let applied = DispatchSemaphore(value: 0)
    }
    // The main thread reserves each write and releases it after receiving its reply.
    private static var configWrites: [ConfigWrite] = []
    static var pendingConfigWrites: Int { configWrites.count }
    static var activeAccountTransaction: Bool { configWrites.first?.isAccountTransaction == true }
    static var hasAccountTransactions: Bool { configWrites.contains(where: \.isAccountTransaction) }
    private static var confirmingRecovery = false
    private static var telegramReadStarted: DispatchTime?
    private static var telegramDeadlines: [UUID: DispatchTime] = [:]
    private static var deadlineWake: DispatchWorkItem?
    private(set) static var pending = 0
    private(set) static var configGeneration: UInt64 = 0
    private(set) static var closing = false

    static func drain(when ready: @escaping () -> Bool = { true }, _ completion: @escaping () -> Void) {
        flushAccountToggles()
        flushSettings()
        closing = true
        drainCompletion = completion
        drainReady = ready
        resumeDrain()
    }

    static func cancelDrain() {
        drainCompletion = nil
        drainReady = { true }
        deadlineWake?.cancel()
        deadlineWake = nil
        closing = false
    }

    static func resumeDrain() {
        deadlineWake?.cancel()
        deadlineWake = nil
        guard pendingConfigWrites == 0, !confirmingRecovery, let completion = drainCompletion else { return }
        if let deadline = telegramDeadlines.values.max(), deadline > .now() {
            let work = DispatchWorkItem { resumeDrain() }
            deadlineWake = work
            DispatchQueue.main.asyncAfter(deadline: deadline, execute: work)
            return
        }
        guard drainReady() else { return }
        drainCompletion = nil
        drainReady = { true }
        completion()
    }

    // A committed account/settings write can leave password storage paused
    // before its recovery marker and supervisor acknowledgement are confirmed.
    // Keep retrying that one signal across Close while other queues stay live.
    private static func confirmRecovery(retryAfter delay: TimeInterval) {
        request(["op": "settings.confirmRecovery"]) { result in
            if case .success = result {
                confirmingRecovery = false
            } else {
                DispatchQueue.main.asyncAfter(deadline: .now() + delay) { confirmRecovery(retryAfter: delay) }
            }
        }
    }

    // The Rust phone forms handle input on the UI thread and start their own
    // workers for discovery, pairing and setup. A step only returns view state.
    static func phoneWizard(_ action: String, value: String? = nil) throws -> [String: Any] {
        precondition(Thread.isMainThread)
        var command = ["op": "phoneWizard." + action]
        command["value"] = value
        return try invoke(JSONSerialization.data(withJSONObject: command))
    }

    static func showAbout() throws {
        precondition(Thread.isMainThread)
        _ = try invoke(JSONSerialization.data(withJSONObject: ["op": "about"]))
    }

    private static func invoke(_ json: Data, secret: SecretBytes? = nil) throws -> [String: Any] {
        let raw = json.withUnsafeBytes {
            waal_native_request($0.bindMemory(to: UInt8.self).baseAddress, json.count, secret?.bytes, secret?.count ?? 0)
        }
        secret?.erase()
        guard let raw else { throw NativeFailure("AutoLogin could not complete the request.") }
        defer { waal_native_free(raw) }
        let bytes = Data(bytes: raw, count: strlen(raw))
        guard let reply = try JSONSerialization.jsonObject(with: bytes) as? [String: Any] else {
            throw NativeFailure("Invalid response from AutoLogin.")
        }
        if let message = reply["error"] as? String { throw NativeFailure(message) }
        return reply
    }

    private static func desktopError(_ message: UnsafeMutablePointer<CChar>) -> NativeFailure {
        defer { waal_native_free(message) }
        return NativeFailure(String(cString: message))
    }

    static func openDesktop(_ command: [String: Any], onPrepared: () -> Void = {},
                            completion: @escaping (Result<[String: Any], Error>) -> Void) {
        precondition(Thread.isMainThread)
        let json: Data
        do { json = try JSONSerialization.data(withJSONObject: command, options: .withoutEscapingSlashes) }
        catch { completion(.failure(error)); return }
        var plan: OpaquePointer?
        var needsEditor = false
        let error = json.withUnsafeBytes {
            waal_prepare_desktop($0.bindMemory(to: UInt8.self).baseAddress, json.count, &plan, &needsEditor)
        }
        if let error { completion(.failure(desktopError(error))); return }
        guard let plan else {
            completion(.success(needsEditor ? ["edit": true] : ["skipped": true]))
            return
        }
        onPrepared()
        desktopWorker.async(execute: DispatchWorkItem {
            let result: Result<[String: Any], Error>
            if let error = waal_open_prepared_desktop(plan) { result = .failure(desktopError(error)) }
            else { result = .success(["edit": false]) }
            DispatchQueue.main.async { completion(result); shortcutsChanged() }
        })
    }

    @discardableResult
    static func request(_ command: [String: Any], password: NSSecureTextField? = nil,
                        completion: @escaping (Result<[String: Any], Error>) -> Void) -> Bool {
        precondition(Thread.isMainThread)
        let op = command["op"] as? String ?? ""
        // Preference edits are accepted in Settings before Close. Their final
        // values can only be saved after earlier account mutations acknowledge.
        let availableWhileClosing: Bool
        switch op {
        case "settings.set", "settings.confirmRecovery", "monitor", "status": availableWhileClosing = true
        case "accessibility.request", "accessibility.settings", "updates": availableWhileClosing = true
        case "settings.phone": availableWhileClosing = true
        #if WAAL_DIAGNOSTICS
        // Report reads can finish independently of the configuration writes holding Close open.
        case "diagnostics.run", "diagnostics.status": availableWhileClosing = true
        #endif
        default: availableWhileClosing = false
        }
        guard !closing || availableWhileClosing else {
            completion(.failure(NativeFailure("Window is closing.")))
            return false
        }
        if ["accounts.save", "accounts.delete", "settings.set"].contains(op) {
            sealAccountToggles()
        }
        do {
            let json = try JSONSerialization.data(withJSONObject: command, options: .withoutEscapingSlashes)
            let secret = try SecretBytes(field: password)
            // Match the Rust window's close policy: drain every accepted write,
            // even when it is still queued. UI lookups and system dialogs can finish independently.
            let isAccountTransaction = op == "accounts.save" || op == "accounts.delete"
            let writesConfig = isAccountTransaction || op == "accounts.setEnabled" || op == "settings.set"
            let queue: DispatchQueue
            switch op {
            case _ where writesConfig, "accounts.list", "settings.read", "settings.mcpClients": queue = configWorker
            case "monitor": queue = monitorWorker
            case "status": queue = statusWorker
            case "accounts.remotePC": queue = remotePCWorker
            case let telegram where telegram.hasPrefix("settings.telegram."): queue = telegramWorker
            default: queue = systemWorker
            }
            let ordersConfig = queue === configWorker || queue === monitorWorker
            let predecessor = isAccountTransaction ? configWrites.last : nil
            let write = writesConfig ? ConfigWrite(isAccountTransaction: isAccountTransaction) : nil
            if let write {
                configGeneration &+= 1
                configWrites.append(write)
            }
            let telegramRead = op == "settings.telegram.check" || op == "settings.telegram.refresh"
            let telegramMutation = ["settings.telegram.begin", "settings.telegram.cancel", "settings.telegram.unlink"].contains(op)
            let telegramID = telegramMutation ? UUID() : nil
            let wait = DispatchTimeInterval.milliseconds(telegramMutation ? Int(waal_telegram_mutation_timeout_ms()) : 0)
            if telegramRead { telegramReadStarted = .now() }
            if let id = telegramID { telegramDeadlines[id] = (telegramReadStarted ?? .now()) + wait }
            if ordersConfig { pending += 1 }
            queue.async {
                // A queued Save/Delete reserves shortcuts when the UI consumes
                // its predecessor's reply, before this transaction can touch storage.
                predecessor?.applied.wait()
                if let id = telegramID {
                    // The egui worker grants the cancellation its own deadline
                    // once a status check finishes and queued cancellation starts.
                    let started = DispatchTime.now()
                    DispatchQueue.main.async { telegramDeadlines[id] = started + wait; resumeDrain() }
                }
                let result = Result { try invoke(json, secret: secret) }
                let finish = DispatchWorkItem {
                    defer { write?.applied.signal() }
                    if ordersConfig { pending -= 1 }
                    if writesConfig { configWrites.removeFirst() }
                    if telegramRead { telegramReadStarted = nil }
                    if let id = telegramID { telegramDeadlines[id] = nil }
                    if case .success(let reply) = result {
                        if let delay = reply["retryRecoveryAfterSeconds"] as? Double, !confirmingRecovery {
                            confirmingRecovery = true
                            confirmRecovery(retryAfter: delay)
                        }
                        if let config = reply["config"] as? [String: Any] { didLoadConfig?(config) }
                    }
                    completion(result)
                    if writesConfig { flushSettings() }
                    shortcutsChanged()
                    resumeDrain()
                }
                if op == "accounts.devices" {
                    // A native popup can stay in AppKit's menu-tracking loop
                    // until the user picks a desktop or dismisses the menu.
                    RunLoop.main.perform(inModes: [.default, .eventTracking]) { finish.perform() }
                } else {
                    DispatchQueue.main.async(execute: finish)
                }
            }
            return true
        } catch { completion(.failure(error)); return false }
    }
}

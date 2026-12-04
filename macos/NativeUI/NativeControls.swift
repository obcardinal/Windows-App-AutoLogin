import AppKit

// Navigation and actions share the modal boundary used for VoiceOver. Reading
// AXHidden from ordinary AppKit views during AXPress can turn a successful
// action into kAXErrorAttributeUnsupported in the calling application.
extension NSView {
    private static let viewsBehindModal = NSHashTable<NSView>.weakObjects()
    var coveredByNativeModal: Bool {
        get { NSView.viewsBehindModal.contains(self) }
        set {
            if newValue { NSView.viewsBehindModal.add(self) } else { NSView.viewsBehindModal.remove(self) }
            setAccessibilityHidden(newValue)
        }
    }
}

// AppKit can expose either the control or its cell as the VoiceOver element.
extension NSControl {
    func setNativeAccessibilityLabel(_ value: String) {
        setAccessibilityLabel(value)
        cell?.setAccessibilityLabel(value)
    }

    func setNativeAccessibilityHelp(_ value: String?) {
        setAccessibilityHelp(value)
        cell?.setAccessibilityHelp(value)
    }
}

final class NativeVerticalScrollView: NSScrollView {
    private var wheel: OpaquePointer?
    private var smoothing: Timer?
    private var remainder: CGFloat = 0
    private var checkingLabelSelection = false

    override func reflectScrolledClipView(_ clip: NSClipView) {
        super.reflectScrolledClipView(clip)
        guard clip === contentView, !checkingLabelSelection, let responder = window?.firstResponder,
              responder is NativeLabelTextView || responder is NativeLabelDragSelection else { return }
        // A rebuild may detach and restore the document during layout. Test its
        // final clip once, at the same point egui resolves its visible labels.
        checkingLabelSelection = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.checkingLabelSelection = false
            NativeLabelSelection.clearClippedSelection(in: self)
        }
    }

    deinit { smoothing?.invalidate(); waal_wheel_free(wheel) }

    func resetWheel() {
        smoothing?.invalidate()
        smoothing = nil
        waal_wheel_free(wheel)
        wheel = nil
        remainder = 0
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        resetWheel()
    }

    override func scrollWheel(with event: NSEvent) {
        guard wheel != nil || contentView.documentRect.height > contentView.bounds.height else { return }
        if wheel == nil { wheel = waal_wheel_new() }
        let starts: NSEvent.Phase = [.mayBegin, .began]
        let ends: NSEvent.Phase = [.ended, .cancelled]
        // winit gives momentum start/end precedence over the touch phase.
        let momentum = event.momentumPhase
        let phase = momentum.intersection(starts.union(ends)).isEmpty ? event.phase : momentum
        let kind = !phase.intersection(starts).isEmpty ? WAALWheelStart :
            (!phase.intersection(ends).isEmpty ? WAALWheelEnd : WAALWheelMove)
        let flags = event.modifierFlags
        var modifiers: UInt8 = 0
        if flags.contains(.shift) { modifiers |= 1 }
        if flags.contains(.option) { modifiers |= 2 }
        if flags.contains(.control) { modifiers |= 4 }
        if flags.contains(.command) { modifiers |= 8 }
        let precise = event.hasPreciseScrollingDeltas
        let scale = precise ? NativeZoom.factor : 1
        step(phase: kind, precise: precise, x: event.scrollingDeltaX / scale,
             y: event.scrollingDeltaY / scale, modifiers: modifiers)
    }

    private func step(phase: Int, precise: Bool = false, x: CGFloat = 0, y: CGFloat = 0, modifiers: UInt8 = 0) {
        guard let wheel else { return }
        var needsFrame = false
        let dy = waal_wheel_step(wheel, ProcessInfo.processInfo.systemUptime, UInt8(phase), precise,
                                 Float(x), Float(y), modifiers, &needsFrame)
        if dy != 0 {
            let clip = contentView
            let limits = clip.documentRect
            let distance = CGFloat(dy) * (clip.isFlipped ? -1 : 1)
            let target = min(max(limits.minY, clip.bounds.minY + distance + remainder),
                             max(limits.minY, limits.maxY - clip.bounds.height))
            clip.scroll(to: clip.constrainBoundsRect(clip.bounds.offsetBy(dx: 0, dy: target - clip.bounds.minY)).origin)
            reflectScrolledClipView(clip)
            remainder = target - clip.bounds.minY
        }
        if needsFrame, smoothing == nil {
            let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
                guard let self, self.window?.isVisible == true, !self.isHiddenOrHasHiddenAncestor else {
                    self?.resetWheel()
                    timer.invalidate()
                    return
                }
                self.step(phase: WAALWheelTick)
            }
            smoothing = timer
            RunLoop.main.add(timer, forMode: .common)
        } else if !needsFrame {
            smoothing?.invalidate()
            smoothing = nil
        }
    }
}

extension NSRect {
    func distanceSquared(to point: NSPoint) -> CGFloat {
        let dx = max(0, minX - point.x, point.x - maxX)
        let dy = max(0, minY - point.y, point.y - maxY)
        return dx * dx + dy * dy
    }
}

// egui's click gesture uses logical points, including at non-default UI zoom.
// Once a drag leaves the tolerance, returning to the press location cannot click.
struct NativePointerClick {
    static let radiusSquared: CGFloat = 5 * 5
    private var start: (window: Int, point: NSPoint, time: TimeInterval)?

    mutating func begin(_ event: NSEvent, in view: NSView) {
        start = nil
        guard let window = view.window, !view.isHiddenOrHasHiddenAncestor else { return }
        let point = event.locationInWindow
        if !view.bounds.contains(view.convert(point, from: nil)) {
            // The window can route a press in the gap between controls.
            guard let root = window.contentView,
                  root.hitTest(root.superview?.convert(point, from: nil) ?? point) === view else { return }
        }
        start = (window.windowNumber, point, event.timestamp)
    }

    mutating func track(_ event: NSEvent, in view: NSView) -> Bool {
        guard let start, start.window == view.window?.windowNumber else { return false }
        let from = view.convert(start.point, from: nil)
        let to = view.convert(event.locationInWindow, from: nil)
        if event.timestamp - start.time > 0.8 || hypot(to.x - from.x, to.y - from.y) > 6 {
            self.start = nil
            return false
        }
        return !view.isHiddenOrHasHiddenAncestor
    }

    mutating func finish(_ event: NSEvent, in view: NSView) -> Bool {
        defer { start = nil }
        return track(event, in: view)
    }
}

extension NSEvent {
    // These key-downs arrive after system shortcuts and menu equivalents. egui
    // treats each delivered press, including repeat, as a focused primary click.
    var activatesFocusedControl: Bool {
        type == .keyDown && [36, 49, 76].contains(keyCode)
    }
}

final class NativeSwitch: NSControl {
    private var click = NativePointerClick()
    private var hovered = false { didSet { updateTrack() } }
    private let track = CALayer()
    private let thumb = CALayer()
    var state: NSControl.StateValue = .off {
        didSet {
            guard oldValue != state else { return }
            updateTrack(animate: window?.isVisible == true)
            NSAccessibility.post(element: self, notification: .valueChanged)
        }
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        focusRingType = .none
        track.bounds.size = NSSize(width: 32, height: 18)
        track.cornerRadius = 9
        thumb.bounds.size = NSSize(width: 14, height: 14)
        thumb.cornerRadius = 7
        thumb.backgroundColor = NSColor.white.cgColor
        layer?.addSublayer(track)
        track.addSublayer(thumb)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilitySubrole(.switch)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.inVisibleRect, .activeInKeyWindow,
            .mouseEnteredAndExited], owner: self, userInfo: nil))
        updateTrack()
    }
    required init?(coder: NSCoder) { fatalError("Use init(frame:)") }

    override var intrinsicContentSize: NSSize { NSSize(width: 40, height: 30) }
    override var alignmentRectInsets: NSEdgeInsets { NSEdgeInsetsZero }
    override var acceptsFirstResponder: Bool { isEnabled }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func accessibilityValue() -> Any? { NSNumber(value: state == .on) }
    override func isAccessibilityEnabled() -> Bool { isEnabled }

    override var isEnabled: Bool {
        didSet {
            updateTrack()
            window?.invalidateCursorRects(for: self)
        }
    }
    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        track.position = CGPoint(x: bounds.midX, y: bounds.midY)
        CATransaction.commit()
    }
    override func viewWillMove(toWindow next: NSWindow?) {
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            NotificationCenter.default.removeObserver(self, name: name, object: window)
            if let next { NotificationCenter.default.addObserver(self, selector: #selector(windowChanged), name: name, object: next) }
        }
        super.viewWillMove(toWindow: next)
    }
    @objc private func windowChanged() { updateTrack() }
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { updateTrack(focused: true) }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { updateTrack(focused: false) }
        return accepted
    }
    override func mouseEntered(with event: NSEvent) { hovered = true }
    override func mouseExited(with event: NSEvent) { hovered = false }

    // The Rust switch darkens the track for both mouse hover and keyboard focus.
    // Its thumb moves independently, including when a pending change is reversed.
    private func updateTrack(focused: Bool? = nil, animate: Bool = false) {
        let emphasized = isEnabled && window?.isKeyWindow == true && (hovered || (focused ?? (window?.firstResponder === self)))
        let rgb: (CGFloat, CGFloat, CGFloat)
        if state == .on { rgb = emphasized ? (44, 70, 163) : (54, 87, 198) }
        else { rgb = emphasized ? (128, 141, 159) : (158, 168, 185) }
        let destination = CGPoint(x: state == .on ? 23 : 9, y: 9)
        let start = thumb.presentation()?.position ?? thumb.position
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        track.backgroundColor = NSColor(srgbRed: rgb.0 / 255, green: rgb.1 / 255, blue: rgb.2 / 255, alpha: 1).cgColor
        track.opacity = isEnabled ? 1 : 0.5
        thumb.position = destination
        if animate && start != destination {
            let slide = CABasicAnimation(keyPath: "position")
            slide.fromValue = start
            slide.toValue = destination
            slide.duration = 0.1
            slide.timingFunction = CAMediaTimingFunction(controlPoints: 1/3, 1, 2/3, 1)
            thumb.add(slide, forKey: "position")
        }
        CATransaction.commit()
    }

    override func mouseDown(with event: NSEvent) {
        if isEnabled { click.begin(event, in: self) }
    }

    override func mouseDragged(with event: NSEvent) {
        _ = click.track(event, in: self)
    }

    override func mouseUp(with event: NSEvent) {
        if click.finish(event, in: self) { toggle() }
    }

    override func resetCursorRects() {
        super.resetCursorRects()
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }

    override func keyDown(with event: NSEvent) {
        guard event.activatesFocusedControl else {
            super.keyDown(with: event)
            return
        }
        toggle()
    }

    override func accessibilityPerformPress() -> Bool {
        toggle()
    }

    @discardableResult
    private func toggle() -> Bool {
        guard isEnabled, window != nil, !isHiddenOrHasHiddenAncestor else { return false }
        state = state == .on ? .off : .on
        sendAction(action, to: target)
        return true
    }
}

private final class NativeChoiceCell: NSPopUpButtonCell {
    override func accessibilityPerformPress() -> Bool {
        (controlView as? NativeChoiceButton)?.accessibilityPerformPress() ?? false
    }
    override func accessibilityPerformShowMenu() -> Bool {
        (controlView as? NativeChoiceButton)?.accessibilityPerformShowMenu() ?? false
    }
    override func isAccessibilityExpanded() -> Bool { (controlView as? NativeChoiceButton)?.popupIsOpen ?? false }
}

// Keep AppKit's choice model and accessibility value. Present its choices inside the same viewport as the picker.
class NativeChoiceButton: NSPopUpButton {
    override class var cellClass: AnyClass? { get { NativeChoiceCell.self } set {} }
    private var popupClick = NativePointerClick()
    private var popupClickButton: Int?
    private weak var pressedPopupChoice: NSView?
    private var click = NativePointerClick()
    private var hovered = false
    weak var popupHost: NSView?
    var wrapsPopupChoices = false
    var maximumListHeight: CGFloat?
    var popupToolbarTags: [Int] = []
    var popupWillOpen: (() -> Void)?
    var popupDidClose: (() -> Void)?
    private var popup: NativeChoicePopup?
    private static let openPickers = NSMapTable<NSWindow, NativeChoiceButton>.weakToWeakObjects()
    var popupIsOpen: Bool { popup != nil }
    var popupKeyboardControls: [NSControl] { popup?.keyboardControls ?? [] }
    private var tracking: NSTrackingArea?

    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override var intrinsicContentSize: NSSize { .init(width: super.intrinsicContentSize.width, height: 28) }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.inVisibleRect, .activeInKeyWindow, .mouseEnteredAndExited],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        tracking = area
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }

    override func performClick(_ sender: Any?) {
        if popupIsOpen { closePopup(); return }
        guard isEnabled, !isHiddenOrHasHiddenAncestor, let window, let host = popupHost ?? window.contentView else { return }
        Self.openPickers.object(forKey: window)?.closePopup()
        let panel = NativeChoicePopup(picker: self)
        popup = panel
        Self.openPickers.setObject(self, forKey: window)
        popupWillOpen?()
        guard popup === panel, self.window === window else { return }
        panel.attach(to: host)
        needsDisplay = true
        NSAccessibility.post(element: self, notification: .layoutChanged)
    }

    func reloadPopup() {
        if !isEnabled { closePopup() }
        else { popup?.reload() }
    }

    func closePopup() {
        guard let panel = popup else { return }
        popup = nil
        popupClickButton = nil
        pressedPopupChoice = nil
        if let window, Self.openPickers.object(forKey: window) === self {
            Self.openPickers.removeObject(forKey: window)
            if let focus = window.firstResponder as? NSView, focus.isDescendant(of: panel) {
                window.makeFirstResponder(self)
            }
        }
        panel.removeFromSuperview()
        needsDisplay = true
        popupDidClose?()
        NSAccessibility.post(element: self, notification: .layoutChanged)
    }

    override func viewWillMove(toWindow next: NSWindow?) {
        if next !== window { closePopup() }
        super.viewWillMove(toWindow: next)
    }

    override func accessibilityPerformPress() -> Bool {
        guard isEnabled, window != nil, !isHiddenOrHasHiddenAncestor else { return false }
        performClick(nil)
        return true
    }

    override func accessibilityPerformShowMenu() -> Bool {
        if popupIsOpen { return true }
        return accessibilityPerformPress()
    }

    override func isAccessibilityExpanded() -> Bool { popupIsOpen }

    static func handlePopupEvent(_ event: NSEvent, in window: NSWindow) -> Bool {
        guard let picker = openPickers.object(forKey: window), let popup = picker.popup else { return false }
        if event.type == .keyDown { return popup.handleKey(event) }
        guard let root = window.contentView else { return false }
        switch event.type {
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            picker.popupClickButton = event.buttonNumber
            picker.popupClick.begin(event, in: root)
            let point = event.locationInWindow
            let hit = root.hitTest(root.superview?.convert(point, from: nil) ?? point)
            picker.pressedPopupChoice = event.type == .leftMouseDown && popup.isChoice(at: hit) ? hit : nil
        case .leftMouseDragged, .rightMouseDragged, .otherMouseDragged:
            if picker.popupClickButton == event.buttonNumber { _ = picker.popupClick.track(event, in: root) }
        case .leftMouseUp, .rightMouseUp, .otherMouseUp:
            guard picker.popupClickButton == event.buttonNumber else { return false }
            picker.popupClickButton = nil
            defer { picker.pressedPopupChoice = nil }
            guard picker.popupClick.finish(event, in: root) else { return false }
            // A discovery result can move the menu above the anchor mid-click.
            // AppKit still delivers the release to the surviving pressed row.
            if event.type == .leftMouseUp, popup.isChoice(at: picker.pressedPopupChoice) { return false }
            let point = event.locationInWindow
            let hit = root.hitTest(root.superview?.convert(point, from: nil) ?? point)
            if event.type == .leftMouseUp && hit === picker { return false }
            let inside = popup.bounds.contains(popup.convert(point, from: nil))
            if !inside || (picker.popupToolbarTags.isEmpty && !(event.type == .leftMouseUp && popup.isChoice(at: hit))) {
                picker.closePopup()
            }
        default: break
        }
        return false
    }

    override func draw(_ dirtyRect: NSRect) {
        let active = popupIsOpen || (window?.isKeyWindow == true && window?.firstResponder === self)
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)
        let path = NSBezierPath(roundedRect: rect, xRadius: 7, yRadius: 7)
        (isEnabled && (active || hovered) ? NativeTheme.surface : .white).setFill()
        path.fill()
        (active && isEnabled ? NativeTheme.accent : NativeTheme.stroke).setStroke()
        path.stroke()
        let ink = NativeTheme.text.withAlphaComponent(isEnabled ? 1 : 0.5)
        let area = bounds.insetBy(dx: 12, dy: 0)
        let caret = NSRect(x: area.maxX - 14, y: area.midY - 7, width: 14, height: 14)
        NativeTheme.drawIcon(NativeTheme.icon("caret-down", size: 14), in: caret, color: ink)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingTail
        let text = NSAttributedString(string: (cell as? NSPopUpButtonCell)?.menuItem?.title ?? title,
            attributes: [.font: NativeTheme.font(14), .foregroundColor: ink, .paragraphStyle: paragraph])
        let height = ceil(text.size().height)
        text.draw(in: NSRect(x: area.minX, y: area.midY - height / 2, width: max(0, caret.minX - area.minX - 8), height: height))
    }

    override func mouseDown(with event: NSEvent) {
        if isEnabled { click.begin(event, in: self) }
    }

    override func mouseDragged(with event: NSEvent) {
        _ = click.track(event, in: self)
    }

    override func mouseUp(with event: NSEvent) {
        if click.finish(event, in: self), isEnabled { performClick(nil) }
    }
}

class NativeClickButton: NSButton {
    private var click = NativePointerClick()

    private var style: NativeButtonStyle?
    private var styleTracking: NSTrackingArea?
    private weak var styleWindow: NSWindow?
    // The diagnostics toolbar can wrap a caption within the space left on its
    // current row. Keep the action's original title for accessibility.
    var titleRows: [String] = [] { didSet { if titleRows != oldValue { needsDisplay = true } } }

    func applyStyle(_ style: NativeButtonStyle) {
        self.style = style
        font = style == .secondary ? NativeTheme.font(14) : NativeTheme.font(13, semibold: true)
        isBordered = false
        focusRingType = .none
        if styleTracking == nil {
            let area = NSTrackingArea(rect: .zero, options: [.inVisibleRect, .activeInKeyWindow,
                .mouseEnteredAndExited], owner: self, userInfo: nil)
            addTrackingArea(area)
            styleTracking = area
            observeStyleWindow()
        }
        invalidateIntrinsicContentSize()
        needsDisplay = true
    }

    override var alignmentRectInsets: NSEdgeInsets { style == nil ? super.alignmentRectInsets : .init() }
    override var intrinsicContentSize: NSSize {
        guard style != nil else { return super.intrinsicContentSize }
        return .init(width: NativeTheme.layoutWidth(title, size: font!.pointSize) + 24, height: 28)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observeStyleWindow()
    }

    private func observeStyleWindow() {
        guard style != nil, styleWindow !== window else { return }
        let center = NotificationCenter.default
        for name in [NSWindow.didResignKeyNotification, NSWindow.didBecomeKeyNotification] {
            if let styleWindow { center.removeObserver(self, name: name, object: styleWindow) }
            if let window { center.addObserver(self, selector: #selector(styleWindowKeyChanged), name: name, object: window) }
        }
        styleWindow = window
        needsDisplay = true
    }

    @objc private func styleWindowKeyChanged(_ notification: Notification) {
        // A stationary pointer can remain over the button throughout a window switch.
        if notification.name == NSWindow.didResignKeyNotification {
            click = NativePointerClick()
            if isHighlighted { highlight(false) }
        }
        needsDisplay = true
    }

    private var pointerIsOverButton: Bool {
        guard let window, window.isKeyWindow, !isHiddenOrHasHiddenAncestor,
              let root = window.contentView else { return false }
        let point = window.mouseLocationOutsideOfEventStream
        guard visibleRect.contains(convert(point, from: nil)) else { return false }
        let hit = root.hitTest(root.superview?.convert(point, from: nil) ?? point)
        return hit === self || hit?.isDescendant(of: self) == true
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if style != nil { needsDisplay = true }
    }

    // Opening or resizing a form can queue tracking events for an earlier layout.
    // Use them to redraw, then hit-test the pointer against the current layout.
    override func mouseEntered(with event: NSEvent) {
        super.mouseEntered(with: event)
        if style != nil { needsDisplay = true }
    }

    override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        if style != nil { needsDisplay = true }
    }

    override func highlight(_ flag: Bool) { super.highlight(flag); if style != nil { needsDisplay = true } }
    override func becomeFirstResponder() -> Bool { needsDisplay = true; return super.becomeFirstResponder() }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return super.resignFirstResponder() }

    override func draw(_ dirtyRect: NSRect) {
        guard let style else { super.draw(dirtyRect); return }
        let focused = isEnabled && window?.isKeyWindow == true && window?.firstResponder === self
        let pressed = isEnabled && isHighlighted
        let hovered = isEnabled && pointerIsOverButton
        let fill: NSColor
        let outline: NSColor
        let ink: NSColor
        switch style {
        case .primary, .danger:
            let base = style == .danger ? NativeTheme.danger : NativeTheme.accent
            fill = base.blended(withFraction: pressed || focused ? 0.24 : (hovered ? 0.12 : 0), of: .black) ?? base
            outline = base
            ink = .white
        case .secondary:
            fill = pressed || focused ? NativeTheme.accentSoft : (hovered ? NativeTheme.hover : .white)
            outline = pressed || focused ? NativeTheme.accent : NativeTheme.stroke
            ink = NativeTheme.text
        }
        guard let graphics = NSGraphicsContext.current?.cgContext else { return }
        graphics.saveGState()
        if !isEnabled { graphics.setAlpha(0.5); graphics.beginTransparencyLayer(auxiliaryInfo: nil) }
        fill.setFill()
        NSBezierPath(roundedRect: bounds, xRadius: 7, yRadius: 7).fill()
        outline.setStroke()
        NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 6.5, yRadius: 6.5).stroke()
        let label = NSAttributedString(string: title, attributes: [.font: font!, .foregroundColor: ink, .ligature: 0])
        let size = label.size()
        if titleRows.count > 1 {
            let height = (font!.pointSize * 1.2).rounded(.up)
            let top = bounds.midY - CGFloat(titleRows.count) * height / 2
            for (index, row) in titleRows.enumerated() {
                let y = top + CGFloat(index) * height
                let origin = NSPoint(x: 12, y: isFlipped ? y : bounds.height - y - height)
                (row as NSString).draw(at: origin, withAttributes: [.font: font!, .foregroundColor: ink, .ligature: 0])
            }
        } else {
            label.draw(at: NSPoint(x: bounds.midX - size.width / 2, y: bounds.midY - size.height / 2))
        }
        if !isEnabled { graphics.endTransparencyLayer() }
        graphics.restoreGState()
    }

    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        click.begin(event, in: self)
        highlight(true)
    }

    override func mouseDragged(with event: NSEvent) {
        highlight(click.track(event, in: self) && isEnabled)
    }

    override func mouseUp(with event: NSEvent) {
        highlight(false)
        guard click.finish(event, in: self), isEnabled else { return }
        setNextState()
        sendAction(action, to: target)
    }
}

// Only actions that use the pointing hand in egui override the system cursor.
class NativeActionButton: NativeClickButton {
    override func resetCursorRects() {
        super.resetCursorRects()
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }

    override var isEnabled: Bool {
        didSet { if isEnabled != oldValue { window?.invalidateCursorRects(for: self) } }
    }
}

class IconButton: NativeActionButton {
    private var tracking: NSTrackingArea?
    var execute: (() -> Void)?

    init(symbol: String, help: String, action: (() -> Void)? = nil) {
        super.init(frame: .zero)
        title = ""
        image = NativeTheme.icon(symbol, size: 16)
        imagePosition = .imageOnly
        isBordered = false
        imageScaling = .scaleProportionallyDown
        toolTip = help
        setNativeAccessibilityLabel(help)
        contentTintColor = NativeTheme.muted
        target = self
        self.action = #selector(pressed)
        wantsLayer = true
        layer?.cornerRadius = 6
        execute = action
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is unavailable") }
    @objc private func pressed() { if isEnabled && window != nil { execute?() } }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero,
            options: [.activeInKeyWindow, .mouseEnteredAndExited, .inVisibleRect],
            owner: self, userInfo: nil)
        addTrackingArea(area)
        tracking = area
    }
    override func mouseEntered(with event: NSEvent) {
        if isEnabled { layer?.backgroundColor = NativeTheme.surface.cgColor }
    }
    override func mouseExited(with event: NSEvent) { layer?.backgroundColor = nil }
}

class NativeNavigationControl: NSSegmentedControl {
    private var click = NativePointerClick()
    private var hoverTracking: NSTrackingArea?
    private var hoveredSegment: Int? { didSet { if oldValue != hoveredSegment { needsDisplay = true } } }
    private var pressedSegment: Int? { didSet { if oldValue != pressedSegment { needsDisplay = true } } }
    private var focusedSegment: Int? {
        didSet { noteFocusRingMaskChanged(); needsDisplay = true }
    }

    var iconNames: [String] = [] {
        didSet {
            for (index, name) in iconNames.enumerated() where index < segmentCount {
                setImage(NativeTheme.icon(name, size: 16), forSegment: index)
            }
            invalidateIntrinsicContentSize()
        }
    }

    override var acceptsFirstResponder: Bool { isEnabled }
    override var alignmentRectInsets: NSEdgeInsets { .init() }
    private var naturalSegmentWidths: [CGFloat] {
        (0..<segmentCount).map { index in
            let advance = NativeTheme.layoutWidth(label(forSegment: index) ?? "", size: 13)
            if segmentStyle == .capsule { return ceil(advance) + 24 }
            return advance + 18 + (image(forSegment: index) == nil ? 0 : 20)
        }
    }

    override var intrinsicContentSize: NSSize {
        let width = naturalSegmentWidths.reduce(0, +) + CGFloat(max(0, segmentCount - 1) * 2) + 6
        return .init(width: width, height: 34)
    }

    override func layout() {
        super.layout()
        // AppKit owns the segment accessibility elements and their press actions.
        // Give the system cell the same widths used for the visible segments.
        for (index, rect) in segmentRects.enumerated() {
            let width = rect.width + (index == 0 ? 3 : 1) + (index == segmentCount - 1 ? 3 : 1)
            if abs(self.width(forSegment: index) - width) > 0.01 { setWidth(width, forSegment: index) }
        }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let area = NSTrackingArea(rect: .zero, options: [.activeInKeyWindow, .inVisibleRect,
            .mouseEnteredAndExited, .mouseMoved], owner: self, userInfo: nil)
        addTrackingArea(area)
        hoverTracking = area
    }

    override func viewWillMove(toWindow next: NSWindow?) {
        super.viewWillMove(toWindow: next)
        focusRingType = .none
        hoveredSegment = nil
        pressedSegment = nil
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            NotificationCenter.default.removeObserver(self, name: name, object: window)
            if let next {
                NotificationCenter.default.addObserver(self, selector: #selector(windowActivityChanged), name: name, object: next)
            }
        }
    }

    @objc private func windowActivityChanged() { needsDisplay = true }

    override func becomeFirstResponder() -> Bool {
        guard super.becomeFirstResponder() else { return false }
        focusedSegment = window?.keyViewSelectionDirection == .selectingPrevious ? segmentCount - 1 : 0
        return true
    }

    override func resignFirstResponder() -> Bool {
        guard super.resignFirstResponder() else { return false }
        focusedSegment = nil
        return true
    }

    private var segmentRects: [NSRect] {
        let widths = naturalSegmentWidths
        let total = widths.reduce(0, +)
        let space = bounds.width - CGFloat(max(0, segmentCount - 1) * 2) - 6
        let scale = total > 0 ? max(0, space / total) : 0
        var left = bounds.minX + 3
        return widths.map { width in
            let rect = NSRect(x: left, y: bounds.minY + 3, width: width * scale, height: max(0, bounds.height - 6))
            left = rect.maxX + 2
            return rect
        }
    }

    private func segmentFrame(_ index: Int) -> NSRect? {
        let rects = segmentRects
        return rects.indices.contains(index) ? convert(rects[index], to: nil) : nil
    }

    override func draw(_ dirtyRect: NSRect) {
        let rects = segmentRects
        guard rects.count == segmentCount else { super.draw(dirtyRect); return }
        let capsule = segmentStyle == .capsule
        let radius = capsule ? bounds.height / 2 : 8
        NativeTheme.rail.setFill()
        NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius).fill()
        for (index, rect) in rects.enumerated() where !rect.isEmpty {
            let radius = capsule ? rect.height / 2 : 6
            let bezel = NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius)
            if selectedSegment == index {
                NSColor.white.setFill()
                bezel.fill()
            } else if pressedSegment == index && isEnabled(forSegment: index) && isEnabled {
                NativeTheme.pressed.setFill()
                bezel.fill()
            } else if hoveredSegment == index && isEnabled(forSegment: index) && isEnabled {
                NativeTheme.hover.setFill()
                bezel.fill()
            }
            if focusedSegment == index && window?.isKeyWindow == true {
                NativeTheme.muted.setStroke()
                let ring = NSBezierPath(roundedRect: rect.insetBy(dx: 0.75, dy: 0.75),
                                        xRadius: radius - 0.75, yRadius: radius - 0.75)
                ring.lineWidth = 1.5
                ring.stroke()
            }
            drawContent(of: index, in: rect)
        }
    }

    private func drawContent(of index: Int, in rect: NSRect) {
        // The label retains the muted toolbar color. The selected icon uses the selection stroke.
        let enabled = isEnabled && isEnabled(forSegment: index)
        let opacity: CGFloat = enabled ? 1 : 0.5
        let ink = NativeTheme.muted.withAlphaComponent(opacity)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingTail
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NativeTheme.font(13, semibold: true), .foregroundColor: ink, .paragraphStyle: paragraph, .ligature: 0
        ]
        let title = (label(forSegment: index) ?? "") as NSString
        let titleSize = title.size(withAttributes: attributes)
        let image = image(forSegment: index)
        let iconWidth = image == nil ? 0 : min(16, rect.width)
        let gap: CGFloat = image == nil || title.length == 0 ? 0 : 4
        let titleWidth = min(ceil(titleSize.width), max(0, rect.width - iconWidth - gap - 4))
        let left = rect.midX - (iconWidth + gap + titleWidth) / 2
        if let image, iconWidth > 0 {
            let frame = NSRect(x: left, y: rect.midY - iconWidth / 2, width: iconWidth, height: iconWidth)
            let tint = index == selectedSegment ? NativeTheme.accent.withAlphaComponent(opacity) : ink
            NativeTheme.drawIcon(image, in: frame, color: tint)
        }
        title.draw(in: NSRect(x: left + iconWidth + gap, y: rect.midY - ceil(titleSize.height) / 2,
                              width: titleWidth, height: ceil(titleSize.height)), withAttributes: attributes)
    }

    private func segment(at event: NSEvent) -> Int? {
        let point = convert(event.locationInWindow, from: nil)
        return segmentRects.firstIndex { $0.contains(point) }
    }

    func nearbySegment(at point: NSPoint) -> (index: Int, distance: CGFloat)? {
        var nearest: (index: Int, distance: CGFloat)?
        for (index, rect) in segmentRects.enumerated() where isEnabled(forSegment: index) {
            let visible = rect.intersection(visibleRect)
            guard !visible.isEmpty else { continue }
            let distance = visible.distanceSquared(to: point)
            if distance <= (nearest?.distance ?? NativePointerClick.radiusSquared) { nearest = (index, distance) }
        }
        return nearest
    }

    override func mouseEntered(with event: NSEvent) { hoveredSegment = segment(at: event) }
    override func mouseMoved(with event: NSEvent) { hoveredSegment = segment(at: event) }
    override func mouseExited(with event: NSEvent) { hoveredSegment = nil }

    override var focusRingMaskBounds: NSRect {
        guard let focusedSegment, let frame = segmentFrame(focusedSegment) else { return .zero }
        return convert(frame, from: nil).intersection(bounds).insetBy(dx: 2, dy: 2)
    }

    override func drawFocusRingMask() {
        NSBezierPath(roundedRect: focusRingMaskBounds, xRadius: 5, yRadius: 5).fill()
    }

    override func mouseDown(with event: NSEvent) {
        pressedSegment = nil
        guard isEnabled, let segment = nearbySegment(at: convert(event.locationInWindow, from: nil))?.index else { return }
        if focusedSegment == segment && window?.firstResponder === self { window?.makeFirstResponder(nil) }
        guard segment != selectedSegment else { return }
        click.begin(event, in: self)
        pressedSegment = segment
    }

    override func mouseDragged(with event: NSEvent) {
        hoveredSegment = segment(at: event)
        if !click.track(event, in: self) { pressedSegment = nil }
    }

    override func mouseUp(with event: NSEvent) {
        defer { pressedSegment = nil }
        hoveredSegment = segment(at: event)
        guard click.finish(event, in: self), let index = pressedSegment,
              isEnabled, index < segmentCount, isEnabled(forSegment: index), index != selectedSegment else { return }
        if window?.firstResponder === self { window?.makeFirstResponder(nil) }
        selectedSegment = index
        sendAction(action, to: target)
    }

    // egui includes every enabled interactive widget in the same keyboard
    // loop, independently of the system Keyboard Navigation preference.
    static func handleKey(_ event: NSEvent, in window: NSWindow) -> Bool {
        guard event.type == .keyDown else { return false }
        let modifiers = event.modifierFlags.intersection([.command, .option, .control, .shift])
        let tab = event.keyCode == 48 && (modifiers.isEmpty || modifiers == .shift)
        let responder = window.firstResponder
        if event.keyCode == 53 && modifiers.isEmpty {
            // Cancel in a dialog and Back in the phone wizard take precedence.
            if window.performKeyEquivalent(with: event) { return true }
            if responder is NSButton || responder is NativeSwitch || responder is NativeNavigationControl {
                return window.makeFirstResponder(nil)
            }
            return false
        }
        let group = window.firstResponder as? NativeNavigationControl
        if let group, group.handleGroupKey(event, tab: tab, modifiers: modifiers) { return true }
        let arrow = (123...126).contains(event.keyCode) && modifiers.isEmpty
        guard tab || arrow, let root = window.contentView else { return false }
        let controls = navigableControls(in: root)
        guard !controls.isEmpty else { return false }
        let current = controls.firstIndex { control in
            if control === responder { return true }
            guard let field = control as? NSTextField, let editor = responder as? NSTextView else { return false }
            return field.currentEditor() === editor
        }
        if arrow {
            guard let current else { return false }
            let control = controls[current]
            if control is NSTextField && !(control is NSSecureTextField) { return false }
            moveFocus(event.keyCode, from: control, origin: control.convert(control.bounds, to: nil), in: controls)
            return true
        }
        let forward = modifiers.isEmpty
        let next: NSControl
        if let current {
            next = controls[(current + (forward ? 1 : controls.count - 1)) % controls.count]
        } else if responder === window || (responder as? NSView)?.isAccessibilityModal() == true
                    || responder is NativeLabelTextView || responder is NativeLabelDragSelection {
            next = forward ? controls[0] : controls[controls.count - 1]
        } else { return false }
        guard window.makeFirstResponder(next) else { return false }
        if let next = next as? NativeNavigationControl { next.focusedSegment = forward ? 0 : next.segmentCount - 1 }
        return true
    }

    private static func navigableControls(in view: NSView) -> [NSControl] {
        // Popups paint above the page, but their options occur immediately
        // after their picker in the Rust widget traversal.
        guard !view.isHidden, !view.coveredByNativeModal, !(view is NativeChoicePopup) else { return [] }
        if let picker = view as? NativeChoiceButton {
            return picker.isEnabled ? [picker] + picker.popupKeyboardControls : []
        }
        if let scroll = view as? NSScrollView {
            return scroll.documentView.map(navigableControls) ?? []
        }
        if let control = view as? NSControl {
            let navigable = control is NSButton || control is NativeSwitch || control is NativeNavigationControl
                || (control as? NSTextField)?.isEditable == true
            return navigable && control.isEnabled ? [control] : []
        }
        let children = (view as? NSStackView)?.arrangedSubviews ?? view.subviews
        return children.flatMap(navigableControls)
    }

    private func handleGroupKey(_ event: NSEvent, tab: Bool, modifiers: NSEvent.ModifierFlags) -> Bool {
        guard let focusedSegment else { return false }
        if [36, 49, 76].contains(event.keyCode) {
            if selectedSegment != focusedSegment && isEnabled(forSegment: focusedSegment) {
                selectedSegment = focusedSegment
                sendAction(action, to: target)
            }
            return true
        }
        let arrow = (123...126).contains(event.keyCode) && modifiers.isEmpty
        guard tab || arrow else { return false }
        let forward = tab ? modifiers.isEmpty : event.keyCode == 124
        if tab || event.keyCode == 123 || event.keyCode == 124 {
            let step = forward ? 1 : -1
            let candidates = stride(from: focusedSegment + step, to: forward ? segmentCount : -1, by: step)
            if let next = candidates.first(where: { isEnabled(forSegment: $0) }) {
                self.focusedSegment = next
                return true
            }
        }
        if tab { return false }
        if let origin = segmentFrame(focusedSegment), let root = window?.contentView {
            Self.moveFocus(event.keyCode, from: self, origin: origin, in: Self.navigableControls(in: root))
        }
        return true
    }

    // egui chooses the nearest control within a 45° cone.
    // Use the live control and segment frames, including the window's zoom.
    private static func moveFocus(_ key: UInt16, from source: NSControl, origin: NSRect, in controls: [NSControl]) {
        guard let window = source.window else { return }
        var closest: (view: NSControl, segment: Int?, score: CGFloat)?
        func distance(_ a: ClosedRange<CGFloat>, _ b: ClosedRange<CGFloat>) -> CGFloat {
            let overlap = min(a.upperBound, b.upperBound) - max(a.lowerBound, b.lowerBound)
            if overlap >= min(a.upperBound - a.lowerBound, b.upperBound - b.lowerBound) * 0.5 { return 0 }
            return (b.upperBound + b.lowerBound - a.upperBound - a.lowerBound) * 0.5
        }
        func consider(_ control: NSControl, _ segment: Int?, _ frame: NSRect) {
            let dx = distance(origin.minX...origin.maxX, frame.minX...frame.maxX)
            let dy = distance(origin.minY...origin.maxY, frame.minY...frame.maxY)
            let along = key == 123 ? -dx : key == 124 ? dx : key == 125 ? -dy : dy
            let length = hypot(dx, dy)
            guard along > 0, along >= length / sqrt(2) else { return }
            let score = length * length * length / (along * along)
            if closest == nil || score < closest!.score { closest = (control, segment, score) }
        }
        for control in controls where control !== source {
            // egui ranks each widget's layout rectangle even when its scroll area clips it.
            guard !control.bounds.isEmpty else { continue }
            if let group = control as? NativeNavigationControl {
                for index in 0..<group.segmentCount where group.isEnabled(forSegment: index) {
                    if let frame = group.segmentFrame(index) { consider(group, index, frame) }
                }
            } else {
                consider(control, nil, control.convert(control.bounds, to: nil))
            }
        }
        if let closest, window.makeFirstResponder(closest.view),
           let group = closest.view as? NativeNavigationControl, let next = closest.segment { group.focusedSegment = next }
    }

    override func resetCursorRects() {
        super.resetCursorRects()
        if isEnabled {
            for (index, rect) in segmentRects.enumerated() where isEnabled(forSegment: index) {
                addCursorRect(rect, cursor: .pointingHand)
            }
        }
    }
}

import AppKit

// Rust's str::trim uses the Unicode White_Space property. Foundation's
// whitespacesAndNewlines also strips zero-width spaces from account values.
private extension String {
    // Storage also accepts legacy IDs. Two canonically equivalent spellings can
    // refer to different accounts in Rust and must remain distinct in AppKit.
    var accountKey: Data { Data(utf8) }

    var accountTrimmed: String {
        let scalars = unicodeScalars
        guard let first = scalars.firstIndex(where: { !$0.properties.isWhitespace }),
              let last = scalars.lastIndex(where: { !$0.properties.isWhitespace }) else { return "" }
        return String(scalars[first...last])
    }
}

struct AccountRecord {
    var fields: [String: Any]

    init(_ fields: [String: Any]) { self.fields = fields }
    init() { fields = ["id": UUID().uuidString.lowercased(), "username": ""] }

    var id: String { fields["id"] as? String ?? "" }
    var email: String { fields["username"] as? String ?? "" }
    var enabled: Bool { fields["enabled"] as? Bool ?? true }
    var target: String { fields["vm_target"] as? String ?? "" }
    var deviceID: String { fields["vm_device_id"] as? String ?? "" }
    var profile: String { fields["vm_profile"] as? String ?? "" }
    var host: String { fields["remote_pc"] as? String ?? "" }
    private var hasProfile: Bool { !profile.accountTrimmed.isEmpty }
    var linked: Bool { !target.accountTrimmed.isEmpty && (!deviceID.isEmpty || hasProfile) }
    var hasDevice: Bool {
        guard linked else { return false }
        return deviceID == "open-window" || (deviceID.isEmpty && hasProfile)
            || ["workspace:", "bookmark:"].contains { prefix in
                guard deviceID.utf8.starts(with: prefix.utf8) else { return false }
                return deviceID.unicodeScalars.dropFirst(prefix.utf8.count).contains { !$0.properties.isWhitespace }
            }
    }
}

private let accent = NativeTheme.accent
private let textColor = NativeTheme.text
private let muted = NativeTheme.muted
private let borderColor = NativeTheme.stroke

private func label(_ title: String, size: CGFloat = 14, color: NSColor = textColor,
                   weight: NSFont.Weight = .regular) -> NSTextField {
    let field = NSTextField(labelWithString: title)
    field.isSelectable = true
    field.focusRingType = .none
    field.textColor = color
    field.font = NativeTheme.font(size, semibold: weight == .semibold)
    field.lineBreakMode = .byTruncatingTail
    field.maximumNumberOfLines = 1
    return field
}

private func roundView(_ view: NSView, color: NSColor, radius: CGFloat, bordered: Bool = false) {
    view.wantsLayer = true
    view.layer?.cornerRadius = radius
    view.layer?.backgroundColor = color.cgColor
    if bordered {
        view.layer?.borderColor = borderColor.cgColor
        view.layer?.borderWidth = 1
    }
}

private func sectionHeading(_ title: String) -> NSTextField {
    let field = label(title, size: 10.5, color: muted, weight: .semibold)
    field.attributedStringValue = NativeTheme.sectionHeading(title)
    return field
}

private func accountsGlyph(in tile: NSView, inset: CGFloat, color: NSColor) {
    let icon = NSImageView(frame: tile.bounds.insetBy(dx: inset, dy: inset))
    icon.image = NativeTheme.icon("users", size: icon.bounds.width)
    icon.imageScaling = .scaleProportionallyUpOrDown
    icon.contentTintColor = color
    icon.setAccessibilityElement(false)
    tile.addSubview(icon)
}

private class TopDownView: NSView {
    override var isFlipped: Bool { true }
}

private final class AccountRowsView: NativeClickSurface {
    override var isFlipped: Bool { true }
}

// The field editor and secure cell retain ownership of all text input. This
// backing view paints the same 28-point input surface as the Rust editor.
private final class AccountInputSurface: NSView {
    private weak var field: NSTextField?

    init(_ field: NSTextField) {
        self.field = field
        super.init(frame: .zero)
        roundView(self, color: .white, radius: 7, bordered: true)
        field.isBezeled = false
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
    }
    required init?(coder: NSCoder) { fatalError("Use init(_:)") }

    func updateFocus() {
        let active = window?.firstResponder
        let focused = active != nil && (active === field || active === field?.currentEditor())
        layer?.borderColor = (focused ? accent : borderColor).cgColor
    }
    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        return hit === self ? field : hit
    }
}

private final class AccountListView: TopDownView {
    var windowChanged: (() -> Void)?
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        windowChanged?()
    }
}

private class IconButton: NativeActionButton {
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
        contentTintColor = muted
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

// The row and the dialog's Close icon share egui's tile. The header and info
// buttons have separate interactions and keep their own appearance.
private final class AccountActionButton: IconButton {
    private let ink: NSColor
    private let soft: NSColor
    private let pressedFill: NSColor
    private static let idleInk = NSColor(srgbRed: 84/255, green: 96/255, blue: 114/255, alpha: 1)
    private var hovered = false
    private var focused = false

    init(symbol: String, help: String, destructive: Bool = false) {
        ink = destructive ? NSColor(srgbRed: 166/255, green: 49/255, blue: 61/255, alpha: 1)
                          : NSColor(srgbRed: 54/255, green: 87/255, blue: 198/255, alpha: 1)
        soft = destructive ? NSColor(srgbRed: 252/255, green: 235/255, blue: 238/255, alpha: 1)
                           : NSColor(srgbRed: 233/255, green: 238/255, blue: 1, alpha: 1)
        // account_action_button interpolates the soft fill 16% toward the accent in sRGB.
        pressedFill = destructive ? NSColor(srgbRed: 238/255, green: 205/255, blue: 210/255, alpha: 1)
                                  : NSColor(srgbRed: 204/255, green: 214/255, blue: 246/255, alpha: 1)
        super.init(symbol: symbol, help: help)
        focusRingType = .none
        (cell as? NSButtonCell)?.highlightsBy = []
        layer?.cornerRadius = 7
        layer?.borderColor = ink.cgColor
        updateTile()
    }

    required init?(coder: NSCoder) { fatalError("Use init(symbol:help:destructive:)") }

    @objc private func updateTile() {
        let showFocus = focused && window?.isKeyWindow == true && isEnabled
        let pressed = isEnabled && isHighlighted
        let active = isEnabled && (hovered || showFocus || pressed)
        let fill = pressed ? pressedFill : active ? soft : soft.withAlphaComponent(0)
        let oldFill = layer?.backgroundColor
        layer?.backgroundColor = fill.cgColor
        layer?.borderWidth = showFocus ? 1.5 : 0
        contentTintColor = active ? ink : Self.idleInk
        if let layer, let oldFill, oldFill != fill.cgColor, window?.isVisible == true {
            if pressed || !isEnabled {
                layer.removeAnimation(forKey: "backgroundColor")
            } else {
                let fade = CABasicAnimation(keyPath: "backgroundColor")
                fade.fromValue = layer.presentation()?.backgroundColor ?? oldFill
                fade.toValue = fill.cgColor
                fade.duration = 0.1
                fade.timingFunction = CAMediaTimingFunction(controlPoints: 0.33, 1, 0.67, 1)
                layer.add(fade, forKey: "backgroundColor")
            }
        }
    }

    override var isEnabled: Bool { didSet { updateTile() } }
    override func mouseEntered(with event: NSEvent) { hovered = true; updateTile() }
    override func mouseExited(with event: NSEvent) { hovered = false; updateTile() }
    override func highlight(_ flag: Bool) { super.highlight(flag); updateTile() }

    private func setFocused(_ value: Bool) {
        focused = value
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            NotificationCenter.default.removeObserver(self, name: name, object: nil)
            if value, let window {
                NotificationCenter.default.addObserver(self, selector: #selector(updateTile), name: name, object: window)
            }
        }
        updateTile()
    }

    override func becomeFirstResponder() -> Bool {
        guard super.becomeFirstResponder() else { return false }
        setFocused(true)
        return true
    }

    override func resignFirstResponder() -> Bool {
        guard super.resignFirstResponder() else { return false }
        setFocused(false)
        return true
    }

    override func viewWillMove(toWindow next: NSWindow?) {
        if next !== window { hovered = false; setFocused(false) }
        super.viewWillMove(toWindow: next)
    }
}

private struct AccountHelp {
    let summary: String
    let sections: [(heading: String, body: String)]

    var accessibilityText: String {
        ([summary] + sections.map { $0.heading + "\n" + $0.body }).joined(separator: "\n\n")
    }

    static func vmDevice(singleAccount: Bool) -> Self {
        Self(summary: "Enter and your shortcut open this desktop.", sections: [
            ("Remote PC", "Choosing a desktop imports its address from Windows App."),
            ("Reconnect", singleAccount ? "With one account, the address is optional."
                                       : "With multiple accounts, the address identifies the locked desktop.")
        ])
    }
}

private final class AccountHelpPopover: NSView {
    private final class Document: NSStackView {
        override var isFlipped: Bool { true }
    }

    private let stack = Document()
    private let scroll = NSScrollView()
    private var sectionBodies: [NSTextField] = []
    private lazy var documentWidth = stack.widthAnchor.constraint(equalToConstant: 1)
    private let inset: CGFloat = 12

    init(title: String, help: AccountHelp) {
        super.init(frame: .zero)
        scroll.identifier = NSUserInterfaceItemIdentifier("accountHelp")
        scroll.drawsBackground = false
        scroll.scrollerStyle = .overlay
        scroll.autohidesScrollers = true
        scroll.autoresizingMask = [.width, .height]
        addSubview(scroll)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 3
        stack.edgeInsets = NSEdgeInsets(top: inset, left: inset, bottom: inset, right: inset)
        scroll.documentView = stack
        documentWidth.isActive = true

        func addText(_ value: String, size: CGFloat, color: NSColor = textColor, bold: Bool = false) -> NSTextField {
            let field = NSTextField(wrappingLabelWithString: value)
            field.font = NativeTheme.font(size, semibold: bold)
            field.textColor = color
            field.isSelectable = true
            field.focusRingType = .none
            field.setContentCompressionResistancePriority(.required, for: .vertical)
            stack.addArrangedSubview(field)
            field.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -2 * inset).isActive = true
            return field
        }
        _ = addText(title, size: 15, bold: true)
        let summary = addText(help.summary, size: 13)
        stack.setCustomSpacing(9, after: summary)
        let divider = NSBox()
        divider.boxType = .separator
        stack.addArrangedSubview(divider)
        divider.widthAnchor.constraint(equalTo: summary.widthAnchor).isActive = true
        stack.setCustomSpacing(9, after: divider)
        for section in help.sections {
            _ = addText(section.heading, size: 12, color: muted, bold: true)
            let body = addText(section.body, size: 13)
            sectionBodies.append(body)
            stack.setCustomSpacing(9, after: body)
        }
    }

    required init?(coder: NSCoder) { fatalError("Use init(title:help:)") }

    override func draw(_ dirtyRect: NSRect) {
        let outline = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        NSColor.white.setFill()
        outline.fill()
        borderColor.setStroke()
        outline.stroke()
    }

    func updateBodies(_ help: AccountHelp) {
        for (field, section) in zip(sectionBodies, help.sections) where field.stringValue != section.body {
            NativeLabelSelection.updateValue(of: field, to: section.body)
        }
    }

    func fit(in available: NSSize) -> NSSize {
        let width = max(2 * inset + 1, min(320 + 2 * inset, available.width))
        documentWidth.constant = width
        for case let field as NSTextField in stack.arrangedSubviews {
            field.preferredMaxLayoutWidth = width - 2 * inset
        }
        let height = ceil(stack.fittingSize.height)
        scroll.hasVerticalScroller = height > available.height
        stack.setFrameSize(NSSize(width: width, height: height))
        return NSSize(width: width, height: min(height, available.height))
    }
}

private final class AccountInfoButton: IconButton {
    var help: AccountHelp {
        didSet { setNativeAccessibilityHelp(help.accessibilityText) }
    }

    init(title: String, help: AccountHelp) {
        self.help = help
        super.init(symbol: "info", help: "About " + title)
        setNativeAccessibilityHelp(help.accessibilityText)
    }

    required init?(coder: NSCoder) { fatalError("Use init(title:help:)") }

    override var alignmentRectInsets: NSEdgeInsets { NSEdgeInsetsZero }
    private var hovered = false
    var showingHelp = false {
        didSet {
            toolTip = showingHelp ? nil : accessibilityLabel()
            updateAppearance()
        }
    }
    private func updateAppearance() {
        let active = showingHelp || isHighlighted
        let showFrame = active || hovered
        layer?.backgroundColor = showFrame ? NativeTheme.surface.cgColor : nil
        layer?.borderColor = (active ? accent : borderColor).cgColor
        layer?.borderWidth = showFrame ? 1 : 0
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; updateAppearance() }
    override func mouseExited(with event: NSEvent) { hovered = false; updateAppearance() }
    override func highlight(_ flag: Bool) { super.highlight(flag); updateAppearance() }
}

private final class AddAccountButton: IconButton {
    private var hovered = false

    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }
    override func highlight(_ flag: Bool) { super.highlight(flag); needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        let circle = NSRect(x: bounds.midX - 12, y: bounds.midY - 12, width: 24, height: 24)
        let shade: CGFloat = isHighlighted ? 0.22 : hovered ? 0.10 : 0
        let fill = isEnabled ? accent.blended(withFraction: shade, of: .black) ?? accent : accent.withAlphaComponent(0.5)
        fill.setFill()
        NSBezierPath(ovalIn: circle).fill()
        let glyph = NativeTheme.icon("plus", size: 16)
        NativeTheme.drawIcon(glyph, in: circle.insetBy(dx: 4, dy: 4), color: .white)
        if window?.firstResponder === self && window?.isKeyWindow == true {
            textColor.setStroke()
            NSBezierPath(ovalIn: circle.insetBy(dx: -1.5, dy: -1.5)).stroke()
        }
    }
}

private func initials(_ email: String) -> String {
    let local = email.unicodeScalars.prefix { $0 != "@" }
    let words = local.split { !($0.properties.isAlphabetic || $0.properties.numericType != nil) }
    guard let first = words.first else { return "" }
    let letters = [first.first, words.dropFirst().first?.first ?? first.dropFirst().first].compactMap { $0 }
    return String(String.UnicodeScalarView(letters)).uppercased()
}

private func monogram(_ account: AccountRecord) -> NSView {
    var email = account.email
    let colors = email.withUTF8 { waal_monogram_colors($0.baseAddress, $0.count) }
    func rgb(_ channels: (UInt8, UInt8, UInt8)) -> NSColor {
        NativeTheme.rgb(CGFloat(channels.0), CGFloat(channels.1), CGFloat(channels.2))
    }
    let badge = NSView(frame: NSRect(x: 0, y: 0, width: 31, height: 31))
    roundView(badge, color: rgb(colors.background), radius: 9)
    let ink = rgb(colors.foreground)
    let name = initials(account.email)
    if name.isEmpty {
        accountsGlyph(in: badge, inset: 7, color: ink)
    } else {
        let letters = label(name, size: 12, color: ink)
        letters.isSelectable = false
        letters.alignment = .center
        letters.frame = NSRect(x: 0, y: 7, width: 31, height: 17)
        badge.addSubview(letters)
    }
    return badge
}

// The Rust worker checks these tokens before resuming the tail of a rejected batch.
// Changes to account data and AppKit controls stay on the main thread.
private enum PendingToggleTokens {
    static let lock = NSLock()
    static var current = Set<Int>()
    static var last = 0

    static func next() -> Int {
        precondition(Thread.isMainThread)
        last += 1
        return last
    }

    static func update(add: [Int] = [], remove: [Int] = []) {
        lock.lock()
        defer { lock.unlock() }
        current.subtract(remove)
        current.formUnion(add)
    }
}

@_cdecl("waal_native_toggle_current")
func nativeToggleCurrent(_ sequence: UInt64) -> Bool {
    guard let token = Int(exactly: sequence) else { return false }
    PendingToggleTokens.lock.lock()
    defer { PendingToggleTokens.lock.unlock() }
    return PendingToggleTokens.current.contains(token)
}

// A row keeps its interactive objects across refreshes, just as egui keeps its
// widget IDs. A delayed press then sees the current row contents.
private struct AccountRowControls {
    let toggle = NativeSwitch()
    let enter = AccountActionButton(symbol: "open-desktop", help: "Open desktop")
    let copy = AccountActionButton(symbol: "copy", help: "Copy email")
    let edit = AccountActionButton(symbol: "pencil", help: "Edit account")
    let delete = AccountActionButton(symbol: "x", help: "Delete account", destructive: true)
}

final class AccountsController: NSViewController {
    private var accounts: [AccountRecord]
    var onStatus: ((String) -> Void)?
    private var launchingDesktop = false
    var accountsVisible: () -> Bool = { false }
    private var pendingDesktopFailure: String?
    private var desktopActionsAvailable = true
    private var hiddenEditor = false
    fileprivate var captureSettingsOpenFailed = false
    private var toggleOrder: [String] = []
    private var toggleVersions: [Data: Int] = [:]
    private var segmentVersions: [Data: Int] = [:]
    private var ownsToggleWarning = false
    private var toggleTimer: DispatchWorkItem?
    private var firstToggleTime: DispatchTime?
    private var storageReason: String
    private var requestedStates: [Data: Bool] = [:]
    private var copiedUntil: [Data: DispatchTime] = [:]
    private var rowControls: [Data: [AccountRowControls]] = [:]
    private var storageReady: Bool
    private let card = TopDownView()
    private lazy var emptyAdd = NativeActionButton(title: "Add Account", target: self, action: #selector(addAccount(_:)))
    private let headerAdd = AddAccountButton(symbol: "plus", help: "Add Account")
    private let rows = AccountRowsView()
    private let scroll = NativeVerticalScrollView()
    private let storageNotice = NSTextField(wrappingLabelWithString: "")
    private let pasteboard: NSPasteboard
    private let presentEditor: (NSWindowController) -> Void
    private var editor: AccountDraftEditor?
    private var deletion: DeleteAccountOverlay?

    var canRegisterShortcuts: Bool { !modalOpen && !NativeCore.activeAccountTransaction }
    var canLaunchShortcut: Bool { canRegisterShortcuts && !launchingDesktop }
    private var modalOpen: Bool { editor != nil || deletion != nil }
    fileprivate var count: Int { accounts.count }
    fileprivate var projectedAccounts: [[String: Any]] {
        accounts.map { account in
            var fields = account.fields
            if let enabled = requestedStates[account.id.accountKey] { fields["enabled"] = enabled }
            return fields
        }
    }
    fileprivate var disabledReason: String? { storageReady ? nil : storageReason }

    func closeEditorForQuit() { editor?.close() }

    func focusEditorIfOpen() -> Bool {
        guard let window = editor?.window, !hiddenEditor else { return false }
        if window.isMiniaturized { window.deminiaturize(nil) }
        window.makeKeyAndOrderFront(nil)
        return true
    }

    func setEditorPresented(_ presented: Bool) {
        guard let editor else { return }
        if presented && hiddenEditor {
            hiddenEditor = false
            editor.resumeAfterPermissionGrant()
            presentEditor(editor)
        } else if !presented && !hiddenEditor {
            hiddenEditor = true
            editor.hideForPermissionLoss()
        }
    }

    init(config: [String: Any], pasteboard: NSPasteboard = .general,
         presentEditor: @escaping (NSWindowController) -> Void = { editor in
        editor.showWindow(nil)
        editor.window?.makeKeyAndOrderFront(nil)
    }) {
        self.presentEditor = presentEditor
        self.pasteboard = pasteboard
        storageReason = config["_storageReason"] as? String ?? "Settings changes are unavailable until storage recovery completes."
        storageReady = config["_storageReady"] as? Bool ?? true
        accounts = (config["accounts"] as? [[String: Any]] ?? []).map(AccountRecord.init)
        super.init(nibName: nil, bundle: nil)
        updateSize()
        NativeCore.flushAccountToggles = { [weak self] in self?.flushToggles() }
        NativeCore.sealAccountToggles = { [weak self] in
            self?.flushToggles()
            // A following save or delete must see the choices made before its FIFO position.
            self?.segmentVersions.removeAll()
        }
    }

    func refresh(config: [String: Any], desktopActionsAvailable: Bool = true) {
        guard let records = config["accounts"] as? [[String: Any]] else { return }
        let ready = config["_storageReady"] as? Bool ?? storageReady
        let reason = config["_storageReason"] as? String ?? storageReason
        guard ready != storageReady || reason != storageReason || self.desktopActionsAvailable != desktopActionsAvailable
            || !(accounts.map(\.fields) as NSArray).isEqual(to: records) else { return }
        self.desktopActionsAvailable = desktopActionsAvailable
        let availabilityChanged = storageReady != ready
        storageReady = ready
        storageReason = reason
        editor?.setStorageReady(ready, reason: reason)
        if accounts.count != records.count { editor?.updateDeviceHelp(accountCount: records.count) }
        accounts = records.map(AccountRecord.init)
        if let deletion {
            if let current = deletionTarget(id: deletion.accountID) {
                deletion.update(current, disabledReason: disabledReason)
            } else {
                finishDelete(deletion, confirmed: false)
            }
        }
        if availabilityChanged { NativeCore.shortcutsChanged() }
        if isViewLoaded { rebuild() } else { updateSize() }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is unavailable") }

    private func updateSize() {
        let email = label("", size: 14)
        let longest = accounts.reduce(CGFloat.zero) { width, account in
            email.stringValue = account.email.accountTrimmed
            return max(width, email.cell?.cellSize.width ?? 0)
        }
        let reason = disabledReason ?? ""
        if !storageNotice.stringValue.utf8.elementsEqual(reason.utf8) {
            NativeLabelSelection.updateValue(of: storageNotice, to: reason)
        }
        let width = CGFloat(waal_main_window_width(longest))
        preferredContentSize = NSSize(width: width, height: contentHeight(fitting: width))
    }

    private func storageNoticeHeight(width: CGFloat) -> CGFloat {
        guard !storageReady, let cell = storageNotice.cell else { return 0 }
        return ceil(cell.cellSize(forBounds: NSRect(x: 0, y: 0, width: max(1, width),
                                                   height: .greatestFiniteMagnitude)).height)
    }

    private var tablePageHeight: CGFloat {
        CGFloat(accounts.isEmpty ? 185 : 52 + 50 * min(5, accounts.count))
    }

    func contentHeight(fitting width: CGFloat) -> CGFloat {
        tablePageHeight + (storageReady ? 0 : 14 + storageNoticeHeight(width: width - 18))
    }

    override func loadView() {
        let root = AccountListView(frame: NSRect(origin: .zero, size: preferredContentSize))
        root.windowChanged = { [weak self] in self?.attachDeleteOverlay() }
        view = root
        roundView(card, color: .white, radius: 10, bordered: true)
        view.addSubview(card)
        scroll.drawsBackground = false
        scroll.scrollerStyle = .overlay
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        storageNotice.font = NativeTheme.font(14)
        storageNotice.textColor = muted
        storageNotice.isSelectable = true
        root.addSubview(storageNotice)
        rebuild()
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        let inset: CGFloat = 9
        let pageWidth = max(0, view.bounds.width - 2 * inset)
        let noticeHeight = storageNoticeHeight(width: pageWidth)
        let noticeSpace = storageReady ? 0 : 14 + noticeHeight
        let cardHeight = min(tablePageHeight, view.bounds.height - noticeSpace) - 2 * inset
        card.frame = CGRect(x: inset, y: inset, width: pageWidth, height: max(0, cardHeight))
        let rowWidth = max(0, card.bounds.width - 20)
        rows.setFrameSize(NSSize(width: rowWidth, height: rows.frame.height))
        let visibleHeight = max(0, card.bounds.height - 35)
        scroll.frame = CGRect(x: 10, y: 34, width: rowWidth, height: visibleHeight)
        scroll.hasVerticalScroller = rows.frame.height > visibleHeight
        if !storageReady {
            storageNotice.frame = CGRect(x: inset, y: card.frame.maxY + 14, width: pageWidth, height: noticeHeight)
        }
    }

    private func place(_ child: NSView, in parent: NSView, _ x: CGFloat, _ y: CGFloat,
                       _ width: CGFloat, _ height: CGFloat) {
        child.frame = CGRect(x: x, y: y, width: width, height: height)
        parent.addSubview(child)
    }

    private func rebuild() {
        let window = view.window
        let focused = window?.firstResponder as? NSControl
        let focusID = focused.flatMap { $0.isDescendant(of: card) ? $0.identifier : nil }
        let selection = NativeLabelSelection(in: view, matchingByIdentifier: true)
        let scrollPosition = scroll.contentView.bounds.origin
        updateSize()
        let previousRows = rowControls
        rowControls = [:]
        for child in card.subviews { child.removeFromSuperview() }
        for child in rows.subviews { child.removeFromSuperview() }
        let cardWidth = preferredContentSize.width - 18
        let rowWidth = cardWidth - 20
        card.setFrameSize(NSSize(width: cardWidth, height: tablePageHeight - 18))
        let canAdd = (storageReady && !modalOpen) || editor.map { draft in
            !accounts.contains { $0.id.utf8.elementsEqual(draft.accountID.utf8) }
        } == true
        if accounts.isEmpty {
            let tile = NSView()
            tile.autoresizingMask = [.minXMargin, .maxXMargin]
            roundView(tile, color: NativeTheme.accentSoft, radius: 12)
            place(tile, in: card, (cardWidth - 42) / 2, 27, 42, 42)
            accountsGlyph(in: tile, inset: 10, color: accent)
            let empty = label("No accounts yet", size: 17, weight: .semibold)
            empty.identifier = NSUserInterfaceItemIdentifier("empty")
            empty.alignment = .center
            empty.autoresizingMask = .width
            place(empty, in: card, 0, 75, cardWidth, 21)
            let add = emptyAdd
            add.identifier = NSUserInterfaceItemIdentifier("addAccount")
            add.bezelStyle = .rounded
            add.bezelColor = accent
            add.applyStyle(.primary)
            add.isEnabled = canAdd
            add.toolTip = add.isEnabled ? nil : disabledReason
            add.autoresizingMask = [.minXMargin, .maxXMargin]
            place(add, in: card, (cardWidth - 122) / 2, 112, 122, 28)
        } else {
            let actionsLeft = 10 + rowWidth - 148
            let stateLeft = actionsLeft - 8 - 56
            for (name, x, w) in [("EMAIL ADDRESS", 49, stateLeft - 49 - 8),
                                 ("ENABLED", stateLeft, 56), ("ACTIONS", actionsLeft + 31, 86)] {
                let header = sectionHeading(name)
                header.identifier = NSUserInterfaceItemIdentifier("heading." + name)
                if name == "EMAIL ADDRESS" {
                    header.autoresizingMask = .width
                    place(header, in: card, x - 2, 16, w + 2, 15)
                } else {
                    header.autoresizingMask = .minXMargin
                    let labelWidth = ceil(header.cell!.cellSize.width)
                    place(header, in: card, x + (w - labelWidth) / 2, 16, labelWidth, 15)
                }
            }
            let plus = headerAdd
            plus.target = self
            plus.action = #selector(addAccount(_:))
            plus.identifier = NSUserInterfaceItemIdentifier("addAccount")
            plus.focusRingType = .none
            plus.isEnabled = canAdd
            plus.autoresizingMask = .minXMargin
            plus.toolTip = (!plus.isEnabled ? disabledReason : nil) ?? "Add Account"
            plus.setNativeAccessibilityHelp(plus.toolTip)
            place(plus, in: card, cardWidth - 10 - 31, 10, 31, 24)
            card.addSubview(scroll)
            // A 49-point row has a one-point divider only when another row follows.
            rows.frame = CGRect(x: 0, y: 0, width: rowWidth, height: CGFloat(50 * accounts.count - 1))
            scroll.documentView = rows
            for (index, account) in accounts.enumerated() {
                let key = account.id.accountKey
                let occurrence = rowControls[key]?.count ?? 0
                let controls: AccountRowControls
                if let existing = previousRows[key], existing.indices.contains(occurrence) {
                    controls = existing[occurrence]
                } else {
                    controls = AccountRowControls()
                }
                rowControls[key, default: []].append(controls)
                addRow(account, index: index, controls: controls)
            }
        }
        storageNotice.isHidden = storageReady
        view.needsLayout = true
        if scroll.documentView === rows {
            scroll.contentView.scroll(to: scroll.contentView.constrainBoundsRect(
                CGRect(origin: scrollPosition, size: scroll.contentView.bounds.size)).origin)
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        if let focusID, let focused, let control = (card.subviews + rows.subviews).compactMap({ $0 as? NSControl })
            .first(where: { type(of: $0) == type(of: focused) && $0.isEnabled &&
                $0.identifier?.rawValue.utf8.elementsEqual(focusID.rawValue.utf8) == true }) {
            window?.makeFirstResponder(control)
        } else { selection?.restore(in: view) }
    }

    private func addRow(_ account: AccountRecord, index: Int, controls: AccountRowControls) {
        let y = CGFloat(index * 50)
        let actionsLeft = rows.frame.width - 148
        let stateLeft = actionsLeft - 8 - 56
        place(monogram(account), in: rows, 0, y+9, 31, 31)
        let value = account.email.accountTrimmed
        let email = label(value.isEmpty ? "Missing email" : value, size: 14, color: value.isEmpty ? muted : textColor)
        email.identifier = NSUserInterfaceItemIdentifier("email." + account.id)
        email.autoresizingMask = .width
        email.toolTip = email.stringValue
        place(email, in: rows, 37, y+15.5, max(0, stateLeft - 8 - 37), 20)

        let toggle = controls.toggle
        toggle.isEnabled = storageReady && !modalOpen
        toggle.toolTip = disabledReason
        toggle.autoresizingMask = .minXMargin
        toggle.controlSize = .small
        let key = account.id.accountKey
        toggle.state = (requestedStates[key] ?? account.enabled) ? .on : .off
        toggle.identifier = NSUserInterfaceItemIdentifier(account.id)
        toggle.setAccessibilityLabel("Enable account " + value)
        toggle.target = self
        toggle.action = #selector(toggleAccount(_:))
        let target = toggle.intrinsicContentSize
        place(toggle, in: rows, stateLeft + (56 - target.width) / 2, y + (49 - target.height) / 2,
              target.width, target.height)

        let chord = (account.fields["desktop_shortcut"] as? [String: Any]).flatMap(ShortcutButton.display)
        let tip = account.linked ? "Open desktop in Windows App" + (chord.map { " (\($0))" } ?? "")
            : "Choose the Windows App device for this account"
        let enter = controls.enter
        enter.toolTip = tip
        enter.execute = { [weak self] in self?.openDesktop(account) }
        enter.isEnabled = desktopActionsAvailable && !launchingDesktop && !modalOpen && (account.linked || storageReady)
        if !enter.isEnabled {
            enter.toolTip = !desktopActionsAvailable || launchingDesktop || modalOpen ? "Finish the current action before opening a device" : storageReason
        }
        enter.setNativeAccessibilityLabel("Open desktop")
        enter.setNativeAccessibilityHelp(enter.toolTip)
        let copyEmail = controls.copy
        copyEmail.isEnabled = !value.isEmpty
        updateCopyButton(copyEmail, id: key)
        copyEmail.execute = { [weak self] in self?.copy(value, id: key) }
        let edit = controls.edit, delete = controls.delete
        edit.execute = { [weak self] in self?.edit(account) }
        delete.execute = { [weak self] in self?.confirmDelete(account) }
        edit.isEnabled = (storageReady && !modalOpen) || editor?.accountID.utf8.elementsEqual(account.id.utf8) == true
        edit.toolTip = (!edit.isEnabled ? disabledReason : nil) ?? "Edit account"
        delete.toolTip = disabledReason ?? "Delete account"
        delete.isEnabled = storageReady && !modalOpen
        for (position, button) in [enter, copyEmail, edit, delete].enumerated() {
            button.identifier = NSUserInterfaceItemIdentifier("action.\(position).\(account.id)")
            button.autoresizingMask = .minXMargin
            place(button, in: rows, actionsLeft + CGFloat(39 * position), y+9, 31, 31)
        }
        if index < accounts.count-1 {
            let divider = NSView()
            divider.autoresizingMask = .width
            roundView(divider, color: borderColor.withAlphaComponent(0.55), radius: 0)
            place(divider, in: rows, 0, y+49, rows.frame.width, 1)
        }
    }

    private func updateCopyButton(_ button: IconButton, id: Data) {
        let copied = button.isEnabled && (copiedUntil[id].map { $0 > .now() } ?? false)
        let action = copied ? "Email copied" : "Copy email"
        button.toolTip = button.isEnabled ? action : "No email to copy"
        button.setNativeAccessibilityLabel(action)
        button.setNativeAccessibilityHelp(button.toolTip)
        button.image = NativeTheme.icon(copied ? "check" : "copy", size: 16)
    }

    private func copy(_ value: String, id: Data) {
        guard !value.isEmpty, deletion == nil else { return }
        pasteboard.clearContents()
        pasteboard.setString(value, forType: .string)
        let expiry = DispatchTime.now() + .seconds(2)
        copiedUntil[id] = expiry
        for row in rowControls[id] ?? [] { updateCopyButton(row.copy, id: id) }
        DispatchQueue.main.asyncAfter(deadline: expiry) { [weak self] in
            guard let self, self.copiedUntil[id] == expiry else { return }
            self.copiedUntil.removeValue(forKey: id)
            for row in self.rowControls[id] ?? [] { self.updateCopyButton(row.copy, id: id) }
        }
    }

    @objc private func toggleAccount(_ sender: NativeSwitch) {
        guard sender.window != nil, sender.superview === rows, sender.isEnabled, !modalOpen, storageReady,
              let id = sender.identifier?.rawValue else { return }
        let needsIdentityCheck = id.isEmpty || rowControls[id.accountKey]?.count != 1
        if needsIdentityCheck || (sender.state == .on && !NativeCore.hasAccountTransactions),
           let account = accounts.first(where: { $0.id.utf8.elementsEqual(id.utf8) }) {
            do { try validateInput(needsIdentityCheck ? "toggleIdentity" : "enable", account: account.fields) }
            catch {
                rebuild()
                presentMessage(error.localizedDescription)
                return
            }
        }
        requestToggle(id, enabled: sender.state == .on)
    }

    func clearToggleWarningOwnership() { ownsToggleWarning = false }

    func requestToggle(_ id: String, enabled: Bool) {
        if ownsToggleWarning {
            ownsToggleWarning = false
            presentMessage("")
        }
        let key = id.accountKey
        if let previous = segmentVersions[key] { PendingToggleTokens.update(remove: [previous]) }
        let sequence = PendingToggleTokens.next()
        segmentVersions[key] = sequence
        requestedStates[key] = enabled
        toggleVersions[key] = sequence
        toggleOrder.removeAll { $0.utf8.elementsEqual(id.utf8) }
        toggleOrder.append(id)
        let start = firstToggleTime ?? .now()
        firstToggleTime = start
        toggleTimer?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.flushToggles() }
        toggleTimer = work
        DispatchQueue.main.asyncAfter(deadline: min(.now() + .milliseconds(75), start + .milliseconds(250)), execute: work)
    }

    private func flushToggles() {
        toggleTimer?.cancel()
        toggleTimer = nil
        firstToggleTime = nil
        let ids = toggleOrder
        toggleOrder = []
        let intents: [[String: Any]] = ids.compactMap { id in
            let key = id.accountKey
            guard let enabled = requestedStates[key], let version = toggleVersions[key] else { return nil }
            return ["id": id, "enabled": enabled, "sequence": version]
        }
        guard !intents.isEmpty else { return }
        let sequences = intents.compactMap { $0["sequence"] as? Int }
        PendingToggleTokens.update(add: sequences)
        NativeCore.request(["op": "accounts.setEnabled", "intents": intents]) { [weak self] result in
            defer { PendingToggleTokens.update(remove: sequences) }
            guard let self else { return }
            for intent in intents {
                guard let key = (intent["id"] as? String)?.accountKey, self.toggleVersions[key] == intent["sequence"] as? Int else { continue }
                self.requestedStates[key] = nil
                self.toggleVersions[key] = nil
                if self.segmentVersions[key] == intent["sequence"] as? Int { self.segmentVersions[key] = nil }
            }
            switch result {
            case .success(let reply):
                if let warning = reply["warning"] as? String, !warning.isEmpty {
                    if let sequence = reply["failedToggleSequence"] as? UInt64 {
                        if nativeToggleCurrent(sequence) {
                            self.presentMessage(warning)
                            self.ownsToggleWarning = true
                        }
                    } else { self.presentMessage(warning) }
                }
            case .failure(let error): self.presentMessage(error.localizedDescription)
            }
            self.rebuild()
        }
    }

    func launchShortcut(id: String, chord: [String: Any]) {
        guard canLaunchShortcut else { return }
        launch(["op": "shortcut", "id": id, "chord": chord])
    }

    func presentDesktopFailureIfVisible() {
        if accountsVisible() { presentPendingDesktopFailure() }
    }

    private func presentPendingDesktopFailure() {
        guard let message = pendingDesktopFailure else { return }
        pendingDesktopFailure = nil
        presentMessage(message)
    }

    private func openDesktop(_ account: AccountRecord) {
        guard desktopActionsAvailable, !launchingDesktop, !modalOpen, account.linked || storageReady else { return }
        launch(["op": "accounts.enter", "id": account.id])
    }

    private func launch(_ command: [String: Any]) {
        let acceptedUntil = DispatchTime.now() + .seconds(1)
        launchingDesktop = true
        rebuild()
        NativeCore.shortcutsChanged()
        var selection = command
        selection["accounts"] = accounts.map(\.fields)
        var prepared = false
        NativeCore.openDesktop(selection, onPrepared: {
            prepared = true
            // Only a resolved desktop can consume a previous launch result.
            // Stale shortcut deliveries never enter this path.
            self.presentPendingDesktopFailure()
        }) { [weak self] result in
            guard let self else { return }
            func finished() {
                self.launchingDesktop = false
                self.rebuild()
                NativeCore.shortcutsChanged()
            }
            guard self.desktopActionsAvailable else { finished(); return }
            switch result {
            case .failure(let error):
                if prepared {
                    self.pendingDesktopFailure = error.localizedDescription
                    self.presentDesktopFailureIfVisible()
                } else {
                    self.presentMessage(error.localizedDescription)
                }
                finished()
            case .success(let reply):
                if reply["skipped"] as? Bool == true { finished(); return }
                if reply["edit"] as? Bool == true {
                    finished()
                    guard !NativeCore.closing else { return }
                    if let id = command["id"] as? String, let account = self.accounts.first(where: { $0.id.utf8.elementsEqual(id.utf8) }) {
                        self.edit(account, focusDevice: true)
                    }
                } else {
                    // Windows App may acknowledge the first click before a double-click ends.
                    DispatchQueue.main.asyncAfter(deadline: acceptedUntil, execute: finished)
                }
            }
        }
    }

    @objc private func addAccount(_ sender: NSButton) {
        if sender.window != nil && sender.superview === card && sender.isEnabled { edit(AccountRecord()) }
    }

    private func edit(_ account: AccountRecord, focusDevice: Bool = false) {
        if focusEditorIfOpen() { return }
        guard !modalOpen, storageReady else { return }
        let existing = accounts.contains { $0.id.utf8.elementsEqual(account.id.utf8) }
        let draft = AccountDraftEditor(account, existing: existing, owner: self, focusDevice: focusDevice)
        editor = draft
        rebuild()
        NativeCore.shortcutsChanged()
        presentEditor(draft)
        draft.didOpen()
    }

    fileprivate func editorDidClose(_ closing: AccountDraftEditor) {
        if editor === closing { editor = nil; hiddenEditor = false; rebuild(); NativeCore.shortcutsChanged() }
    }

    fileprivate func validateInput(_ kind: String, account: [String: Any], original: [String: Any]? = nil,
                                   passwordBytes: Int = 0) throws {
        precondition(Thread.isMainThread)
        let input: [String: Any] = ["kind": kind, "account": account, "accounts": projectedAccounts,
                                    "original": original.map { $0 as Any } ?? NSNull(), "passwordBytes": passwordBytes]
        let json = try JSONSerialization.data(withJSONObject: input, options: .withoutEscapingSlashes)
        let error = json.withUnsafeBytes {
            waal_validate_account_input($0.bindMemory(to: UInt8.self).baseAddress, json.count)
        }
        if let error {
            defer { waal_native_free(error) }
            throw NativeFailure(String(cString: error))
        }
    }

    @discardableResult
    fileprivate func submitMutation(_ command: [String: Any], password: NSSecureTextField? = nil,
                                    failed: @escaping (Error) -> Void) -> Bool {
        defer { NativeCore.shortcutsChanged() }
        return NativeCore.request(command, password: password) { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error): failed(error)
            case .success(let reply):
                self.presentMessage(reply["warning"] as? String ?? "")
            }
        }
    }

    fileprivate func presentMessage(_ message: String) {
        onStatus?(message)
    }

    private func deletionTarget(id: String) -> AccountRecord? {
        guard let account = accounts.first(where: { $0.id.utf8.elementsEqual(id.utf8) }) else { return nil }
        do {
            try validateInput("delete", account: account.fields)
            return account
        } catch {
            presentMessage(error.localizedDescription)
            return nil
        }
    }

    private func confirmDelete(_ account: AccountRecord) {
        guard view.window != nil, !modalOpen, storageReady, let target = deletionTarget(id: account.id) else { return }
        deletion = DeleteAccountOverlay(target) { [weak self] dialog, confirmed in self?.finishDelete(dialog, confirmed: confirmed) }
        rebuild()
        attachDeleteOverlay()
        NativeCore.shortcutsChanged()
    }

    private func attachDeleteOverlay() {
        guard let deletion else { return }
        guard let window = view.window, let root = window.contentView else {
            deletion.removeFromSuperview()
            return
        }
        let surface = (root as? NativeZoomHost)?.content ?? root
        if deletion.superview !== surface {
            deletion.frame = surface.bounds
            surface.addSubview(deletion, positioned: .above, relativeTo: nil)
            window.makeFirstResponder(deletion)
        }
    }

    private func finishDelete(_ dialog: DeleteAccountOverlay, confirmed: Bool) {
        guard deletion === dialog, !confirmed || storageReady else { return }
        deletion = nil
        dialog.removeFromSuperview()
        rebuild()
        if confirmed {
            submitMutation(["op": "accounts.delete", "id": dialog.accountID]) { [weak self] error in
                self?.presentMessage(error.localizedDescription)
            }
        } else {
            NativeCore.shortcutsChanged()
        }
    }
}

private final class DeleteAccountOverlay: NSView, NativeExactClickRegion {
    let accountID: String
    private let result: (DeleteAccountOverlay, Bool) -> Void
    private let card = NSView()
    private let name = label("")
    private let accountLine = NSStackView()
    private let closeButton = AccountActionButton(symbol: "x", help: "Close dialog")
    private let cancelButton = NativeActionButton()
    private let deleteButton = NativeActionButton()
    private var backdropClick = NativePointerClick()
    private var coveredViews: [NSView] = []
    override var acceptsFirstResponder: Bool { true }

    init(_ account: AccountRecord, result: @escaping (DeleteAccountOverlay, Bool) -> Void) {
        accountID = account.id
        self.result = result
        super.init(frame: .zero)
        autoresizingMask = [.width, .height]
        roundView(self, color: textColor.withAlphaComponent(0.20), radius: 0)
        roundView(card, color: .white, radius: 10, bordered: true)
        card.layer?.masksToBounds = false
        card.layer?.shadowColor = NSColor.black.cgColor
        card.layer?.shadowOpacity = 25 / 255
        card.layer?.shadowOffset = CGSize(width: 6, height: -10)
        card.layer?.shadowRadius = 4
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilitySubrole(.dialog)
        setAccessibilityModal(true)
        setAccessibilityLabel("Delete account?")
        let heading = label("Delete account?", size: 24, weight: .semibold)
        closeButton.execute = { [weak self] in self?.dismiss() }
        let header = NSStackView(views: [heading, NSView(), closeButton])
        closeButton.widthAnchor.constraint(equalToConstant: 31).isActive = true
        closeButton.heightAnchor.constraint(equalToConstant: 31).isActive = true
        accountLine.spacing = 8
        accountLine.addArrangedSubview(name)
        cancelButton.title = "Cancel"
        cancelButton.bezelStyle = .rounded
        cancelButton.target = self
        cancelButton.action = #selector(dismiss)
        cancelButton.keyEquivalent = "\u{1B}"
        cancelButton.keyEquivalentModifierMask = []
        deleteButton.title = "Delete"
        deleteButton.bezelStyle = .rounded
        deleteButton.hasDestructiveAction = true
        deleteButton.applyStyle(.danger)
        cancelButton.applyStyle(.secondary)
        deleteButton.target = self
        deleteButton.action = #selector(confirm)
        let buttons = NSStackView(views: [deleteButton, cancelButton, NSView()])
        buttons.userInterfaceLayoutDirection = .rightToLeft
        for button in [cancelButton, deleteButton] {
            button.widthAnchor.constraint(equalToConstant: 82).isActive = true
            button.heightAnchor.constraint(equalToConstant: 30).isActive = true
        }
        let warning = label("The password saved in AutoLogin is also deleted.", color: muted)
        let content = NSStackView(views: [header, accountLine, warning, buttons])
        content.orientation = .vertical
        content.alignment = .leading
        content.spacing = 6
        content.setCustomSpacing(10, after: warning)
        content.translatesAutoresizingMaskIntoConstraints = false
        card.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(content)
        addSubview(card)
        NSLayoutConstraint.activate([
            card.centerXAnchor.constraint(equalTo: centerXAnchor), card.centerYAnchor.constraint(equalTo: centerYAnchor),
            card.widthAnchor.constraint(equalToConstant: 394),
            content.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 17),
            content.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -17),
            content.topAnchor.constraint(equalTo: card.topAnchor, constant: 15),
            content.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -15),
            header.widthAnchor.constraint(equalTo: content.widthAnchor),
            header.heightAnchor.constraint(equalToConstant: 36),
            warning.heightAnchor.constraint(equalToConstant: 22),
            accountLine.widthAnchor.constraint(equalTo: content.widthAnchor),
            buttons.widthAnchor.constraint(equalTo: content.widthAnchor)
        ])
        closeButton.nextKeyView = deleteButton
        deleteButton.nextKeyView = cancelButton
        cancelButton.nextKeyView = closeButton
        update(account, disabledReason: nil)
    }

    required init?(coder: NSCoder) { fatalError("Use init(_:result:)") }

    override func viewWillMove(toSuperview next: NSView?) {
        backdropClick = NativePointerClick()
        for view in coveredViews { view.coveredByNativeModal = false }
        coveredViews = next?.subviews.filter { $0 !== self && !$0.coveredByNativeModal } ?? []
        for view in coveredViews { view.coveredByNativeModal = true }
        super.viewWillMove(toSuperview: next)
    }

    func update(_ account: AccountRecord, disabledReason: String?) {
        if accountLine.arrangedSubviews.first !== name {
            accountLine.arrangedSubviews.first?.removeFromSuperview()
        }
        let badge = monogram(account)
        badge.widthAnchor.constraint(equalToConstant: 31).isActive = true
        badge.heightAnchor.constraint(equalToConstant: 31).isActive = true
        accountLine.insertArrangedSubview(badge, at: 0)
        let email = account.email.accountTrimmed
        let displayName = email.isEmpty ? "Untitled account" : email
        if !name.stringValue.utf8.elementsEqual(displayName.utf8) {
            NativeLabelSelection.updateValue(of: name, to: displayName)
            name.toolTip = displayName
        }
        deleteButton.isEnabled = disabledReason == nil
        deleteButton.toolTip = disabledReason
    }

    @objc private func confirm() {
        if window != nil && deleteButton.isEnabled { result(self, true) }
    }
    @objc private func dismiss() {
        if window != nil { result(self, false) }
    }
    override func cancelOperation(_ sender: Any?) { dismiss() }
    override func insertTab(_ sender: Any?) { window?.makeFirstResponder(closeButton) }
    override func insertBacktab(_ sender: Any?) { window?.makeFirstResponder(cancelButton) }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown, event.keyCode == 53 else { return super.performKeyEquivalent(with: event) }
        guard event.modifierFlags.intersection([.control, .command]).isEmpty else { return false }
        dismiss()
        return true
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 {
            _ = performKeyEquivalent(with: event)
        } else {
            interpretKeyEvents([event])
        }
    }

    override func mouseDown(with event: NSEvent) {
        if !card.frame.contains(convert(event.locationInWindow, from: nil)) {
            backdropClick.begin(event, in: self)
        }
    }
    override func mouseDragged(with event: NSEvent) {
        _ = backdropClick.track(event, in: self)
    }
    override func mouseUp(with event: NSEvent) {
        if backdropClick.finish(event, in: self), !card.frame.contains(convert(event.locationInWindow, from: nil)) {
            dismiss()
        }
    }
}

// Keep the email cursor with the draft. AppKit normally selects the entire
// address each time the field gains keyboard focus.
private final class AccountEmailField: NSTextField {
    let editor = AccountEmailEditor()

    override func becomeFirstResponder() -> Bool {
        editor.isFieldEditor = true
        guard super.becomeFirstResponder() else { return false }
        if let text = currentEditor() as? NSTextView {
            // An account address is literal input, including punctuation which
            // the system typing preferences would otherwise substitute.
            text.isAutomaticTextReplacementEnabled = false
            text.isAutomaticSpellingCorrectionEnabled = false
            text.isAutomaticTextCompletionEnabled = false
            text.isAutomaticQuoteSubstitutionEnabled = false
            text.isAutomaticDashSubstitutionEnabled = false
            text.isContinuousSpellCheckingEnabled = false
            text.smartInsertDeleteEnabled = false
            let end = text.string.utf16.count
            let selection = editor.previousSelection ?? NSRange(location: end, length: 0)
            let start = min(selection.location, end)
            editor.setScalarSelection(NSRange(location: start, length: min(selection.length, end - start)),
                                     affinity: editor.previousAffinity)
            editor.beginTrackingHistory()
        }
        return true
    }
}

class AccountEmailEditor: NativeScalarTextView {
    private(set) var previousSelection: NSRange?
    private(set) var previousAffinity: NSSelectionAffinity = .downstream
    private var pointerAnchor: Int?
    private var history: OpaquePointer?
    private var trackingHistory = false
    private enum CompositionKeyResult { case handling, command, committed }
    private var compositionKeyResult: CompositionKeyResult?
    override func metricsContext() -> OpaquePointer? { history }
    override func scalarSelectionChanged() { selectionChanged() }

    override func mouseDown(with event: NSEvent) {
        pointerAnchor = nil
        guard event.clickCount == 1, !hasMarkedText(),
              event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
              string.contains(where: { $0.unicodeScalars.dropFirst().first != nil }) else {
            super.mouseDown(with: event)
            return
        }
        beginPointerSelection(with: event)
    }

    fileprivate func beginPointerSelection(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let offset = characterIndexForInsertion(at: convert(event.locationInWindow, from: nil))
        let selection = selectedRange()
        pointerAnchor = event.modifierFlags.contains(.shift)
            ? (selectionAffinity == .upstream ? NSMaxRange(selection) : selection.location) : offset
        extendPointerSelection(to: offset)
    }

    private func extendPointerSelection(to offset: Int) {
        guard let anchor = pointerAnchor else { return }
        setScalarSelection(.init(location: min(anchor, offset), length: abs(anchor - offset)),
                          affinity: offset < anchor ? .upstream : .downstream)
        scrollRangeToVisible(.init(location: offset, length: 0))
    }

    override func mouseDragged(with event: NSEvent) {
        guard pointerAnchor != nil else { super.mouseDragged(with: event); return }
        _ = autoscroll(with: event)
        extendPointerSelection(to: characterIndexForInsertion(at: convert(event.locationInWindow, from: nil)))
    }

    override func mouseUp(with event: NSEvent) {
        guard pointerAnchor != nil else { super.mouseUp(with: event); return }
        pointerAnchor = nil
    }

    override func insertText(_ input: Any, replacementRange: NSRange) {
        if compositionKeyResult != nil { compositionKeyResult = .committed }
        guard let logical = scalarSelection else { super.insertText(input, replacementRange: replacementRange); return }
        let range = replacementRange.location == NSNotFound ? logical : replacementRange
        let previousLength = string.utf16.count
        clearScalarSelectionForInput()
        super.insertText(input, replacementRange: range)
        if let inserted = (input as? NSAttributedString)?.string ?? (input as? String),
           string.utf16.count == previousLength - range.length + inserted.utf16.count {
            setScalarSelection(NSRange(location: range.location + inserted.utf16.count, length: 0), affinity: .downstream)
        }
    }

    func beginTrackingHistory() {
        if history == nil {
            history = waal_email_history_new()
            NotificationCenter.default.addObserver(self, selector: #selector(selectionChanged),
                name: NSTextView.didChangeSelectionNotification, object: self)
        }
        allowsUndo = false
        trackingHistory = true
        selectionChanged()
    }

    func discardHistory() {
        trackingHistory = false
        NotificationCenter.default.removeObserver(self, name: NSTextView.didChangeSelectionNotification, object: self)
        waal_email_history_free(history)
        history = nil
    }
    deinit { waal_email_history_free(history) }

    @objc private func selectionChanged() { _ = step(UInt8(ascii: "f")) }
    override func didChangeText() {
        super.didChangeText()
        selectionChanged()
    }

    private func step(_ operation: UInt8) -> Bool {
        let range = selectedRange()
        guard trackingHistory, let history, range.location != NSNotFound else { return false }
        let buffer = Array(string.utf8)
        let reply = buffer.withUnsafeBufferPointer {
            waal_email_history_step(history, operation, ProcessInfo.processInfo.systemUptime,
                                    $0.baseAddress, $0.count, range.location, range.length,
                                    range.length > 0 && selectionAffinity == .upstream)
        }
        guard let reply else { return false }
        defer { waal_email_history_free_reply(reply) }
        if operation == UInt8(ascii: "u") || operation == UInt8(ascii: "r") {
            struct Restored: Decodable { let text: String; let start: Int; let length: Int; let backward: Bool }
            let data = Data(bytes: reply, count: strlen(reply))
            guard let restored = try? JSONDecoder().decode(Restored.self, from: data) else { return false }
            trackingHistory = false
            string = restored.text
            setScalarSelection(NSRange(location: restored.start, length: restored.length),
                              affinity: restored.backward ? .upstream : .downstream)
            didChangeText()
            trackingHistory = true
        }
        return true
    }

    @objc(undo:) private func undoEdit(_ sender: Any?) { _ = step(UInt8(ascii: "u")) }
    @objc(redo:) private func redoEdit(_ sender: Any?) { _ = step(UInt8(ascii: "r")) }

    override func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(undoEdit(_:)): return step(UInt8(ascii: "U"))
        case #selector(redoEdit(_:)): return step(UInt8(ascii: "R"))
        case #selector(copy(_:)), #selector(cut(_:)): return selectedRange().length > 0
        default: return super.validateMenuItem(item)
        }
    }

    func handleEditingCommand(_ event: NSEvent) -> Bool {
        guard !hasMarkedText() else { return false }
        switch event.nativeCommandKey {
        case UInt8(ascii: "a"): selectAll(nil)
        case UInt8(ascii: "c"): copy(nil)
        case UInt8(ascii: "x"): cut(nil)
        case UInt8(ascii: "v"): paste(nil)
        case UInt8(ascii: "z") where !event.modifierFlags.contains(.shift): undoEdit(nil)
        case UInt8(ascii: "z"), UInt8(ascii: "y"): redoEdit(nil)
        default: return false
        }
        return true
    }

    override func resignFirstResponder() -> Bool {
        let selection = selectedRange()
        let affinity = selectionAffinity
        selectionChanged()
        trackingHistory = false
        guard super.resignFirstResponder() else { trackingHistory = true; return false }
        pointerAnchor = nil
        previousSelection = selection
        previousAffinity = affinity
        return true
    }

    override func readSelection(from board: NSPasteboard) -> Bool {
        readSelection(from: board, type: .string)
    }

    override func writeSelection(to board: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        let range = selectedRange()
        guard type == .string, range.length > 0 else { return false }
        return board.setString((string as NSString).substring(with: range), forType: .string)
    }

    override func copy(_ sender: Any?) {
        guard selectedRange().length > 0 else { return }
        NSPasteboard.general.clearContents()
        _ = writeSelection(to: .general, type: .string)
    }

    override func cut(_ sender: Any?) {
        let range = selectedRange()
        guard range.length > 0 else { return }
        copy(sender)
        deleteEmailRange(range)
    }

    override func readSelection(from board: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard let value = board.string(forType: .string) else { return false }
        if !value.isEmpty {
            // egui-winit normalizes Windows clipboard line endings before the
            // single-line editor replaces each remaining line break.
            let line = value.replacingOccurrences(of: "\r\n", with: "\n")
                            .replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " ")
            insertText(line, replacementRange: selectedRange())
        }
        return true
    }

    override func keyDown(with event: NSEvent) {
        if handleEditingCommand(event) { return }
        if !hasMarkedText(), handleMovement(event) || handleDeletion(event) { return }
        if [36, 76].contains(event.keyCode), !hasMarkedText() {
            if event.modifierFlags.intersection([.command, .control]).isEmpty { window?.makeFirstResponder(nil) }
            return
        }
        // AppKit also binds Control-D and Control-T to destructive edits.
        // egui accepts only the control-letter commands handled above.
        if !hasMarkedText(), event.nativeControlLetter != nil { return }
        super.keyDown(with: event)
    }

    private func handleMovement(_ event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection([.command, .control, .option, .shift])
        let range = selectedRange()
        let active = selectionAffinity == .upstream ? range.location : NSMaxRange(range)
        let anchor = selectionAffinity == .upstream ? NSMaxRange(range) : range.location
        let end = string.utf16.count
        let target: Int
        if flags.contains(.control) && !flags.contains(.shift) {
            // egui gives the macOS Emacs bindings priority over arrow keys.
            switch event.nativeControlLetter {
            case "a", "p": target = 0
            case "e", "n": target = end
            case "b": target = cursorBoundary(from: active, forward: false, word: false)
            case "f": target = cursorBoundary(from: active, forward: true, word: false)
            default:
                guard [115, 119, 123, 124, 125, 126].contains(event.keyCode) else { return false }
                target = active
            }
        } else {
            switch event.keyCode {
            case 115, 126: target = 0   // Home, Up
            case 119, 125: target = end // End, Down
            case 123, 124:
                let forward = event.keyCode == 124
                if flags.isEmpty && range.length > 0 {
                    target = forward ? NSMaxRange(range) : range.location
                } else if !flags.intersection([.option, .control]).isEmpty {
                    target = cursorBoundary(from: active, forward: forward, word: true)
                } else if flags.contains(.command) {
                    target = forward ? end : 0
                } else {
                    target = cursorBoundary(from: active, forward: forward, word: false)
                }
            default: return false
            }
        }
        let fixed = flags.contains(.shift) ? anchor : target
        let next = NSRange(location: min(fixed, target), length: abs(fixed - target))
        setScalarSelection(next, affinity: target < fixed ? .upstream : .downstream)
        scrollRangeToVisible(NSRange(location: target, length: 0))
        return true
    }

    // NSTextView groups a dotted domain and composed characters differently
    // from the Rust Email field. Keep normal AppKit input and IME handling for
    // typing; replace only the range selected by a deletion command.
    private func handleDeletion(_ event: NSEvent) -> Bool {
        let flags = event.modifierFlags
        let letter = event.nativeControlLetter
        if letter == "h" {
            let range = selectedRange()
            let active = selectionAffinity == .upstream ? range.location : NSMaxRange(range)
            let previous = cursorBoundary(from: active, forward: false, word: false)
            deleteEmailRange(NSRange(location: previous, length: active - previous))
            setScalarSelection(.init(location: previous, length: 0), affinity: .downstream)
            return true
        }
        let forward: Bool
        switch (event.keyCode, letter) {
        case (51, _), (_, "w"), (_, "u"): forward = false
        case (117, _), (_, "k"): forward = true
        default: return false
        }
        let selection = selectedRange()
        let edge = forward ? NSMaxRange(selection) : selection.location
        let other: Int
        if flags.contains(.command) || letter == "u" || letter == "k" {
            other = forward ? string.utf16.count : 0
        } else if selection.length > 0 {
            other = edge
        } else {
            let word = flags.contains(.option) || flags.contains(.control)
            other = cursorBoundary(from: edge, forward: forward, word: word)
        }
        let start = min(selection.location, other)
        let range = NSRange(location: start, length: max(NSMaxRange(selection), other) - start)
        deleteEmailRange(range)
        return true
    }

    private func deleteEmailRange(_ range: NSRange) {
        if range.length > 0, shouldChangeText(in: range, replacementString: "") {
            textStorage?.replaceCharacters(in: range, with: "")
            setScalarSelection(NSRange(location: range.location, length: 0), affinity: .downstream)
            didChangeText()
        }
    }

    // Composition can consume Tab or Escape to navigate or dismiss candidates.
    // A doCommand callback means the input method handed the key back to the app.
    fileprivate func inputMethodHandled(_ event: NSEvent) -> Bool {
        compositionKeyResult = .handling
        defer { compositionKeyResult = nil }
        return inputContext?.handleEvent(event) == true && compositionKeyResult != .command
    }

    override func doCommand(by selector: Selector) {
        if compositionKeyResult != nil {
            // AppKit may also send a command for the same key that committed text.
            if compositionKeyResult != .committed { compositionKeyResult = .command }
            return
        }
        if !hasMarkedText(), selector == #selector(insertNewline(_:)) || selector == #selector(insertNewlineIgnoringFieldEditor(_:)) {
            window?.makeFirstResponder(nil)
        } else {
            super.doCommand(by: selector)
        }
    }
}

// Observe completed clicks throughout the form without intercepting text selection
// or the target control's own action.
final class AccountEditorClickObserver: NSGestureRecognizer {
    var clicked: ((NSEvent, NSView?) -> Void)?
    private weak var pressTarget: NSView?
    private var click = NativePointerClick()
    private var button: Int?

    private func begin(_ event: NSEvent) {
        guard let view else { return }
        button = event.buttonNumber
        if let root = view.window?.contentView {
            pressTarget = root.hitTest(root.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow)
        }
        click.begin(event, in: view)
    }

    private func drag(_ event: NSEvent) {
        guard let view, button == event.buttonNumber else { return }
        _ = click.track(event, in: view)
    }

    private func end(_ event: NSEvent) {
        guard let view, button == event.buttonNumber else { return }
        button = nil
        if click.finish(event, in: view) { clicked?(event, pressTarget) }
        pressTarget = nil
        state = .failed
    }

    override func reset() {
        super.reset()
        button = nil
        pressTarget = nil
        click = NativePointerClick()
    }

    override func canPrevent(_ preventedGestureRecognizer: NSGestureRecognizer) -> Bool { false }
    override func canBePrevented(by preventingGestureRecognizer: NSGestureRecognizer) -> Bool { false }
    // Native label selection consumes these events before AppKit's recognizers.
    func observeSecondarySelection(_ event: NSEvent) {
        switch event.type {
        case .rightMouseDown, .otherMouseDown: begin(event)
        case .rightMouseDragged, .otherMouseDragged: drag(event)
        case .rightMouseUp, .otherMouseUp: end(event)
        default: break
        }
    }
    override func mouseDown(with event: NSEvent) { begin(event) }
    override func rightMouseDown(with event: NSEvent) { begin(event) }
    override func otherMouseDown(with event: NSEvent) { begin(event) }
    override func mouseDragged(with event: NSEvent) { drag(event) }
    override func rightMouseDragged(with event: NSEvent) { drag(event) }
    override func otherMouseDragged(with event: NSEvent) { drag(event) }
    override func mouseUp(with event: NSEvent) { end(event) }
    override func rightMouseUp(with event: NSEvent) { end(event) }
    override func otherMouseUp(with event: NSEvent) { end(event) }
}

final class AccountEditorWindow: NSWindow {
    private let scrollDrag = NativeScrollDrag()
    private let clickFocus = NativeClickFocus()
    private let labelDrag = NativeLabelDragSelection()
    weak var formClicks: AccountEditorClickObserver?
    private var emailButton: Int?
    var handleEscape: ((NSEvent) -> Bool)?
    var focusChanged: (() -> Void)?
    @discardableResult override func makeFirstResponder(_ responder: NSResponder?) -> Bool {
        let changed = super.makeFirstResponder(responder)
        if changed { focusChanged?() }
        return changed
    }
    override func fieldEditor(_ createFlag: Bool, for object: Any?) -> NSText? {
        let email = (object as? AccountEmailField) ?? ((object as? NSCell)?.controlView as? AccountEmailField)
        return email?.editor ?? labelDrag.fieldEditor(for: object, create: createFlag) ?? super.fieldEditor(createFlag, for: object)
    }
    private func composingEmail(for event: NSEvent) -> AccountEmailEditor? {
        guard event.type == .keyDown, event.keyCode == 48 || event.keyCode == 53,
              let editor = firstResponder as? AccountEmailEditor, editor.hasMarkedText() else { return nil }
        return editor
    }
    private func trackSecondaryEmail(_ event: NSEvent) -> Bool {
        switch event.type {
        case .rightMouseDown, .otherMouseDown:
            emailButton = nil
            guard event.type == .rightMouseDown || event.buttonNumber == 2,
                  let root = contentView else { return false }
            let hit = root.hitTest(root.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow)
            let field = hit as? AccountEmailField ?? (hit as? AccountEmailEditor)?.delegate as? AccountEmailField
            guard let field, !field.editor.hasMarkedText(),
                  firstResponder === field.editor || makeFirstResponder(field) else { return false }
            emailButton = event.buttonNumber
            field.editor.beginPointerSelection(with: event)
        case .rightMouseDragged, .otherMouseDragged, .rightMouseUp, .otherMouseUp:
            guard emailButton == event.buttonNumber, let editor = firstResponder as? AccountEmailEditor else { return false }
            if event.type == .rightMouseUp || event.type == .otherMouseUp {
                emailButton = nil
                editor.mouseUp(with: event)
            } else { editor.mouseDragged(with: event) }
        default: return false
        }
        return true
    }

    func trackTextSelection(_ event: NSEvent, dispatch: () -> Void) -> Bool {
        guard labelDrag.track(event, in: self, dispatch: dispatch) || trackSecondaryEmail(event) else { return false }
        formClicks?.observeSecondarySelection(event)
        return true
    }
    override func sendEvent(_ event: NSEvent) {
        if NativeChoiceButton.handlePopupEvent(event, in: self) { return }
        scrollDrag.track(event, in: self)
        clickFocus.track(event, in: self)
        if composingEmail(for: event)?.inputMethodHandled(event) == true { return }
        if handleEscape?(event) == true { return }
        // The append-only password editor deletes on Backspace/Delete. Cocoa
        // can translate other keys (e.g. Control-H) into the same selector.
        if event.type == .keyDown, event.nativeControlLetter != nil,
           let text = firstResponder as? NSTextView, text.delegate is WAALPasswordField,
           !text.hasMarkedText() { return }
        if trackTextSelection(event, dispatch: { super.sendEvent(event) }) { return }
        if NativeNavigationControl.handleKey(event, in: self) { return }
        if !activateFocusedButton(with: event) { super.sendEvent(event) }
    }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if NativeChoiceButton.handlePopupEvent(event, in: self) { return true }
        if composingEmail(for: event) != nil { return false }
        return handleEscape?(event) == true || (firstResponder as? AccountEmailEditor)?.handleEditingCommand(event) == true
            || NativeZoom.handle(event) || super.performKeyEquivalent(with: event)
    }
}

final class AccountDraftEditor: NSWindowController, NSWindowDelegate, NSTextFieldDelegate {
    private static let labelWidth: CGFloat = 100
    private static let fieldSpacing: CGFloat = 8
    private weak var accountList: AccountsController?
    private let original: [String: Any]?
    private var draft: AccountRecord
    private let email = AccountEmailField()
    private let password = NativePasswordField()
    private let reveal = PasswordRevealButton()
    private let devices = NativeChoiceButton()
    private let deviceTitle = NSMenuItem()
    private let refreshDeviceItem = NSMenuItem(title: "Refresh devices", action: nil, keyEquivalent: "")
    private let refreshDeviceButton = NativeClickButton()
    private let clearDeviceItem = NSMenuItem(title: "Clear selection", action: nil, keyEquivalent: "")
    private let address = label("", color: muted)
    private let reconnect = NativeSwitch()
    private let movement = NativeSwitch()
    private let iPhone = NativeSwitch()
    private let permission = NativeActionButton()
    private let permissionHint = NSTextField(wrappingLabelWithString: "")
    private let permissionFailure = NSTextField(wrappingLabelWithString:
        "Open Privacy & Security → Screen & System Audio Recording in System Settings.")
    private let shortcut = ShortcutButton()
    private let shortcutNote = NSTextField(wrappingLabelWithString: "")
    private let feedback = NSTextField(wrappingLabelWithString: "")
    private let importNote = NSTextField(wrappingLabelWithString: "")
    private let proposedAddress = NSTextField(wrappingLabelWithString: "")
    private let useAddress = NativeActionButton()
    private let dismissAddress = NativeActionButton()
    private let body = NSStackView()
    private let formScroll = NativeVerticalScrollView()
    private let formDocument = TopDownView()
    private let saveButton = AccountFormButton()
    private let cancelButton = AccountFormButton()
    private var reconnectRow: NSView!
    private var movementRow: NSView!
    private var importActions: NSView!
    private let importDetails = NSStackView()
    private let shortcutDetails = NSStackView()
    private var needsConfirmation: String?
    private var lookupID: String?
    private var deviceChoices: (items: [[String: Any]], notices: [String], succeeded: Bool)?
    private var loadingDevices = false
    var isNew: Bool { original == nil }
    var accountID: String { draft.id }
    private var closed = false
    // AppKit can deliver actions from retained controls of an ordered-out window.
    private var acceptsActions: Bool { !closed && window?.contentView?.isHidden == false }
    private var removingDockWindow = false
    private var permissionObserver: NSObjectProtocol?
    private var permissionRetry: Timer?
    private var permissionGeneration = 0
    private var helpBubble: AccountHelpPopover?
    private weak var helpAnchor: AccountInfoButton?
    private lazy var deviceInfo = info("VM device", .vmDevice(singleAccount: true))
    private let revealLabel = PasswordReveal()
    private var editorIsKey = false
    private var passwordRevealed = false

    init(_ account: AccountRecord, existing: Bool, owner: AccountsController, focusDevice: Bool = false) {
        original = existing ? account.fields : nil
        draft = account
        accountList = owner
        let window = AccountEditorWindow(contentRect: NSRect(x: 0, y: 0, width: 480, height: 450),
                              styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        window.colorSpace = .sRGB
        window.title = existing ? "Edit Account" : "Add Account"
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.appearance = NSAppearance(named: .aqua)
        window.backgroundColor = NativeTheme.surface
        window.handleEscape = { [weak self] event in self?.handleEscape(event) == true }
        let content = NSView(frame: NSRect(x: 0, y: 0, width: 480, height: 450))
        window.contentView = NativeZoomHost(content: content)
        let clicks = AccountEditorClickObserver(target: nil, action: nil)
        clicks.clicked = { [weak self] event, target in self?.completedClick(event, pressTarget: target) }
        content.addGestureRecognizer(clicks)
        window.formClicks = clicks
        NotificationCenter.default.addObserver(self, selector: #selector(zoomChanged),
                                               name: NativeZoom.didChange, object: nil)
        body.orientation = .vertical
        body.alignment = .leading
        body.spacing = 8
        body.translatesAutoresizingMaskIntoConstraints = false
        formScroll.frame = content.bounds
        formScroll.autoresizingMask = [.width, .height]
        formScroll.scrollerStyle = .overlay
        formScroll.autohidesScrollers = true
        formScroll.drawsBackground = false
        content.addSubview(formScroll)
        roundView(formDocument, color: NativeTheme.surface, radius: 0)
        formDocument.frame = content.bounds
        formScroll.documentView = formDocument
        formScroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(positionHelp),
            name: NSView.boundsDidChangeNotification, object: formScroll.contentView)
        formDocument.addSubview(body)
        NSLayoutConstraint.activate([
            body.leadingAnchor.constraint(equalTo: formDocument.leadingAnchor, constant: 9),
            body.topAnchor.constraint(equalTo: formDocument.topAnchor, constant: 9),
            body.trailingAnchor.constraint(equalTo: formDocument.trailingAnchor, constant: -9)
        ])
        email.stringValue = account.email
        email.placeholderString = "user@domain.com"
        email.setNativeAccessibilityLabel("Email")
        email.font = NativeTheme.font(14)
        password.font = NativeTheme.font(14)
        email.textColor = textColor
        password.textColor = textColor
        password.placeholderString = existing ? "Leave blank to keep saved password" : "Password"
        password.setNativeAccessibilityLabel("Password")
        password.delegate = self
        reveal.setButtonType(.toggle)
        reveal.isBordered = false
        setPasswordRevealed(false)
        reveal.target = self
        reveal.action = #selector(toggleReveal)
        let emailGroup = AccountInputSurface(email)
        emailGroup.addSubview(email)
        email.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            email.leadingAnchor.constraint(equalTo: emailGroup.leadingAnchor, constant: 12),
            email.trailingAnchor.constraint(equalTo: emailGroup.trailingAnchor, constant: -10),
            email.centerYAnchor.constraint(equalTo: emailGroup.centerYAnchor),
            emailGroup.heightAnchor.constraint(equalToConstant: 28)
        ])
        let passwordGroup = AccountInputSurface(password)
        window.focusChanged = { [weak emailGroup, weak passwordGroup] in
            emailGroup?.updateFocus()
            passwordGroup?.updateFocus()
        }
        for view in [password, revealLabel, reveal] { passwordGroup.addSubview(view); view.translatesAutoresizingMaskIntoConstraints = false }
        revealLabel.isHidden = true
        revealLabel.field = password
        NSLayoutConstraint.activate([
            password.topAnchor.constraint(equalTo: passwordGroup.topAnchor),
            password.leadingAnchor.constraint(equalTo: passwordGroup.leadingAnchor, constant: 10),
            password.trailingAnchor.constraint(equalTo: passwordGroup.trailingAnchor),
            password.bottomAnchor.constraint(equalTo: passwordGroup.bottomAnchor),
            passwordGroup.heightAnchor.constraint(equalToConstant: 28),
            reveal.widthAnchor.constraint(equalToConstant: CGFloat(WAALPasswordRevealWidth)),
            reveal.trailingAnchor.constraint(equalTo: passwordGroup.trailingAnchor),
            reveal.topAnchor.constraint(equalTo: passwordGroup.topAnchor),
            reveal.bottomAnchor.constraint(equalTo: passwordGroup.bottomAnchor),
            revealLabel.leadingAnchor.constraint(equalTo: password.leadingAnchor, constant: 2),
            revealLabel.trailingAnchor.constraint(equalTo: reveal.leadingAnchor, constant: -3),
            revealLabel.centerYAnchor.constraint(equalTo: password.centerYAnchor),
            revealLabel.heightAnchor.constraint(equalTo: password.heightAnchor, constant: -4)
        ])
        card("SIGN-IN", [row("Email", emailGroup, labelFor: email), row("Password", passwordGroup, labelFor: password)])

        devices.setNativeAccessibilityLabel("VM device")
        devices.popupHost = content
        devices.popupToolbarTags = [-1, -2]
        devices.popupWillOpen = { [weak self] in self?.deviceMenuWillOpen() }
        NotificationCenter.default.addObserver(self, selector: #selector(deviceMenuWillOpen),
            name: NSPopUpButton.willPopUpNotification, object: devices)
        devices.target = self
        devices.action = #selector(deviceChanged)
        configureDeviceMenu()
        reconnect.state = (account.fields["reconnect_locked_vm"] as? Bool ?? true) ? .on : .off
        movement.state = (account.fields["move_mouse_in_vm"] as? Bool ?? false) ? .on : .off
        iPhone.state = (account.fields["iphone_authenticator_enabled"] as? Bool ?? false) ? .on : .off
        reconnect.target = self
        reconnect.action = #selector(reconnectChanged)
        reconnectRow = switchRow("Reconnect when locked", reconnect,
            hint: "Reconnect this desktop when Windows shows the password screen.",
            AccountHelp(summary: "AutoLogin closes and reopens the VM when it detects the Windows password screen.",
                        sections: [("When it runs", "Monitor can check a window behind other apps on the current desktop. A full-screen VM must be in front. Reconnecting brings Windows App forward.")]))
        movementRow = switchRow("Move mouse in VM", movement,
            hint: "Move the pointer in the selected VM every 4 minutes.",
            AccountHelp(summary: "Monitor moves the pointer in this VM every 4 minutes without switching windows.",
                        sections: [("Which window", "AutoLogin matches the window to your selected VM device until the window closes.")]))
        permission.title = "Open System Settings…"
        permission.applyStyle(.secondary)
        permission.target = self
        permission.action = #selector(openPermissionSettings)
        permission.isHidden = true
        for note in [permissionHint, permissionFailure, shortcutNote] {
            note.font = NativeTheme.font(12.5)
            note.textColor = muted
            note.isHidden = true
        }
        for note in [permissionHint, permissionFailure, shortcutNote, feedback, importNote] {
            note.isSelectable = true
            note.focusRingType = .none
        }
        proposedAddress.font = NativeTheme.monospace(15.75)
        proposedAddress.isSelectable = true
        proposedAddress.isHidden = true
        importNote.font = NativeTheme.font(12.5); importNote.textColor = muted
        importNote.isHidden = true
        useAddress.title = "Use this address"; useAddress.applyStyle(.secondary)
        useAddress.target = self; useAddress.action = #selector(acceptAddress)
        dismissAddress.title = "Dismiss"; dismissAddress.applyStyle(.secondary)
        dismissAddress.target = self; dismissAddress.action = #selector(declineAddress)
        importActions = NSStackView(views: [useAddress, dismissAddress])
        importActions.isHidden = true
        configureFieldNote(importDetails, views: [importNote, proposedAddress, importActions])
        importActions.widthAnchor.constraint(lessThanOrEqualTo: importDetails.widthAnchor,
            constant: -Self.labelWidth - Self.fieldSpacing).isActive = true
        configureFieldNote(shortcutDetails, views: [shortcutNote])
        let clear = AccountFormButton(title: "Clear", target: self, action: #selector(clearShortcut))
        clear.applyStyle(.secondary)
        shortcut.applyStyle(.secondary)
        clear.toolTip = "Remove this desktop shortcut."
        shortcut.onChange = { [weak clear] binding in clear?.isHidden = binding == nil }
        shortcut.onFeedback = { [weak self] message, invalid in
            guard let self else { return }
            self.shortcutNote.stringValue = message
            self.shortcutNote.textColor = invalid ? NativeTheme.danger : muted
            self.shortcutNote.isHidden = message.isEmpty
            self.resize()
        }
        shortcut.validate = { [weak self] candidate in
            guard let self else { throw NativeFailure("The account editor closed.") }
            var fields = self.draft.fields
            fields["desktop_shortcut"] = candidate
            try self.validate("shortcut", fields: fields)
        }
        shortcut.binding = account.fields["desktop_shortcut"] as? [String: Any]
        let shortcutControls = NSStackView(views: [shortcut, clear])
        shortcutControls.spacing = Self.fieldSpacing
        shortcutControls.distribution = .fill
        shortcut.setContentHuggingPriority(.defaultLow, for: .horizontal)
        NSLayoutConstraint.activate([
            clear.widthAnchor.constraint(equalToConstant: 60),
            clear.heightAnchor.constraint(equalToConstant: 28),
            shortcut.heightAnchor.constraint(equalToConstant: 28)
        ])
        let separator = NSBox()
        separator.boxType = .separator
        updateDeviceHelp(accountCount: owner.count)
        let addressBackground = NSView()
        roundView(addressBackground, color: NativeTheme.surface, radius: 7)
        address.translatesAutoresizingMaskIntoConstraints = false
        addressBackground.addSubview(address)
        NSLayoutConstraint.activate([
            address.leadingAnchor.constraint(equalTo: addressBackground.leadingAnchor, constant: 12),
            address.trailingAnchor.constraint(equalTo: addressBackground.trailingAnchor, constant: -10),
            address.centerYAnchor.constraint(equalTo: addressBackground.centerYAnchor),
            addressBackground.heightAnchor.constraint(equalToConstant: 28)
        ])
        card("CONNECTION", [
            row("VM device", devices, infoButton: deviceInfo),
            row("Remote PC", addressBackground, labelFor: address), importDetails, reconnectRow, permissionHint,
            permission, permissionFailure, movementRow, separator, row("Open desktop", shortcutControls, labelFor: shortcut), shortcutDetails
        ])
        card("2FA", [switchRow("Use iPhone", iPhone, hint: "Use the iPhone selected in Settings for this account.",
            AccountHelp(summary: "AutoLogin enters the Microsoft Authenticator number on your iPhone over Wi-Fi.", sections: [
                ("On your iPhone", "Keep it unlocked. Use Face ID if prompted."),
                ("Device", "Choose your iPhone in Settings → 2FA → Devices.")
            ]))])
        feedback.font = NativeTheme.font(14); feedback.textColor = NativeTheme.danger
        feedback.isHidden = true
        body.addArrangedSubview(feedback)
        feedback.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
        saveButton.title = "Save"; saveButton.target = self; saveButton.action = #selector(save)
        saveButton.bezelStyle = .rounded
        saveButton.applyStyle(.primary)
        cancelButton.title = "Cancel"; cancelButton.target = self; cancelButton.action = #selector(cancel)
        cancelButton.applyStyle(.secondary)
        let buttons = NSStackView(views: [saveButton, cancelButton, NSView()])
        buttons.userInterfaceLayoutDirection = .rightToLeft
        for button in [saveButton, cancelButton] {
            button.widthAnchor.constraint(equalToConstant: 82).isActive = true
            button.heightAnchor.constraint(equalToConstant: 30).isActive = true
        }
        body.addArrangedSubview(buttons)
        buttons.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
        buildDeviceMenu()
        updateDeviceRows()
        window.center()
        window.initialFirstResponder = focusDevice ? devices : nil
    }

    required init?(coder: NSCoder) { fatalError("Use init(_:existing:owner:)") }

    func didOpen() {
        // Only Enter on an unlinked account asks for a focused field. AppKit
        // otherwise selects the email on presentation and typing replaces it.
        window?.makeFirstResponder(window?.initialFirstResponder === devices ? devices : nil)
        checkPermission(request: false)
        lookupAddress()
        permissionObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: NSApp, queue: .main
        ) { [weak self] _ in self?.checkPermission(request: false) }
    }

    private func switchRow(_ title: String, _ control: NativeSwitch, hint: String, _ details: AccountHelp) -> NSView {
        let text = label(title)
        control.controlSize = .small
        control.setAccessibilityLabel(title)
        control.toolTip = hint
        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        control.setContentHuggingPriority(.required, for: .horizontal)
        let row = NSStackView(views: [control, spacer, self.info(title, details), text])
        row.userInterfaceLayoutDirection = .rightToLeft
        row.spacing = 4
        return row
    }

    private func info(_ title: String, _ help: AccountHelp) -> AccountInfoButton {
        let button = AccountInfoButton(title: title, help: help)
        NSLayoutConstraint.activate([
            button.widthAnchor.constraint(equalToConstant: 24),
            button.heightAnchor.constraint(equalToConstant: 28)
        ])
        button.execute = { [weak self, weak button] in
            guard let self, !self.closed, let button, !button.isHiddenOrHasHiddenAncestor else { return }
            let wasOpen = self.helpAnchor === button
            self.closeHelp()
            guard !wasOpen, let surface = self.formScroll.superview else { return }
            let bubble = AccountHelpPopover(title: title, help: button.help)
            surface.addSubview(bubble)
            self.helpBubble = bubble
            self.helpAnchor = button
            button.showingHelp = true
            self.positionHelp()
        }
        return button
    }

    @objc private func positionHelp() {
        guard let bubble = helpBubble, let surface = bubble.superview, let button = helpAnchor else { return }
        let anchor = button.convert(button.bounds, to: surface)
        let size = bubble.fit(in: surface.bounds.size)
        let y = anchor.minY >= size.height + 4 ? anchor.minY - size.height - 4 : anchor.maxY + 4
        bubble.frame = NSRect(x: max(0, min(anchor.minX, surface.bounds.maxX - size.width)),
                              y: max(0, min(y, surface.bounds.maxY - size.height)),
                              width: size.width, height: size.height)
    }

    private func closeHelp() {
        helpAnchor?.showingHelp = false
        helpAnchor = nil
        helpBubble?.removeFromSuperview()
        helpBubble = nil
    }

    private func handleEscape(_ event: NSEvent) -> Bool {
        guard acceptsActions, event.type == .keyDown, event.keyCode == 53 else { return false }
        if shortcut.isRecording { shortcut.stopRecording(); return true }
        if helpBubble != nil { closeHelp(); return true }
        guard event.modifierFlags.intersection([.control, .command]).isEmpty else { return false }
        close()
        return true
    }

    private func completedClick(_ event: NSEvent, pressTarget: NSView?) {
        guard !closed else { return }
        func contains(_ view: NSView) -> Bool {
            view.bounds.contains(view.convert(event.locationInWindow, from: nil))
        }
        if shortcut.isRecording && (pressTarget !== shortcut || helpBubble.map(contains) == true) { shortcut.stopRecording() }
        guard let bubble = helpBubble, let anchor = helpAnchor, !contains(bubble) else { return }
        // A primary click on the anchor toggles the popup in the button action.
        if event.type != .leftMouseUp || pressTarget !== anchor { closeHelp() }
    }

    func updateDeviceHelp(accountCount: Int) {
        deviceInfo.help = .vmDevice(singleAccount: accountCount + (isNew ? 1 : 0) <= 1)
        if helpAnchor === deviceInfo {
            helpBubble?.updateBodies(deviceInfo.help)
            positionHelp()
        }
    }

    private func row(_ title: String, _ field: NSView, infoButton: NSView? = nil, labelFor control: NSControl? = nil) -> NSView {
        let caption = label(title)
        if let control = control ?? (field as? NSControl) {
            let accessibleCaption = NSAccessibility.unignoredDescendant(of: caption)
            control.setAccessibilityTitleUIElement(accessibleCaption)
            control.cell?.setAccessibilityTitleUIElement(accessibleCaption)
        }
        let names = NSStackView(views: [caption] + (infoButton.map { [$0] } ?? []))
        names.spacing = 4
        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        spacer.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        caption.setContentCompressionResistancePriority(.required, for: .horizontal)
        names.addArrangedSubview(spacer)
        if let infoButton {
            caption.setContentHuggingPriority(.required, for: .horizontal)
            names.setCustomSpacing(3, after: caption)
            names.setCustomSpacing(0, after: infoButton)
        } else {
            names.setCustomSpacing(0, after: caption)
        }
        names.widthAnchor.constraint(equalToConstant: Self.labelWidth).isActive = true
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let row = NSStackView(views: [names, field])
        row.distribution = .fill
        row.spacing = Self.fieldSpacing
        return row
    }

    private func card(_ title: String, _ contents: [NSView]) {
        let stack = NSStackView(views: [sectionHeading(title)] + contents)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.edgeInsets = NSEdgeInsets(top: 9, left: 9, bottom: 9, right: 9)
        roundView(stack, color: .white, radius: 10, bordered: true)
        body.addArrangedSubview(stack)
        stack.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
        for view in contents where !(view is NSButton) {
            view.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -18).isActive = true
        }
    }

    // Import and shortcut feedback belong to the field column.
    private func configureFieldNote(_ stack: NSStackView, views: [NSView]) {
        let indent = Self.labelWidth + Self.fieldSpacing
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 4
        stack.edgeInsets = NSEdgeInsets(top: 0, left: indent, bottom: 0, right: 0)
        for view in views {
            stack.addArrangedSubview(view)
            if view is NSTextField {
                view.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -indent).isActive = true
            }
        }
    }

    @objc private func deviceMenuWillOpen() {
        closeHelp()
        if deviceChoices == nil { refreshDevices() }
    }

    @objc private func refreshDevices() {
        guard acceptsActions, !loadingDevices else { return }
        loadingDevices = true
        deviceChoices = nil
        buildDeviceMenu()
        NativeCore.request(["op": "accounts.devices"]) { [weak self] result in
            guard let self, !self.closed else { return }
            self.loadingDevices = false
            switch result {
            case .failure(let error): self.deviceChoices = ([], [error.localizedDescription], false)
            case .success(let reply):
                let open = (reply["open"] as? [[String: Any]] ?? []).map { $0.merging(["group": "Open windows"]) { _, v in v } }
                let saved = (reply["saved"] as? [[String: Any]] ?? []).map { $0.merging(["group": "Saved desktops"]) { _, v in v } }
                self.deviceChoices = (open + saved, reply["notices"] as? [String] ?? [], true)
            }
            self.buildDeviceMenu()
        }
    }

    private func configureDeviceMenu() {
        let menu = NSMenu()
        menu.autoenablesItems = false
        devices.menu = menu
        let cell = devices.cell as? NSPopUpButtonCell
        cell?.altersStateOfSelectedItem = false
        cell?.usesItemFromMenu = false

        // Refresh keeps the picker open while discovery replaces its results.
        let row = NSView(frame: NSRect(x: 0, y: 0, width: 155, height: 28))
        refreshDeviceButton.title = refreshDeviceItem.title
        refreshDeviceButton.target = self
        refreshDeviceButton.action = #selector(refreshDevices)
        refreshDeviceButton.frame = row.bounds.insetBy(dx: 8, dy: 2)
        refreshDeviceButton.autoresizingMask = .width
        refreshDeviceButton.bezelStyle = .recessed
        refreshDeviceButton.showsBorderOnlyWhileMouseInside = true
        refreshDeviceButton.alignment = .left
        refreshDeviceButton.image = NativeTheme.icon("refresh", size: 16)
        refreshDeviceButton.imagePosition = .imageLeading
        row.autoresizingMask = .width
        row.addSubview(refreshDeviceButton)
        clearDeviceItem.tag = -2
        refreshDeviceItem.tag = -1
        refreshDeviceItem.view = row
        menu.addItem(refreshDeviceItem)
    }

    private func buildDeviceMenu() {
        guard let menu = devices.menu else { return }
        // Preserve the toolbar item identities while discovery replaces its results.
        while menu.numberOfItems > 1 { menu.removeItem(at: menu.numberOfItems - 1) }
        let selection = draft.profile.isEmpty ? draft.target : draft.target + " · " + draft.profile
        devices.toolTip = draft.linked ? selection : "Choose the desktop to open for this account."
        deviceTitle.title = draft.linked ? selection : "Choose device…"
        refreshDeviceItem.isEnabled = deviceChoices != nil
        refreshDeviceButton.isEnabled = refreshDeviceItem.isEnabled
        if !draft.target.isEmpty || !draft.profile.isEmpty || !draft.host.isEmpty {
            menu.addItem(clearDeviceItem)
        }
        var group = ""
        var selected: NSMenuItem?
        let available = deviceChoices?.items ?? []
        for (index, choice) in available.enumerated() {
            guard let name = choice["name"] as? String, let id = choice["id"] as? String,
                  let title = choice["title"] as? String else { continue }
            let owner = choice["owner"] as? String ?? ""
            let heading = choice["group"] as? String ?? ""
            if heading != group {
                menu.addItem(.separator())
                let item = menu.addItem(withTitle: heading, action: nil, keyEquivalent: "")
                item.isEnabled = false
                group = heading
            }
            let ambiguous = choice["ambiguous"] as? Bool == true
            // NSPopUpButton.addItem(withTitle:) removes duplicate names, which can occur across groups.
            let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
            item.tag = index + 1
            item.isEnabled = !ambiguous
            item.image = NativeTheme.icon("desktop", size: 16)
            item.toolTip = ambiguous ? "Several open windows have this title. Select the intended window in Windows App." : title
            menu.addItem(item)
            if matchesDevice(name: name, id: id, owner: owner) {
                item.state = .on
                if !ambiguous { selected = item }
            }
        }
        var messages = deviceChoices?.notices ?? []
        if loadingDevices { messages = ["Reading Windows App devices…"] }
        else if deviceChoices != nil && available.isEmpty && messages.isEmpty { messages = ["No Windows App desktops found."] }
        for notice in messages {
            let item = NativePopupNote(title: notice, action: nil, keyEquivalent: "")
            item.groupsWithWarnings = deviceChoices?.succeeded == true && deviceChoices?.notices.isEmpty == false
            item.isEnabled = false
            item.toolTip = notice
            menu.addItem(item)
        }
        devices.select(selected)
        if let cell = devices.cell as? NSPopUpButtonCell {
            cell.menuItem = deviceTitle
            cell.setAccessibilityValue(deviceTitle.title)
        }
        devices.setAccessibilityValue(deviceTitle.title)
        devices.reloadPopup()
    }

    // Windows App identifiers and names use the same byte-exact identity as Rust strings.
    private func matchesDevice(name: String, id: String, owner: String) -> Bool {
        draft.target.utf8.elementsEqual(name.utf8)
            && (draft.deviceID.utf8.elementsEqual(id.utf8)
                || (draft.deviceID.isEmpty && draft.profile.utf8.elementsEqual(owner.utf8)))
    }

    @objc private func deviceChanged() {
        guard acceptsActions, let tag = devices.selectedItem?.tag else { return }
        if tag == -1 {
            refreshDevices()
            return
        }
        if tag == -2 {
            shortcut.stopRecording()
            for key in ["vm_target", "vm_profile", "vm_device_id", "remote_pc"] { draft.fields.removeValue(forKey: key) }
        } else if let available = deviceChoices?.items, tag > 0 && tag <= available.count {
            let selected = available[tag-1]
            guard selected["ambiguous"] as? Bool != true, let name = selected["name"] as? String,
                  let id = selected["id"] as? String else { return }
            let owner = selected["owner"] as? String ?? ""
            if let host = selected["remote_pc"] as? String {
                draft.fields["remote_pc"] = host
            } else if !matchesDevice(name: name, id: id, owner: owner) || !draft.profile.utf8.elementsEqual(owner.utf8) {
                draft.fields.removeValue(forKey: "remote_pc")
            }
            draft.fields["vm_target"] = name
            draft.fields["vm_profile"] = owner
            draft.fields["vm_device_id"] = id
        } else { return }
        // Remove the old VM's notice before measuring the form, including when
        // the new device supplies an address and needs no asynchronous lookup.
        cancelLookup()
        buildDeviceMenu()
        updateDeviceRows()
        checkPermission(request: draft.linked && reconnect.state == .on, selection: true)
        lookupAddress()
    }

    private func cancelLookup() {
        if lookupID != nil { waal_native_select_lookup(nil, 0) }
        lookupID = nil
        needsConfirmation = nil
        importNote.isHidden = true
        proposedAddress.isHidden = true
        importActions.isHidden = true
    }

    private func lookupAddress() {
        guard draft.hasDevice, Array(draft.host.utf8).withUnsafeBufferPointer({
            waal_remote_pc_needs_lookup($0.baseAddress, $0.count)
        }) else { return }
        let id = UUID().uuidString.lowercased()
        lookupID = id
        Array(id.utf8).withUnsafeBufferPointer { waal_native_select_lookup($0.baseAddress, $0.count) }
        importNote.stringValue = "Reading the address from Windows App…"
        importNote.textColor = muted
        importNote.isHidden = false
        resize()
        NativeCore.request(["op": "accounts.remotePC", "lookup": id, "account": draft.fields]) { [weak self] result in
            guard let self, !self.closed, self.lookupID == id else { return }
            self.importNote.isHidden = true
            switch result {
            case .failure(let error):
                self.importNote.stringValue = error.localizedDescription
                self.importNote.textColor = NativeTheme.danger
                self.importNote.isHidden = false
            case .success(let reply):
                if !NativeCore.closing, self.window?.isVisible == true, let pid = reply["handoff_pid"] as? Int32, NSWorkspace.shared.frontmostApplication?.processIdentifier == pid {
                    self.window?.makeKeyAndOrderFront(nil)
                    NSApp.activate(ignoringOtherApps: true)
                }
                if let notice = reply["notice"] as? String {
                    self.importNote.stringValue = notice
                    self.importNote.textColor = NativeTheme.danger
                    self.importNote.isHidden = false
                }
                guard let host = reply["remote_pc"] as? String, !host.isEmpty else { self.resize(); return }
                if reply["confirm"] as? Bool == true {
                    self.needsConfirmation = host
                    self.importNote.stringValue = "Windows App already has connection details open. Use this address for this account?"
                    self.importNote.isHidden = false
                    self.proposedAddress.stringValue = host
                    self.proposedAddress.isHidden = false
                    self.importActions.isHidden = false
                } else { self.draft.fields["remote_pc"] = host }
            }
            self.updateDeviceRows()
        }
    }

    @objc private func acceptAddress() {
        guard acceptsActions, let host = needsConfirmation else { return }
        draft.fields["remote_pc"] = host
        declineAddress()
    }
    @objc private func declineAddress() {
        guard acceptsActions, needsConfirmation != nil else { return }
        cancelLookup()
        updateDeviceRows()
    }

    private func updateDeviceRows() {
        address.stringValue = draft.host.isEmpty ? "No address" : draft.host
        address.textColor = draft.host.isEmpty ? muted : textColor
        address.isSelectable = !draft.host.isEmpty
        reconnectRow.isHidden = !draft.linked
        movementRow.isHidden = !draft.hasDevice
        if !draft.linked { showPermission(granted: true) }
        resize()
    }

    @objc private func reconnectChanged() { checkPermission(request: reconnect.state == .on) }
    private func showPermission(granted: Bool, supported: Bool = true) {
        permissionHint.stringValue = supported ? "Allow Screen Recording for Windows App AutoLogin."
                                              : "Automatic reconnect requires macOS 14 or later."
        permissionHint.isHidden = supported && granted
        permission.isHidden = !supported || granted
        reconnect.isEnabled = supported || reconnect.state == .on
        permissionFailure.isHidden = permission.isHidden || accountList?.captureSettingsOpenFailed != true
    }

    private func checkPermission(request: Bool, selection: Bool = false) {
        guard acceptsActions else { return }
        permissionRetry?.invalidate()
        permissionGeneration += 1
        let generation = permissionGeneration
        guard draft.linked else { showPermission(granted: true); resize(); return }
        guard #available(macOS 14, *) else {
            showPermission(granted: false, supported: false)
            resize()
            return
        }
        guard reconnect.state == .on else { showPermission(granted: true); resize(); return }
        let previousDevice = draft.deviceID
        NativeCore.request(["op": "accounts.screenPermission", "request": request, "selection": selection]) { [weak self] result in
            guard let self, !self.closed, self.permissionGeneration == generation, self.reconnect.state == .on, self.draft.linked, self.draft.deviceID == previousDevice,
                  case let .success(reply) = result else { return }
            let supported = reply["supported"] as? Bool ?? true
            self.showPermission(granted: reply["granted"] as? Bool == true, supported: supported)
            if supported {
                self.permissionRetry = Timer.scheduledTimer(withTimeInterval: 2, repeats: false) { [weak self] _ in
                    self?.checkPermission(request: false)
                }
            }
            self.resize()
        }
    }

    @objc private func openPermissionSettings() {
        guard !closed, !permission.isHiddenOrHasHiddenAncestor else { return }
        let opened = waal_open_capture_preferences()
        accountList?.captureSettingsOpenFailed = !opened
        permissionFailure.isHidden = opened
        resize()
    }
    @objc private func zoomChanged() {
        window?.contentView?.needsLayout = true
        resize()
    }

    private func resize() {
        let visible = (window?.screen ?? NSScreen.main)?.visibleFrame.size
        fitContent(in: visible ?? NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude))
    }

    func windowDidChangeScreen(_ notification: Notification) { resize() }

    func fitContent(in visibleScreen: NSSize) {
        guard let window, let content = window.contentView else { return }
        defer { positionHelp() }
        let width = min(ceil(480 * NativeZoom.factor), visibleScreen.width)
        let logicalWidth = width / NativeZoom.factor
        formDocument.setFrameSize(NSSize(width: logicalWidth, height: formDocument.frame.height))
        importDetails.isHidden = importNote.isHidden
        shortcutDetails.isHidden = shortcutNote.isHidden
        for field in [permissionHint, permissionFailure] {
            field.preferredMaxLayoutWidth = max(1, logicalWidth - 36)
        }
        for field in [shortcutNote, importNote, proposedAddress] {
            field.preferredMaxLayoutWidth = max(1, logicalWidth - 36 - importDetails.edgeInsets.left)
        }
        feedback.preferredMaxLayoutWidth = max(1, logicalWidth - 18)
        content.layoutSubtreeIfNeeded()
        let fullHeight = ceil(body.fittingSize.height + 18)
        let titleHeight = window.frame.height - content.bounds.height
        let scaledHeight = ceil(fullHeight * NativeZoom.factor)
        let size = NSSize(width: width, height: min(scaledHeight, max(100, visibleScreen.height - titleHeight)))
        formDocument.setFrameSize(NSSize(width: logicalWidth, height: fullHeight))
        formScroll.hasVerticalScroller = scaledHeight > size.height
        guard content.bounds.size != size else { return }
        let top = window.frame.maxY
        window.setContentSize(size)
        var frame = window.frame
        frame.origin.y = top - frame.height
        window.setFrame(window.constrainFrameRect(frame, to: window.screen ?? NSScreen.main), display: false)
        content.layoutSubtreeIfNeeded()
    }

    @objc private func clearShortcut() {
        guard acceptsActions, shortcut.binding != nil else { return }
        shortcut.binding = nil
    }
    @objc private func toggleReveal() {
        guard editorIsKey, !closed else { setPasswordRevealed(false); return }
        setPasswordRevealed(!passwordRevealed)
        window?.makeFirstResponder(password)
    }
    private func setPasswordRevealed(_ revealed: Bool) {
        passwordRevealed = revealed
        let title = revealed ? "Hide password" : "Show password"
        reveal.state = revealed ? .on : .off
        reveal.setNativeAccessibilityLabel(title)
        reveal.image = NativeTheme.icon(revealed ? "eye-off" : "eye", size: 18)
        reveal.contentTintColor = textColor
        reveal.toolTip = title
        updatePasswordOverlay()
    }
    private func updatePasswordOverlay() {
        // Let the original secure field paint its hint and caret when empty.
        revealLabel.isHidden = !passwordRevealed || waal_native_password_length(password) == 0
        revealLabel.needsDisplay = !revealLabel.isHidden
    }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        control === password && waal_password_command(textView, commandSelector)
    }

    func controlTextDidBeginEditing(_ notification: Notification) {
        (password.currentEditor() as? NSTextView)?.allowsUndo = false
    }
    func controlTextDidChange(_ notification: Notification) {
        if notification.object as? NSView === password { updatePasswordOverlay() }
    }

    func windowDidBecomeKey(_ notification: Notification) { editorIsKey = true }
    func windowDidResignKey(_ notification: Notification) {
        editorIsKey = false
        devices.closePopup()
        if shortcut.isRecording { shortcut.stopRecording() }
        if passwordRevealed { setPasswordRevealed(false) }
    }

    @objc private func cancel() { if acceptsActions { close() } }

    func setStorageReady(_ ready: Bool, reason: String) {
        saveButton.isEnabled = ready
        saveButton.toolTip = ready ? nil : reason
    }
    func hideForPermissionLoss() {
        guard let window else { return }
        devices.closePopup()
        window.contentView?.isHidden = true
        permissionRetry?.invalidate()
        permissionGeneration += 1
        if shortcut.isRecording { shortcut.stopRecording() }
        if passwordRevealed { setPasswordRevealed(false) }
        if window.isMiniaturized {
            // orderOut leaves a minimized window in the Dock, where it could be reopened.
            removingDockWindow = true
            window.close()
            removingDockWindow = false
        } else {
            window.orderOut(nil)
        }
    }

    func resumeAfterPermissionGrant() {
        window?.contentView?.isHidden = false
        checkPermission(request: false)
    }

    override func close() {
        super.close()
        // AppKit sends no second willClose if Quit discards a suspended Dock window.
        discardDraft()
    }

    func windowWillClose(_ notification: Notification) {
        if !removingDockWindow { discardDraft() }
    }

    private func discardDraft() {
        guard !closed else { return }
        closed = true
        devices.closePopup()
        permissionRetry?.invalidate()
        closeHelp()
        NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: formScroll.contentView)
        cancelLookup()
        shortcut.stopRecording()
        NotificationCenter.default.removeObserver(self, name: NSPopUpButton.willPopUpNotification, object: devices)
        NotificationCenter.default.removeObserver(self, name: NativeZoom.didChange, object: nil)
        if let permissionObserver { NotificationCenter.default.removeObserver(permissionObserver) }
        // abortEditing detaches AppKit's field editor without clearing its
        // text when the password still has focus, including on native Close.
        password.currentEditor()?.string = ""
        password.abortEditing()
        password.stringValue = ""
        setPasswordRevealed(false)
        email.editor.discardHistory()
        (window?.undoManager)?.removeAllActions()
        accountList?.editorDidClose(self)
    }

    @objc private func save() {
        guard acceptsActions, let owner = accountList, owner.disabledReason == nil else { return }
        // A new validation row changes the Rust button's ID. Once the row is
        // visible, a keyboard Save keeps focus so Return can retry.
        if window?.firstResponder !== saveButton || feedback.isHidden { window?.makeFirstResponder(nil) }
        let value = email.stringValue.accountTrimmed
        guard !value.isEmpty else { setFeedback("Email is required"); return }
        draft.fields["username"] = value
        draft.fields["reconnect_locked_vm"] = reconnect.state == .on
        draft.fields["move_mouse_in_vm"] = movement.state == .on
        draft.fields["desktop_shortcut"] = shortcut.binding
        draft.fields["iphone_authenticator_enabled"] = iPhone.state == .on
        let command: [String: Any] = ["op": "accounts.save", "account": draft.fields, "existing": original != nil,
                                      "original": original.map { $0 as Any } ?? NSNull()]
        do { try validate("save", fields: draft.fields) }
        catch { setFeedback(error.localizedDescription); return }

        // A validated click transfers the sole password buffer to the serial mutation
        // worker. The child closes immediately; later failures belong to the main panel.
        let queued = owner.submitMutation(command, password: password) { [weak self, weak owner] error in
            if let self, !self.closed { self.setFeedback(error.localizedDescription) }
            else { owner?.presentMessage(error.localizedDescription) }
        }
        if queued { close() }
    }

    private func validate(_ kind: String, fields: [String: Any]) throws {
        guard let owner = accountList else { throw NativeFailure("The account editor closed.") }
        try owner.validateInput(kind, account: fields, original: original, passwordBytes: waal_native_password_length(password))
    }

    private func setFeedback(_ message: String) {
        feedback.stringValue = message
        feedback.isHidden = false
        resize()
    }
}

private final class PasswordRevealButton: NativeClickButton {
    override var alignmentRectInsets: NSEdgeInsets { NSEdgeInsetsZero }
}

/// Only reveal the newly typed value. The overlay draws the existing field-editor contents, never
/// populates another editable field or an accessibility label, and leaves input in NSSecureTextField.
private final class PasswordReveal: NSView {
    weak var field: NSSecureTextField?
    override init(frame: NSRect) {
        super.init(frame: frame)
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError("Use init(frame:)") }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func draw(_ dirtyRect: NSRect) {
        guard let field else { return }
        let editor = field.currentEditor() as? NSTextView
        guard let content = editor?.textStorage?.mutableString ?? field.objectValue as? NSString,
              content.length > 0 else { return }
        NSColor.white.setFill()
        bounds.fill()
        let font = field.font ?? NativeTheme.font(14)
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: field.textColor ?? NativeTheme.text]
        let size = content.size(withAttributes: attributes)
        let origin = CGPoint(x: bounds.minX, y: floor(bounds.midY - size.height / 2))
        content.draw(at: origin, withAttributes: attributes)
        if let editor, window?.firstResponder === editor {
            NativeTheme.text.setFill()
            NSRect(x: min(origin.x + size.width, bounds.maxX - 1), y: origin.y,
                   width: 1, height: size.height).fill()
        }
    }
}

class AccountFormButton: NativeActionButton {
    override var alignmentRectInsets: NSEdgeInsets { .init() }
}

final class ShortcutButton: AccountFormButton {
    var validate: (([String: Any]) throws -> Void)?
    var onFeedback: ((String, Bool) -> Void)?
    var onChange: (([String: Any]?) -> Void)?
    var binding: [String: Any]? { didSet { stopRecording(); onChange?(binding) } }
    private var monitor: Any?
    var isRecording: Bool { monitor != nil }
    private static let instructions = "Press a letter or number with Control, Option, or Command. Esc cancels."
    override var acceptsFirstResponder: Bool { true }
    init() {
        super.init(frame: .zero)
        title = "Record Shortcut"; bezelStyle = .rounded
        toolTip = "This shortcut opens the VM device you choose for this account."
        target = self; action = #selector(record)
    }
    required init?(coder: NSCoder) { fatalError("Use init()") }
    func stopRecording() {
        if let monitor { NSEvent.removeMonitor(monitor); self.monitor = nil }
        title = binding.flatMap(Self.display) ?? "Record Shortcut"
        onFeedback?("", false)
    }
    static func display(_ binding: [String: Any]) -> String? {
        guard let bits = binding["modifiers"] as? Int, let key = binding["key"] as? String else { return nil }
        return [(1, "⌃"), (2, "⌥"), (4, "⇧"), (8, "⌘")].filter { bits & $0.0 != 0 }.map(\.1).joined() + key
    }
    @objc private func record() {
        guard !isHiddenOrHasHiddenAncestor else { return }
        if monitor != nil { stopRecording(); return }
        guard let window, window.isKeyWindow else {
            onFeedback?("Select the account window to record a shortcut.", true)
            return
        }
        window.makeFirstResponder(self)
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, let window = self.window, window.isKeyWindow,
                  event.windowNumber <= 0 || event.windowNumber == window.windowNumber else { return event }
            if event.isARepeat { return nil }
            self.capture(code: event.keyCode, modifiers: event.modifierFlags)
            return nil
        }
        guard monitor != nil else { onFeedback?("macOS could not start shortcut recording. Try again.", true); return }
        title = "Press shortcut…"
        onFeedback?(Self.instructions, false)
    }

    func capture(code: UInt16, modifiers: NSEvent.ModifierFlags) {
        if code == 53 { stopRecording(); return }
        let bits = (modifiers.contains(.control) ? 1 : 0) | (modifiers.contains(.option) ? 2 : 0)
            | (modifiers.contains(.shift) ? 4 : 0) | (modifiers.contains(.command) ? 8 : 0)
        let key = waal_shortcut_key(code, UInt8(bits))
        guard key != 0 else {
            onFeedback?(Self.instructions, true)
            return
        }
        let candidate: [String: Any] = ["modifiers": bits, "key": String(UnicodeScalar(key))]
        do { try validate?(candidate); binding = candidate }
        catch { onFeedback?(error.localizedDescription, true) }
    }
}

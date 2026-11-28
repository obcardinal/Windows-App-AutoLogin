import AppKit

private let minimumPanelWidth = CGFloat(waal_main_window_width(0))

private enum Page: String, CaseIterable {
    case accounts, settings
    #if WAAL_DIAGNOSTICS
    case diagnose
    #endif
}

struct PanelTiming: Decodable {
    let statusPoll: TimeInterval
    let notice: TimeInterval
    let accessibilityGrant: TimeInterval
    let initialRetry: TimeInterval
    let maximumRetry: TimeInterval
}

private final class AccountsPanel: NSPanel {
    private let labelDrag = NativeLabelDragSelection()
    private let clickFocus = NativeClickFocus()
    private let scrollDrag = NativeScrollDrag()
    override func fieldEditor(_ createFlag: Bool, for object: Any?) -> NSText? {
        labelDrag.fieldEditor(for: object, create: createFlag) ?? super.fieldEditor(createFlag, for: object)
    }
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
    override func sendEvent(_ event: NSEvent) {
        if NativeChoiceButton.handlePopupEvent(event, in: self) { return }
        scrollDrag.track(event, in: self)
        clickFocus.track(event, in: self)
        if labelDrag.track(event, in: self, dispatch: { super.sendEvent(event) }) { return }
        if NativeNavigationControl.handleKey(event, in: self) { return }
        if !activateFocusedButton(with: event) { super.sendEvent(event) }
    }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        NativeChoiceButton.handlePopupEvent(event, in: self) || NativeZoom.handle(event) || super.performKeyEquivalent(with: event)
    }
}

private final class MonitorButton: NativeActionButton {
    private var hovered = false

    init(target: AnyObject, action: Selector) {
        super.init(frame: .zero)
        self.target = target
        self.action = action
        isBordered = false
        imagePosition = .imageLeading
        font = NativeTheme.font(13, semibold: true)
        setContentCompressionResistancePriority(.required, for: .horizontal)
        contentTintColor = NativeTheme.muted
        focusRingType = .none
        (cell as? NSButtonCell)?.highlightsBy = []
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                       owner: self, userInfo: nil))
    }
    required init?(coder: NSCoder) { fatalError("Use init(target:action:)") }

    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override var intrinsicContentSize: NSSize { .init(width: 72, height: 28) }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }
    override func highlight(_ flag: Bool) { super.highlight(flag); needsDisplay = true }
    override func becomeFirstResponder() -> Bool { needsDisplay = true; return super.becomeFirstResponder() }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return super.resignFirstResponder() }

    override func draw(_ dirtyRect: NSRect) {
        let fill: NSColor
        if isHighlighted {
            fill = NativeTheme.stroke
        } else if hovered && isEnabled {
            fill = NativeTheme.hover
        } else {
            fill = NativeTheme.rail
        }
        fill.setFill()
        NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8).fill()
        if window?.firstResponder === self, window?.isKeyWindow == true, isEnabled {
            NativeTheme.accent.setStroke()
            NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7.5, yRadius: 7.5).stroke()
        }
        let icon = NSRect(x: 10, y: bounds.midY - 8, width: 16, height: 16)
        if let image { NativeTheme.drawIcon(image, in: icon, color: NativeTheme.muted) }
        let caption = NSAttributedString(string: title, attributes: [.font: font!, .foregroundColor: NativeTheme.muted])
        caption.draw(at: NSPoint(x: 32, y: bounds.midY - caption.size().height / 2))
    }
}

// The onboarding and diagnosis pages share the glass and compact cards of the Rust theme.
enum NativePageCard {
    static func style(_ view: NSView, compact: Bool = false) {
        view.wantsLayer = true
        view.layer?.backgroundColor = NSColor.white.cgColor
        view.layer?.borderColor = NativeTheme.stroke.cgColor
        view.layer?.borderWidth = 1
        view.layer?.cornerRadius = compact ? 10 : 8
    }

    static func stack(_ views: [NSView], compact: Bool = false, alignment: NSLayoutConstraint.Attribute = .leading) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .vertical
        stack.alignment = alignment
        stack.spacing = 6
        let horizontal: CGFloat = compact ? 13 : 17
        let vertical: CGFloat = compact ? 9 : 15
        stack.edgeInsets = NSEdgeInsets(top: vertical, left: horizontal, bottom: vertical, right: horizontal)
        style(stack, compact: compact)
        return stack
    }

    static func caption(_ value: String, heading: Bool = false, muted: Bool = false) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: value)
        field.isSelectable = true
        field.focusRingType = .none
        field.font = NativeTheme.font(heading ? 24 : 14, semibold: heading)
        field.textColor = muted ? NativeTheme.muted : NativeTheme.text
        applyCaptionStyle(field, lineHeight: muted ? 22 : nil)
        return field
    }

    static func applyCaptionStyle(_ field: NSTextField, lineHeight: CGFloat?) {
        let value = field.stringValue
        let font = field.font!
        var attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: field.textColor!, .ligature: 0, .kern: 0]
        if value.count > 1 {
            let inkWidth = (value as NSString).size(withAttributes: attributes).width
            attributes[.kern] = (NativeTheme.layoutWidth(value, size: font.pointSize) - inkWidth) / CGFloat(value.count - 1)
        }
        if let lineHeight {
            let paragraph = NSMutableParagraphStyle()
            paragraph.minimumLineHeight = lineHeight
            paragraph.maximumLineHeight = lineHeight
            paragraph.lineBreakMode = .byWordWrapping
            attributes[.paragraphStyle] = paragraph
        }
        field.allowsEditingTextAttributes = true
        field.displayCaption(NSAttributedString(string: value, attributes: attributes))
    }

    static func textWidth(_ field: NSTextField, upTo available: CGFloat) -> CGFloat {
        let box = NSRect(x: 0, y: 0, width: max(1, available - 4), height: CGFloat.greatestFiniteMagnitude)
        let used = field.attributedStringValue.boundingRect(with: box.size, options: [.usesLineFragmentOrigin, .usesFontLeading])
        return min(available, ceil(used.width) + 4)
    }
}

private final class AccessibilityController: NSViewController {
    private let buttons: NSStackView
    private let buttonWidths: [CGFloat] = [278, 248]
    private let buttonWidthConstraints: [NSLayoutConstraint]
    private let horizontalInset: CGFloat = 35
    private let instructions: [NSTextField]
    private var cardWidths: [NSLayoutConstraint] = []

    init(instructions: String, target: AnyObject, request: Selector, settings: Selector) {
        let title = NativePageCard.caption("Accessibility permission is required", heading: true)
        let description = NativePageCard.caption(
            "Windows App AutoLogin can only detect and fill the visible credential prompt after macOS allows this exact app to use Accessibility.", muted: true)
        let requestButton = NativeActionButton(title: "Request Accessibility Access", target: target, action: request)
        requestButton.applyStyle(.primary)
        let settingsButton = NativeActionButton(title: "Open Accessibility Settings", target: target, action: settings)
        settingsButton.applyStyle(.secondary)
        buttons = NSStackView(views: [requestButton, settingsButton])
        buttonWidthConstraints = buttons.arrangedSubviews.map { $0.widthAnchor.constraint(equalToConstant: 0) }
        let path = NativePageCard.caption("System Settings -> Privacy & Security -> Accessibility", muted: true)
        let help = NativePageCard.caption(instructions, muted: true)
        self.instructions = [title, description, path, help]
        super.init(nibName: nil, bundle: nil)
        NSLayoutConstraint.activate(buttonWidthConstraints + buttons.arrangedSubviews.map { $0.heightAnchor.constraint(equalToConstant: 34) })
        let permission = NativePageCard.stack([title, description, buttons])
        permission.setCustomSpacing(14, after: title)
        permission.setCustomSpacing(20, after: description)
        let directions = NativePageCard.stack([path, help])
        directions.setCustomSpacing(14, after: path)
        let page = NSView()
        let cards = NSStackView(views: [permission, directions])
        cards.orientation = .vertical
        cards.alignment = .leading
        cards.spacing = 18
        cards.translatesAutoresizingMaskIntoConstraints = false
        page.addSubview(cards)
        NSLayoutConstraint.activate([
            cards.leadingAnchor.constraint(equalTo: page.leadingAnchor, constant: 18),
            cards.trailingAnchor.constraint(equalTo: page.trailingAnchor, constant: -18),
            cards.topAnchor.constraint(equalTo: page.topAnchor, constant: 12)
        ])
        for (card, captions) in [(permission, [title, description]), (directions, [path, help])] {
            let width = card.widthAnchor.constraint(equalToConstant: 1)
            width.isActive = true
            cardWidths.append(width)
            for caption in captions {
                caption.widthAnchor.constraint(equalTo: card.widthAnchor, constant: -34).isActive = true
            }
        }
        view = page
        fit(width: minimumPanelWidth)
    }
    required init?(coder: NSCoder) { fatalError("Use init(instructions:target:request:settings:)") }

    func fit(width: CGFloat) {
        let available = max(1, width - 2 * horizontalInset)
        for (constraint, requestedWidth) in zip(buttonWidthConstraints, buttonWidths) {
            constraint.constant = min(available, requestedWidth)
        }
        let horizontal = buttonWidths.reduce(8, +) <= available
        buttons.orientation = horizontal ? .horizontal : .vertical
        buttons.alignment = horizontal ? .centerY : .leading
        buttons.spacing = horizontal ? 8 : 6
        let buttonWidth = min(available, horizontal ? buttonWidths.reduce(8, +) : buttonWidths[0])
        let groups = [instructions.prefix(2), instructions.suffix(2)]
        for (index, captions) in groups.enumerated() {
            let textWidth = captions.map { NativePageCard.textWidth($0, upTo: available) }.max() ?? 0
            let inner = max(index == 0 ? buttonWidth : 0, textWidth)
            cardWidths[index].constant = inner + 34
            for label in captions { label.preferredMaxLayoutWidth = inner }
        }
    }
}

final class NativePanel: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuItemValidation {
    private let startup: [String: Any]
    private let timing: PanelTiming
    private let windowIsExposed: (NSWindow) -> Bool
    private var config: [String: Any]
    private var title: String { startup["title"] as? String ?? "Windows App AutoLogin" }
    private let accountList: AccountsController
    #if WAAL_DIAGNOSTICS
    private let diagnostics = DiagnosticsController()
    #endif
    private lazy var preferences = SettingsController(config: config, preview: startup["preview"] as? Bool == true)
    private lazy var onboarding = AccessibilityController(
        instructions: startup["accessibilityInstructions"] as? String ?? "",
        target: self, request: #selector(requestAccess), settings: #selector(openAccessSettings))
    private var panel: NSPanel!
    private var host: NSView!
    private var tabs: NSSegmentedControl!
    private var activeView: NSView?
    private let phoneNavigation = NativePhoneWizard.NavigationState()
    private var phoneSetup: NativePhoneWizard?
    private var showingPhoneSetup = false
    private var phoneTimer: Timer?
    private var page = Page.accounts
    private var anchor: [CGFloat] = []
    private var sizeObserver: NSKeyValueObservation?
    private var headerHeight: CGFloat { accessibilityReady ? 52 : 46 }
    private var headerConstraint: NSLayoutConstraint!
    private var monitorButton: NSButton!
    private var monitorStatus: [String: Any] = [:]
    private var latestAccessibilitySample: UInt64 = 0
    private var accessibilityReady: Bool { monitorStatus["accessibility"] as? Bool == true }
    private var automationReady: Bool {
        (config["_automationReady"] as? Bool ?? config["_storageReady"] as? Bool) == true
    }
    private let statusLabel = NSTextField(wrappingLabelWithString: "")
    private var contentWidth: NSLayoutConstraint!
    private var maximumContentHeight: NSLayoutConstraint!
    private var statusHeight: NSLayoutConstraint?
    private var statusExpiry: Timer?
    private var noticeRemaining: TimeInterval = 0
    private var noticeStarted: TimeInterval?
    private var statusRequestActive = false
    private var monitorRequestActive = false
    private var desiredStop: Bool?
    private var safetyStopRequired = false
    private var retryTimer: Timer?
    private var retryDeadline: TimeInterval?
    private var retryDelay: TimeInterval = 0
    private var monitorIntent: UInt64 = 0
    private var statusGeneration: UInt64 = 0
    private var closeMayBeCancelled = false
    private var didFinishClosing = false
    private var timer: Timer?
    private var presentationGeneration: UInt64 = 0
    private var afterFullScreen: String?
    private var lastWindowSize: NSSize?
    private var lastBlur: UInt64?
    var exitCode: Int32 = 0

    init(_ initial: [String: Any], timing: PanelTiming, accountList: AccountsController? = nil,
         windowIsExposed: @escaping (NSWindow) -> Bool = { $0.occlusionState.contains(.visible) }) {
        startup = initial
        self.timing = timing
        self.windowIsExposed = windowIsExposed
        let config = initial["config"] as? [String: Any] ?? [:]
        self.config = config
        self.accountList = accountList ?? AccountsController(config: config)
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        installMenu()
        prepareContent()
        orderFront()
        startStatusPolling()
        if !waal_native_start_controls() {
            finish(forced: true)
            exitCode = 1
        }
    }

    func startStatusPolling() {
        guard timer == nil else { return }
        let poll = Timer(timeInterval: timing.statusPoll, repeats: true) { [weak self] _ in self?.pollStatus() }
        // Begin from the stopped state, then fetch Monitor and diagnostic files
        // on the status worker as soon as the window has been presented.
        poll.fireDate = Date()
        RunLoop.main.add(poll, forMode: .common)
        timer = poll
    }

    func installMenu() {
        let menubar = NSMenu()
        let appMenu = NSMenu()
        menubar.addItem(withTitle: title, action: nil, keyEquivalent: "").submenu = appMenu
        appMenu.addItem(withTitle: "About " + title,
                        action: #selector(showAbout), keyEquivalent: "").target = self
        appMenu.addItem(.separator())
        let services = NSMenu(title: "Services")
        appMenu.addItem(withTitle: "Services", action: nil, keyEquivalent: "").submenu = services
        NSApp.servicesMenu = services
        appMenu.addItem(withTitle: "Hide " + title, action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        appMenu.addItem(withTitle: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)),
                        keyEquivalent: "h").keyEquivalentModifierMask = [.command, .option]
        appMenu.addItem(withTitle: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Quit " + title, action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let file = NSMenu(title: "File")
        menubar.addItem(withTitle: "File", action: nil, keyEquivalent: "").submenu = file
        file.addItem(withTitle: "Close Window", action: #selector(closeWindow), keyEquivalent: "w").target = self
        let edit = NSMenu(title: "Edit")
        menubar.addItem(withTitle: "Edit", action: nil, keyEquivalent: "").submenu = edit
        for (name, action, key) in [("Undo", "undo:", "z"), ("Redo", "redo:", "Z"), ("Cut", "cut:", "x"),
                                    ("Copy", "copy:", "c"), ("Paste", "paste:", "v"), ("Select All", "selectAll:", "a")] {
            edit.addItem(withTitle: name, action: NSSelectorFromString(action), keyEquivalent: key)
        }
        NSApp.mainMenu = menubar
    }

    // Build and lay out the initial page before activating or ordering a window.
    func prepareContent() {
        buildPanel()
        NativeCore.didLoadConfig = { [weak self] next in
            guard let self else { return }
            let previouslyReady = self.automationReady
            self.config = next
            self.refreshControls()
            if previouslyReady != self.automationReady { NativeCore.shortcutsChanged() }
        }
        accountList.onStatus = { [weak self] message in self?.setStatus(message) }
        accountList.accountsVisible = { [weak self] in
            guard let self else { return false }
            return self.currentController === self.accountList && self.contentIsVisible
        }
        preferences.onStatus = { [weak self] message in self?.setStatus(message) }
        #if WAAL_DIAGNOSTICS
        diagnostics.onStatus = { [weak self] message in self?.setStatus(message) }
        diagnostics.snapshot = { [weak self] in self?.config ?? [:] }
        #endif
        NativeCore.openIPhoneSetup = { [weak self] page in self?.openPhoneSetup(page: page) }
        NativeCore.shortcutsChanged = { [weak self] in
            guard let self else { return }
            // Keep ownership of the configured chords across launch/debounce and
            // permission changes. Delivery checks below decide whether to open a VM.
            let enabled = !self.didFinishClosing && (!NativeCore.closing || self.closeMayBeCancelled)
                && self.automationReady
                && self.accountList.canRegisterShortcuts && self.panel.attachedSheet == nil
            if let message = waal_native_bind_shortcuts(enabled) {
                self.setStatus(String(cString: message))
                waal_native_free(message)
            }
        }
        applyMode(startup["mode"] as? String ?? "window")
        renderStatus(startup["status"] as? [String: Any] ?? [:])
        select(Page(rawValue: startup["tab"] as? String ?? "") ?? .accounts)
        NativeCore.shortcutsChanged()
    }

    func pollStatus() {
        guard !didFinishClosing else { return }
        if contentIsVisible { preferences.pollPhoneSummary() }
        guard !statusRequestActive else { return }
        statusRequestActive = true
        let generation = statusGeneration
        let storageGeneration = NativeCore.configGeneration
        let includeStorage = !NativeCore.closing && NativeCore.pending == 0
        NativeCore.request(["op": "status", "storage": includeStorage]) { [weak self] result in
            guard let self else { return }
            self.statusRequestActive = false
            // The same read captured permissions, Monitor and the last-fill report.
            // A completed command supersedes that whole snapshot.
            if !self.didFinishClosing, generation == self.statusGeneration, case .success(let value) = result {
                self.renderStatus(value, acceptMonitor: !self.monitorRequestActive,
                                  acceptStorage: includeStorage && storageGeneration == NativeCore.configGeneration && NativeCore.pending == 0)
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if NativeCore.closing {
            guard closeMayBeCancelled else { return false }
            cancelPendingClose()
        }
        NativeCore.request(["op":"reopen"]) { [weak self] result in
            if case .failure = result, !NativeCore.closing { self?.show(.accounts) }
        }
        // The supervisor presents Accounts with the current status-item geometry.
        // AppKit's default reopen would also attempt to open an untitled document.
        return false
    }
    func application(_ sender: NSApplication, open urls: [URL]) {
        for url in urls {
            let raw = url.absoluteString
            guard raw.utf8.allSatisfy({ $0 < 128 }), raw.lowercased() == "windows-app-autologin://check-for-updates" else { continue }
            NativeCore.request(["op":"updates"]) { _ in }
        }
    }
    private func buildPanel() {
        panel = AccountsPanel(contentRect: NSRect(x: 0, y: 0, width: minimumPanelWidth, height: 204),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        // The theme uses sRGB. Let the compositor convert it to the display profile.
        panel.colorSpace = .sRGB
        panel.title = title
        panel.isReleasedWhenClosed = false
        panel.isFloatingPanel = true
        panel.hidesOnDeactivate = false
        panel.hasShadow = true
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        panel.delegate = self

        let root = NSView()
        root.wantsLayer = true
        root.layer?.cornerRadius = 12
        root.layer?.masksToBounds = true
        let background = NSBox()
        background.boxType = .custom
        background.borderWidth = 0
        background.fillColor = NativeTheme.surface
        background.contentViewMargins = .zero
        tabs = NativeNavigationControl(labels: Page.allCases.map { $0.rawValue.capitalized }, trackingMode: .selectOne,
                                   target: self, action: #selector(changeTab))
        tabs.segmentStyle = .rounded
        tabs.selectedSegment = 0
        (tabs as? NativeNavigationControl)?.iconNames = ["users", "settings"]
        let monitor = NSImageView()
        monitor.image = NativeTheme.icon("activity", size: 16)
        monitor.contentTintColor = NativeTheme.muted
        monitor.widthAnchor.constraint(equalToConstant: 16).isActive = true
        monitor.heightAnchor.constraint(equalToConstant: 16).isActive = true
        let label = NSTextField(labelWithString: "Monitor")
        label.font = NativeTheme.font(13)
        label.textColor = NativeTheme.muted
        label.isSelectable = true
        label.focusRingType = .none
        monitorButton = MonitorButton(target: self, action: #selector(toggleMonitor))
        let spacer = NSView()
        let header = NSStackView(views: [tabs, spacer, monitor, label, monitorButton])
        header.spacing = 8
        header.setCustomSpacing(4, after: monitor)
        header.alignment = .centerY
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        spacer.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        host = NSView()
        statusLabel.font = NativeTheme.font(14)
        statusLabel.isSelectable = true
        statusLabel.focusRingType = .none
        statusLabel.isHidden = true
        let toolbar = NSView()
        toolbar.wantsLayer = true
        toolbar.layer?.backgroundColor = NSColor.white.cgColor
        let divider = NSView()
        divider.wantsLayer = true
        divider.layer?.backgroundColor = NativeTheme.stroke.cgColor
        let notice = NSView()
        for view in [background, toolbar, divider, header, notice, host!] {
            root.addSubview(view)
            view.translatesAutoresizingMaskIntoConstraints = false
        }
        notice.addSubview(statusLabel)
        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        headerConstraint = header.heightAnchor.constraint(equalToConstant: headerHeight)
        NSLayoutConstraint.activate([
            toolbar.topAnchor.constraint(equalTo: root.topAnchor), toolbar.bottomAnchor.constraint(equalTo: notice.bottomAnchor),
            toolbar.leadingAnchor.constraint(equalTo: root.leadingAnchor), toolbar.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            divider.leadingAnchor.constraint(equalTo: toolbar.leadingAnchor), divider.trailingAnchor.constraint(equalTo: toolbar.trailingAnchor),
            divider.bottomAnchor.constraint(equalTo: toolbar.bottomAnchor), divider.heightAnchor.constraint(equalToConstant: 1),
            background.topAnchor.constraint(equalTo: root.topAnchor), background.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            background.leadingAnchor.constraint(equalTo: root.leadingAnchor), background.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            header.topAnchor.constraint(equalTo: root.topAnchor), headerConstraint,
            header.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 9),
            header.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -9),
            notice.topAnchor.constraint(equalTo: header.bottomAnchor), notice.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            notice.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            statusLabel.topAnchor.constraint(equalTo: notice.topAnchor, constant: 4),
            statusLabel.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 9),
            statusLabel.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -9),
            host.topAnchor.constraint(equalTo: notice.bottomAnchor), host.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            host.leadingAnchor.constraint(equalTo: root.leadingAnchor), host.trailingAnchor.constraint(equalTo: root.trailingAnchor)
        ])
        statusHeight = notice.heightAnchor.constraint(equalToConstant: 0)
        statusHeight?.isActive = true
        contentWidth = root.widthAnchor.constraint(equalToConstant: minimumPanelWidth)
        contentWidth.isActive = true
        maximumContentHeight = root.heightAnchor.constraint(lessThanOrEqualToConstant: 32768)
        maximumContentHeight.isActive = true
        panel.contentView = NativeZoomHost(content: root)
        NotificationCenter.default.addObserver(self, selector: #selector(zoomChanged),
                                               name: NativeZoom.didChange, object: nil)
    }

    @discardableResult
    private func renderStatus(_ status: [String: Any], acceptMonitor: Bool = true, acceptStorage: Bool = true) -> Bool {
        #if WAAL_DIAGNOSTICS
        diagnostics.updateLastFill(status["lastFill"] as? [String: Any])
        #endif
        let previouslyTrusted = accessibilityReady
        let monitorKnown = acceptMonitor && status["known"] as? Bool == true
        if monitorKnown { monitorStatus["stop"] = status["stop"] }
        // A status check or permission prompt can finish after Close. A grant would
        // order the hidden account editor front. Recheck it if a new presentation wins.
        let sample = status["accessibilitySample"] as? UInt64 ?? 0
        let currentPermission = sample >= latestAccessibilitySample
        if currentPermission {
            latestAccessibilitySample = sample
            if !NativeCore.closing || status["accessibility"] as? Bool != true {
                monitorStatus["accessibility"] = status["accessibility"]
            }
        }
        if acceptStorage, let ready = status["_storageReady"] as? Bool {
            let automation = status["_automationReady"] as? Bool ?? ready
            if automation != automationReady || ready != config["_storageReady"] as? Bool ||
                status["_storageReason"] as? String != config["_storageReason"] as? String {
                var current = config
                current["_automationReady"] = automation
                current["_storageReady"] = ready
                current["_storageReason"] = status["_storageReason"]
                NativeCore.didLoadConfig?(current)
            }
        }
        renderMonitorButton()
        headerConstraint.constant = headerHeight
        tabs.isHidden = !accessibilityReady
        if previouslyTrusted != accessibilityReady, activeView != nil {
            if !accessibilityReady { preferences.leavingPage() }
            select(page)
            accountList.setEditorPresented(accessibilityReady)
            if accessibilityReady {
                setStatus("Accessibility permission granted.", duration: timing.accessibilityGrant)
            } else {
                setStatus("")
            }
            NativeCore.shortcutsChanged()
        }
        return currentPermission
    }

    private var requestsStop: Bool {
        safetyStopRequired || (desiredStop.map { !$0 } ?? (monitorStatus["stop"] as? Bool == true))
    }

    private func refreshControls() {
        var current = config
        if NativeCore.closing {
            current["_storageReady"] = false
            current["_storageReason"] = startup["closingReason"] as? String
        }
        accountList.refresh(config: current, desktopActionsAvailable: !didFinishClosing && (!NativeCore.closing || closeMayBeCancelled))
        preferences.refresh(config: config)
        if activeView != nil { resize(currentController.preferredContentSize.height) }
        renderMonitorButton()
    }

    private func renderMonitorButton() {
        let stop = requestsStop
        monitorButton.title = stop ? "Stop" : "Start"
        monitorButton.image = NativeTheme.icon(stop ? "stop" : "play", size: 16)
        monitorButton.setNativeAccessibilityLabel(stop ? "Stop Monitor" : "Start Monitor")
        monitorButton.isEnabled = !didFinishClosing
        monitorButton.toolTip = !stop && !automationReady
            ? config["_storageReason"] as? String : (stop ? "Stop Monitor" : "Start Monitor")
    }

    private func setStatus(_ text: String, duration: TimeInterval? = nil) {
        accountList.clearToggleWarningOwnership()
        statusExpiry?.invalidate()
        statusExpiry = nil
        noticeStarted = nil
        noticeRemaining = text.isEmpty ? 0 : duration ?? timing.notice
        if statusLabel.isHidden || text.isEmpty {
            statusLabel.stringValue = text
        } else if !statusLabel.stringValue.utf8.elementsEqual(text.utf8) {
            NativeLabelSelection.updateValue(of: statusLabel, to: text)
        }
        let lower = text.lowercased()
        statusLabel.textColor = ["fail", "error", "missing"].contains(where: lower.contains)
            ? NativeTheme.danger : NativeTheme.muted
        if !text.isEmpty { NativePageCard.applyCaptionStyle(statusLabel, lineHeight: 22) }
        statusLabel.isHidden = text.isEmpty || !accessibilityReady
        if activeView != nil { resize(currentController.preferredContentSize.height) }
        setNoticeVisible(contentIsVisible)
    }

    // isVisible also holds for windows covered by another app or on another Space.
    // egui only advances the visible form while it can draw a root UI frame.
    private var contentIsVisible: Bool {
        panel.isVisible && !panel.isMiniaturized && windowIsExposed(panel)
    }

    private func updateContentVisibility() {
        let visible = contentIsVisible
        accountList.presentDesktopFailureIfVisible()
        setNoticeVisible(visible)
        if visible, preferences.isViewLoaded, activeView === preferences.view, preferences.phoneSetupAvailable {
            preferences.becameVisible()
        }
    }

    // Rust consumes a notice's lifetime in root UI frames. A menu-bar panel
    // can be hidden for hours while a save or a permission request finishes.
    func setNoticeVisible(_ visible: Bool) {
        let now = ProcessInfo.processInfo.systemUptime
        if !visible, let started = noticeStarted {
            noticeRemaining = max(0, noticeRemaining - (now - started))
            noticeStarted = nil
            statusExpiry?.invalidate()
            statusExpiry = nil
        } else if visible, noticeStarted == nil, !statusLabel.stringValue.isEmpty, !didFinishClosing {
            noticeStarted = now
            let timer = Timer(timeInterval: noticeRemaining, repeats: false) { [weak self] _ in self?.setStatus("") }
            timer.fireDate = Date(timeIntervalSinceNow: noticeRemaining)
            RunLoop.main.add(timer, forMode: .common)
            statusExpiry = timer
        }
    }

    private func showError(_ error: Error) { setStatus(error.localizedDescription) }

    // VoiceOver can keep references to controls after a permission change or
    // after the delete dialog has covered the toolbar.
    private func acceptsAction(from control: NSControl) -> Bool {
        !didFinishClosing && control.window === panel && control.isEnabled
            && sequence(first: control as NSView, next: { $0.superview }).allSatisfy { !$0.isHidden && !$0.coveredByNativeModal }
    }

    @objc private func requestAccess(_ sender: NSButton) {
        if acceptsAction(from: sender) { accessibilityAction("accessibility.request") }
    }
    @objc private func openAccessSettings(_ sender: NSButton) {
        if acceptsAction(from: sender) { accessibilityAction("accessibility.settings") }
    }

    private func accessibilityAction(_ op: String) {
        NativeCore.request(["op": op]) { [weak self] result in
            guard let self, !self.didFinishClosing else { return }
            switch result {
            case .success(let state):
                if op == "accessibility.request" {
                    let current = self.renderStatus(state, acceptMonitor: false)
                    if current, let notice = state["notice"] as? String {
                        self.setStatus(notice, duration: state["duration"] as? TimeInterval)
                    }
                }
            case .failure(let error): self.showError(error)
            }
        }
    }

    @objc private func toggleMonitor() {
        guard acceptsAction(from: monitorButton) else { return }
        let stop = requestsStop
        if !stop && !automationReady {
            setStatus("Monitor remains stopped until password storage recovery completes after restart.")
            return
        }
        desiredStop = stop
        monitorIntent &+= 1
        renderMonitorButton()
        if !monitorRequestActive { sendMonitor(stop: stop) }
    }

    private func sendMonitor(stop: Bool) {
        retryTimer?.invalidate()
        retryTimer = nil
        monitorRequestActive = true
        let intent = monitorIntent
        NativeCore.request(["op": "monitor", "stop": stop]) { [weak self] result in
            guard let self, !self.didFinishClosing else { return }
            self.monitorRequestActive = false
            let newerStop = self.monitorIntent != intent && self.desiredStop == true
            switch result {
            case .success(let reply):
                self.statusGeneration &+= 1
                self.monitorStatus["stop"] = reply["stop"]
                self.safetyStopRequired = reply["retryStop"] as? Bool == true
                if !self.safetyStopRequired {
                    self.retryDeadline = nil
                    self.retryDelay = 0
                }
                if reply["ambiguous"] as? Bool == true {
                    self.desiredStop = nil
                    self.setStatus(reply["message"] as? String ?? "")
                    if self.safetyStopRequired && newerStop {
                        self.sendMonitor(stop: true)
                        return
                    }
                } else {
                    if let successor = self.desiredStop, successor != stop {
                        self.sendMonitor(stop: successor)
                        return
                    }
                    self.desiredStop = nil
                }
            case .failure(let error):
                self.showError(error)
                // The storage check can reject Start before the supervisor sees it.
                // A Stop requested while that check ran still needs its own delivery.
                if newerStop {
                    self.sendMonitor(stop: true)
                    return
                }
                self.desiredStop = nil
            }
            if self.safetyStopRequired { self.scheduleSafetyStop() }
            self.renderMonitorButton()
        }
    }

    private func scheduleSafetyStop() {
        let now = ProcessInfo.processInfo.systemUptime
        let deadline: TimeInterval
        if let scheduled = retryDeadline {
            // A manual Stop must not postpone an automatic Stop that is already due.
            deadline = scheduled
        } else {
            let delay = retryDelay > 0 ? retryDelay : timing.initialRetry
            deadline = now + delay
            retryDeadline = deadline
            retryDelay = min(delay * 2, timing.maximumRetry)
        }
        let retry = Timer(fire: Date(timeIntervalSinceNow: max(0, deadline - now)), interval: 0, repeats: false) { [weak self] _ in
            self?.retryDeadline = nil
            self?.sendMonitor(stop: true)
        }
        RunLoop.main.add(retry, forMode: .common)
        retryTimer = retry
    }

    @objc private func changeTab() {
        guard acceptsAction(from: tabs) else {
            tabs.selectedSegment = Page.allCases.firstIndex(of: page)!
            return
        }
        guard Page.allCases.indices.contains(tabs.selectedSegment) else { return }
        let next = Page.allCases[tabs.selectedSegment]
        if next != page { select(next) }
    }

    private func openPhoneSetup(page target: String) {
        guard page == .settings, accessibilityReady, preferences.phoneSetupAvailable else { return }
        let wizard = phoneSetup ?? NativePhoneWizard(navigation: phoneNavigation)
        phoneSetup = wizard
        wizard.popupHost = (panel.contentView as? NativeZoomHost)?.content ?? panel.contentView
        wizard.onClosed = { [weak self] in
            guard let self, self.showingPhoneSetup else { return }
            self.showingPhoneSetup = false
            self.select(self.page)
        }
        preferences.leavingPage()
        showingPhoneSetup = true
        wizard.open(pageHint: target)
        select(.settings)
        if phoneTimer == nil {
            let timer = Timer(timeInterval: 0.15, repeats: true) { [weak self] _ in
                self?.pollPhoneSetup()
            }
            timer.fireDate = Date(timeIntervalSinceNow: 0.15)
            RunLoop.main.add(timer, forMode: .common)
            phoneTimer = timer
        }
    }

    private func pollPhoneSetup() {
        guard let wizard = phoneSetup else { return }
        let visible = contentIsVisible && accessibilityReady
        if showingPhoneSetup ? visible : wizard.pendingExit {
            wizard.tick()
        }
        if !showingPhoneSetup && !wizard.pendingExit {
            phoneTimer?.invalidate()
            phoneTimer = nil
            phoneSetup = nil
            NativeCore.resumeDrain()
        }
    }

    private func leavePhoneSetup() {
        guard showingPhoneSetup else { return }
        showingPhoneSetup = false
        phoneSetup?.leave()
    }

    func windowDidBecomeKey(_ notification: Notification) {
        monitorButton?.needsDisplay = true
        if preferences.phoneSetupAvailable && showingPhoneSetup && accessibilityReady { phoneSetup?.focused() }
    }

    private var menuCloseTarget: NSWindow? {
        guard let key = NSApp.keyWindow, key.isVisible, !key.isMiniaturized else { return nil }
        return key === panel || key.styleMask.contains(.closable) ? key : nil
    }

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        item.action != #selector(closeWindow) || menuCloseTarget != nil
    }

    @objc private func closeWindow() {
        guard let key = menuCloseTarget else { return }
        if key === panel { closePanel() } else { key.performClose(nil) }
    }

    @objc private func showAbout() {
        do { try NativeCore.showAbout() }
        catch { showError(error) }
    }
    private func closePanel() {
        guard !NativeCore.closing else { return }
        // The supervisor's panel mode takes effect before AppKit finishes
        // leaving fullscreen and allows us to apply the borderless frame.
        if !anchor.isEmpty || afterFullScreen != nil {
            // Cmd-W leaves phone details. An ordinary focus loss only hides the panel.
            hidePanel()
            if showingPhoneSetup { leavePhoneSetup(); select(page) }
            return
        }
        if accessibilityReady && accountList.focusEditorIfOpen() { return }
        finish()
    }
    func windowShouldClose(_ sender: NSWindow) -> Bool { closePanel(); return false }
    private func hidePanel() {
        presentationGeneration &+= 1
        if page == .settings { preferences.leavingPage() }
        panel?.orderOut(nil)
        setNoticeVisible(false)
    }

    func windowDidResignKey(_ notification: Notification) {
        monitorButton?.needsDisplay = true
        guard !anchor.isEmpty, panel.isVisible, afterFullScreen == nil, panel.attachedSheet == nil else { return }
        let press = UInt64(CGEventSource.counterForEventType(.combinedSessionState, eventType: .leftMouseDown)) + 1
        let location = NSEvent.pressedMouseButtons & 1 != 0 ? NSEvent.mouseLocation : nil
        dismissPanelOnBlur(press: press, leftPressLocation: location)
    }

    func dismissPanelOnBlur(press: UInt64, leftPressLocation: NSPoint?) {
        // Several focus changes can arrive before the next main-queue turn.
        // Only the latest loss decides whether the status item still owns the click.
        presentationGeneration &+= 1
        let icon = NSRect(x: anchor[0], y: anchor[1], width: anchor[2], height: anchor[3])
        if let point = leftPressLocation, icon.contains(point) { lastBlur = nil; return }
        let generation = presentationGeneration
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.panel.isKeyWindow, self.panel.isVisible, self.panel.attachedSheet == nil,
                  !self.anchor.isEmpty, generation == self.presentationGeneration,
                  !NativeCore.closing || self.closeMayBeCancelled else { return }
            self.lastBlur = press
            self.hidePanel()
        }
    }

    private func finish(forced: Bool = false) {
        // Quit removes egui's child viewport on the next frame, even while a write
        // holds the root open. Closing this draft also cancels its desktop lookup.
        defer { if forced { accountList.closeEditorForQuit() } }
        if forced {
            closeMayBeCancelled = false
            preferences.phoneSetupAvailable = false
            if NativeCore.closing {
                if showingPhoneSetup { leavePhoneSetup(); select(page) }
                refreshControls()
                NativeCore.shortcutsChanged()
                NativeCore.resumeDrain()
                return
            }
        }
        guard !NativeCore.closing else { return }
        leavePhoneSetup()
        if page == .settings { preferences.leavingPage() }
        closeMayBeCancelled = !forced
        NativeCore.drain(when: { [weak self] in
            guard let self else { return true }
            // The user may have opened Devices while a save was finishing. Cancel
            // the current form before exiting and let its accepted work wind down.
            self.preferences.phoneSetupAvailable = false
            if self.showingPhoneSetup { self.leavePhoneSetup(); self.select(self.page) }
            return self.phoneSetup?.pendingExit != true
        }) { [weak self] in
            self?.didFinishClosing = true
            self?.closeMayBeCancelled = false
            self?.retryTimer?.invalidate()
            self?.timer?.invalidate()
            self?.phoneTimer?.invalidate()
            self?.statusExpiry?.invalidate()
            self?.panel?.orderOut(nil)
            NSApp.stop(nil)
            // stop() takes effect at the next event even if no window is visible.
            if let wake = NSEvent.otherEvent(with: .applicationDefined, location: .zero,
                modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0) {
                NSApp.postEvent(wake, atStart: true)
            }
        }
        refreshControls()
        if !didFinishClosing && page == .settings { select(page) }
        NativeCore.shortcutsChanged()
    }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        finish(forced: true)
        return .terminateLater
    }

    private func cancelPendingClose() {
        NativeCore.cancelDrain()
        closeMayBeCancelled = false
        preferences.phoneSetupAvailable = true
        preferences.leavingPage()
        refreshControls()
        NativeCore.shortcutsChanged()
        preferences.refreshTelegramIfDue()
        pollStatus()
    }

    @discardableResult
    func handle(_ message: [String:Any]) -> Bool {
        guard panel != nil, let event = message["event"] as? String else { return false }
        if event == "exit" { finish(forced: true); return true }
        if NativeCore.closing && !closeMayBeCancelled { return false }
        if event == "shortcut" {
            guard accountList.canLaunchShortcut, accessibilityReady, automationReady,
                  panel.attachedSheet == nil, let id = message["id"] as? String,
                  let chord = message["chord"] as? [String: Any] else { return false }
            accountList.launchShortcut(id: id, chord: chord)
            return true
        }
        // A release that already dismissed the panel must not cancel a later Close.
        if event == "toggle", let click = message["press"] as? UInt64, click == lastBlur {
            lastBlur = nil
            return true
        }
        let cancelledClose = NativeCore.closing
        if cancelledClose {
            guard event == "show" || event == "mode" || event == "toggle" else { return false }
            cancelPendingClose()
        }
        switch event {
        case "mode":
            if let mode = message["mode"] as? String { applyMode(mode) }
            // Close left the phone wizard and stopped the 2FA page's service checks.
            // A mode update can keep the same visible window without calling show().
            if cancelledClose && panel.isVisible { select(page) }
        case "show":
            show(message["tab"] as? String == "settings" ? .settings : .accounts)
        case "toggle":
            if panel.isVisible { hidePanel() } else {
                if let mode = message["mode"] as? String { applyMode(mode) }
                show(page)
            }
        default: return false
        }
        return true
    }

    private func applyMode(_ mode: String) {
        let wasPanel = !anchor.isEmpty
        let focused = panel.isKeyWindow
        if mode.hasPrefix("panel:") {
            let fields = mode.dropFirst(6).split(separator: ",").compactMap { Double($0) }.map { CGFloat($0) }
            guard fields.count == 8, fields.allSatisfy({ $0.isFinite }) else { return }
            if panel.styleMask.contains(.fullScreen) {
                deferPanelUntilFullScreenExit(mode) { panel.toggleFullScreen(nil) }
                return
            }
            anchor = fields
        } else if mode == "window" {
            afterFullScreen = nil
            if panel.styleMask.contains(.fullScreen) { return }
            anchor = []
        } else {
            return
        }
        let floating = !anchor.isEmpty
        // A geometry refresh keeps the same presentation. If the panel already
        // lost focus, only an explicit show or a change of mode supersedes it.
        if wasPanel != floating { presentationGeneration &+= 1 }
        if floating { lastWindowSize = nil }
        panel.isFloatingPanel = floating
        panel.styleMask = floating ? [.borderless] : [.titled, .closable, .miniaturizable, .resizable]
        panel.standardWindowButton(.zoomButton)?.isEnabled = false
        panel.isMovable = !floating
        panel.level = floating ? .floating : .normal
        panel.collectionBehavior = floating
            ? [.moveToActiveSpace, .fullScreenAuxiliary, .transient]
            : [.fullScreenNone, .fullScreenDisallowsTiling]
        panel.isOpaque = !floating
        panel.backgroundColor = floating ? .clear : .windowBackgroundColor
        panel.contentView?.subviews.first?.layer?.cornerRadius = floating ? 12 : 0
        panel.title = title
        if wasPanel && !floating { show(page) }
        else if !wasPanel && floating && !focused && panel.isVisible { hidePanel() }
        else { refitWindow() }
    }

    func deferPanelUntilFullScreenExit(_ mode: String, requestExit: () -> Void) {
        let needsExit = afterFullScreen == nil
        afterFullScreen = mode
        if needsExit { requestExit() }
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        guard let mode = afterFullScreen else { refitWindow(); return }
        afterFullScreen = nil
        applyMode(mode)
    }

    func windowDidDeminiaturize(_ notification: Notification) {
        updateContentVisibility()
        if activeView != nil && !NativeCore.closing { select(page) }
    }
    func windowDidMiniaturize(_ notification: Notification) {
        lastWindowSize = nil
        setNoticeVisible(false)
    }
    func windowDidEnterFullScreen(_ notification: Notification) { lastWindowSize = nil }
    func windowDidChangeOcclusionState(_ notification: Notification) { updateContentVisibility() }
    func windowDidChangeScreen(_ notification: Notification) { refitWindow() }
    @objc private func zoomChanged() {
        panel.contentView?.needsLayout = true
        refitWindow()
    }

    private func refitWindow() {
        if activeView != nil { resize(currentController.preferredContentSize.height) }
    }

    private func show(_ destination: Page) {
        presentationGeneration &+= 1
        if panel.isMiniaturized { panel.deminiaturize(nil) }
        select(destination)
        orderFront()
    }

    private func orderFront() {
        if NSApp.isHidden { NSApp.unhide(nil) }
        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        updateContentVisibility()
    }

    private var currentController: NSViewController {
        if !accessibilityReady { return onboarding }
        #if WAAL_DIAGNOSTICS
        if page == .diagnose { return diagnostics }
        #endif
        if page == .settings && showingPhoneSetup, let wizard = phoneSetup { return wizard }
        return page == .settings ? preferences : accountList
    }

    private func select(_ next: Page) {
        if page == .settings && next != .settings {
            leavePhoneSetup()
            preferences.leavingPage()
        }
        page = next
        tabs.selectedSegment = Page.allCases.firstIndex(of: next)!
        let controller = currentController
        if controller === preferences {
            preferences.onPreferredHeight = { [weak self] height in
                guard let self, self.currentController === self.preferences else { return }
                self.resize(height)
            }
        }
        let view = controller.view
        if activeView !== view {
            activeView?.removeFromSuperview()
            host.addSubview(view)
            view.translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                view.topAnchor.constraint(equalTo: host.topAnchor), view.bottomAnchor.constraint(equalTo: host.bottomAnchor),
                view.leadingAnchor.constraint(equalTo: host.leadingAnchor), view.trailingAnchor.constraint(equalTo: host.trailingAnchor)
            ])
            activeView = view
            sizeObserver = controller.observe(\.preferredContentSize, options: [.new]) { [weak self] _, change in
                if let height = change.newValue?.height, height > 0 { self?.resize(height) }
            }
        }
        resize(controller.preferredContentSize.height)
        accountList.presentDesktopFailureIfVisible()
        if controller === preferences && contentIsVisible && preferences.phoneSetupAvailable {
            preferences.becameVisible()
        }
    }

    private func resize(_ preferred: CGFloat) {
        guard !panel.isMiniaturized && !panel.styleMask.contains(.fullScreen) else {
            lastWindowSize = nil
            return
        }
        let zoom = NativeZoom.factor
        let desiredWidth = accountList.preferredContentSize.width * zoom
        let isAnchored = anchor.count == 8
        let gap: CGFloat = isAnchored ? 6 : 0
        let screen = isAnchored ? NSRect(x: anchor[4], y: anchor[5], width: anchor[6], height: anchor[7])
            : (panel.screen ?? NSScreen.main)?.visibleFrame
        let width = min(desiredWidth, max(1, (screen?.width ?? desiredWidth) - 2 * gap))
        contentWidth.constant = width / zoom
        if !accessibilityReady { onboarding.fit(width: contentWidth.constant) }
        let labelWidth = max(1, contentWidth.constant - 18)
        statusLabel.preferredMaxLayoutWidth = labelWidth
        statusHeight?.constant = statusLabel.isHidden ? 0 : 13 + max(22, statusLabel.cell?.cellSize(forBounds:
            NSRect(x: 0, y: 0, width: labelWidth, height: .greatestFiniteMagnitude)).height ?? 22)
        var fitsPage = accessibilityReady
        #if WAAL_DIAGNOSTICS
        if page == .diagnose { fitsPage = false }
        #endif
        let pageHeight = currentController === accountList ? accountList.contentHeight(fitting: contentWidth.constant) : preferred
        let desiredHeight = fitsPage
            ? headerHeight + (statusHeight?.constant ?? 0) + (pageHeight > 0 ? pageHeight : 152)
            : CGFloat(startup["fullWindowHeight"] as? Double ?? 500)
        if isAnchored, let screen {
            panel.contentMinSize = .zero
            panel.contentMaxSize = NSSize(width: 32768, height: 32768)
            maximumContentHeight.constant = max(1, screen.height - 2 * gap) / zoom
            let height = min(desiredHeight, maximumContentHeight.constant) * zoom
            let x = max(screen.minX + gap, min(screen.maxX - width - gap, anchor[0] + anchor[2] / 2 - width / 2))
            let y = max(screen.minY + gap, min(screen.maxY, anchor[1]) - gap - height)
            let frame = NSRect(x: x, y: y, width: width, height: height)
            if panel.frame != frame { panel.setFrame(frame, display: true) }
            return
        }
        let frameTop = panel.frame.maxY
        let titleBar = panel.frameRect(forContentRect: .zero).height
        maximumContentHeight.constant = max(1, (screen?.height ?? 32768) - titleBar) / zoom
        let height = min(desiredHeight, maximumContentHeight.constant) * zoom
        let size = NSSize(width: width, height: height)
        // Keep a manual vertical resize while the window is open. On the next
        // presentation the Rust UI fits the page again, preserving its top edge.
        let actual = panel.contentRect(forFrameRect: panel.frame).size
        let hiddenHeightChanged = !panel.isVisible && abs(actual.height - height) >= 1 / panel.backingScaleFactor
        guard lastWindowSize != size || actual.width != width || hiddenHeightChanged else { return }
        let initial = lastWindowSize == nil
        lastWindowSize = size
        panel.contentMinSize = NSSize(width: width, height: 128 * zoom)
        panel.contentMaxSize = NSSize(width: width, height: 32768 * zoom)
        panel.setContentSize(size)
        if initial && !panel.isVisible { panel.center() }
        else if let screen {
            let x = min(max(panel.frame.minX, screen.minX), screen.maxX - panel.frame.width)
            let y = max(min(frameTop, screen.maxY), screen.minY + panel.frame.height)
            panel.setFrameTopLeftPoint(NSPoint(x: x, y: y))
        }
    }
}

private var owner: NativePanel?

@_cdecl("waal_ui_run")
func runNativeUI(_ bytes: UnsafePointer<CChar>) -> Int32 {
    let json = Data(bytes:bytes,count:strlen(bytes))
    struct Bootstrap: Decodable { let timing: PanelTiming }
    guard let initial = (try? JSONSerialization.jsonObject(with:json)) as? [String:Any],
          let bootstrap = try? JSONDecoder().decode(Bootstrap.self, from: json) else { return 1 }
    let app = NSApplication.shared
    app.appearance = NSAppearance(named: .aqua)
    app.setActivationPolicy(.accessory)
    let delegate = NativePanel(initial, timing: bootstrap.timing)
    owner = delegate
    app.delegate = delegate
    app.run()
    owner = nil
    return delegate.exitCode
}

@_cdecl("waal_ui_event")
func nativeUIEvent(_ bytes: UnsafePointer<CChar>) -> Bool {
    let data = Data(bytes:bytes,count:strlen(bytes))
    guard let message = (try? JSONSerialization.jsonObject(with:data)) as? [String:Any] else { return false }
    // ACK is sent by Rust only after the UI has applied this command on its main thread.
    return DispatchQueue.main.sync { owner?.handle(message) ?? false }
}

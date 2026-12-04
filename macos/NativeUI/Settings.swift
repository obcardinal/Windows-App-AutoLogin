import AppKit

private final class SettingsDocument: NSView {
    override var isFlipped: Bool { true }
}

private final class ServiceHeader: NSStackView {
    private let captions: NSStackView
    private let actions: NSStackView
    private let spacer = NSView()

    init(captions: [NSTextField], controls: [NSView]) {
        self.captions = NSStackView(views: captions)
        actions = NSStackView(views: controls)
        super.init(frame: .zero)
        distribution = .fill
        spacing = 4
        self.captions.spacing = 8
        actions.spacing = 8
        // The Rust Sides header adds its buttons from the trailing edge.
        // Keep that Tab order while AppKit lays the group out right to left.
        actions.userInterfaceLayoutDirection = .rightToLeft
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for view in [self.captions, spacer, actions] { addArrangedSubview(view) }
        self.captions.leadingAnchor.constraint(equalTo: leadingAnchor).isActive = true
        actions.trailingAnchor.constraint(equalTo: trailingAnchor).isActive = true
    }

    required init?(coder: NSCoder) { fatalError("Use init(title:controls:)") }

    func fit(width: CGFloat) {
        let naturalActionsWidth = actions.arrangedSubviews.reduce(CGFloat(0)) { $0 + $1.intrinsicContentSize.width }
            + CGFloat(max(0, actions.arrangedSubviews.count - 1)) * actions.spacing
        let actionLineFits = naturalActionsWidth <= width
        actions.orientation = actionLineFits ? .horizontal : .vertical
        actions.alignment = actionLineFits ? .centerY : .leading
        let items = captions.arrangedSubviews.compactMap { $0 as? NSTextField }
        let captionWidth = items.reduce(CGFloat(0)) { $0 + ceil($1.attributedStringValue.size().width) }
            + CGFloat(max(0, items.count - 1)) * captions.spacing
        let headerFits = naturalActionsWidth + captionWidth + 4 + 2 * spacing <= width
        captions.orientation = captionWidth <= width ? .horizontal : .vertical
        captions.alignment = captionWidth <= width ? .centerY : .leading
        orientation = headerFits ? .horizontal : .vertical
        alignment = headerFits ? .centerY : .notAnAttribute
        spacer.isHidden = !headerFits
    }
}

final class SettingsController: NSViewController {
    var onPreferredHeight: ((CGFloat) -> Void)?
    var onStatus: ((String) -> Void)?
    var phoneSetupAvailable = true {
        didSet {
            let id = NSUserInterfaceItemIdentifier(ServiceAction.phoneDetails.rawValue)
            controlsByID[id]?.isEnabled = phoneSetupAvailable
        }
    }

    private enum Section: Int, CaseIterable {
        case system, windowsApp, security, integrations, twoFactor

        var title: String {
            switch self {
            case .system: return "System"
            case .windowsApp: return "Windows App"
            case .security: return "Security"
            case .integrations: return "Integrations"
            case .twoFactor: return "2FA"
            }
        }
    }

    private enum Preference: Int, CaseIterable {
        case openAtLogin, hideWindow, hideMenuIcon, diagnostics, closeDeviceList, useKeychain, requirePromptFocus
        case codex, cursor, claudeCode, t3Code, hermes

        var key: String {
            switch self {
            case .openAtLogin: return "auto_start"
            case .hideWindow: return "start_minimized"
            case .hideMenuIcon: return "hide_menu_bar_icon"
            case .diagnostics: return "show_menu_diagnostics"
            case .closeDeviceList: return "close_connection_center_after_connect"
            case .useKeychain: return "use_keyring"
            case .requirePromptFocus: return "require_password_prompt_focus"
            case .codex: return "mcp_codex_enabled"
            case .cursor: return "mcp_cursor_enabled"
            case .claudeCode: return "mcp_claude_code_enabled"
            case .t3Code: return "mcp_t3_code_enabled"
            case .hermes: return "mcp_hermes_enabled"
            }
        }

        static let clients: [(id: String, title: String, preference: Preference)] = [
            ("claude-code", "Claude Code", .claudeCode),
            ("codex", "Codex", .codex),
            ("cursor", "Cursor", .cursor),
            ("hermes", "Hermes", .hermes),
            ("t3-code", "T3 Code", .t3Code)
        ]
    }

    private enum TelegramAction: String {
        case check, refresh, begin, cancel, unlink

        var readsStatus: Bool { self == .check || self == .refresh }
    }

    private enum ServiceAction: String {
        case phoneDetails, openTelegram, linkTelegram, cancelTelegram, unlinkTelegram, retryTelegram
    }

    private struct TelegramRetry: Equatable {
        var action: TelegramAction
        var generation: String?
    }

    private struct TelegramCard: Equatable {
        var status: String
        var generation: String?
        var actions: [ServiceAction]
        var retry: TelegramRetry?
        var error: String
        var openError: String
        var closing: Bool
    }

    private var enabled: Set<Preference> = []
    private var pendingPreferences: [Preference: (id: UUID, value: Bool)] = [:]
    private var queuedPreferences: [Preference: (id: UUID, value: Bool)] = [:]
    private var storageReady = true
    private var controlsClosing = false
    private let preview: Bool
    private let pasteboard: NSPasteboard
    private var detectedClients: Set<String>?
    private var clientDiscoveryVisit: Int?
    private var mcpHelpBubble: NativeHelpPopover?
    private var mcpHelpEvents: Any?
    private lazy var mcpToolsInfo: NativeInfoButton = {
        let help = NativeHelp(summary: "Ask your AI assistant to open a VM by company name. It matches the name to the domain in your account email.", sections: [
            ("Open a desktop", "Open the Contoso VM."),
            ("List available accounts", "Which Windows App accounts can I open?")
        ])
        let button = NativeInfoButton(title: "AI request examples", help: help)
        button.execute = { [weak self] in self?.toggleMCPHelp() }
        return button
    }()
    private lazy var copyMCPButton: NativeActionButton = {
        let label = "Copy MCP configuration"
        let button = NativeActionButton(title: "", target: self, action: #selector(copyMCPConfiguration(_:)))
        button.image = NSImage(systemSymbolName: "doc.on.doc", accessibilityDescription: nil)
        button.imagePosition = .imageOnly
        button.bezelStyle = .recessed
        button.showsBorderOnlyWhileMouseInside = true
        button.contentTintColor = NativeTheme.muted
        button.toolTip = label
        button.setNativeAccessibilityLabel(label)
        NSLayoutConstraint.activate([
            button.widthAnchor.constraint(equalToConstant: 30),
            button.heightAnchor.constraint(equalToConstant: 30)
        ])
        return button
    }()
    private var section: Section = .system
    private var phone = ["title": "Checking…", "detail": "iPhone connection", "action": "Connect iPhone…"]
    private var telegramState = "checking"
    private var telegramError = ""
    private var telegramOpenError = ""
    private var pendingGeneration: String?
    private var telegramActions: [TelegramAction] = []
    private var phoneBusy = false
    private var nextTelegramRefresh: DispatchTime?
    private var telegramRetry: TelegramRetry?
    private var twoFactorVisible = false
    private var needsTelegramCheck = false
    private var pageVisit = 0
    private var recoveryHint = "Restart the app to complete password storage recovery."
    private lazy var picker = NativeNavigationControl(labels: Section.allCases.map(\.title),
        trackingMode: .selectOne, target: self, action: #selector(selectSection(_:)))
    private let body = NSStackView()
    private let phoneRow = NSView()
    private let notificationRow = NSView()
    private var displayedPhone: [String: String]?
    private var displayedTelegram: TelegramCard?
    private let scroll = NativeVerticalScrollView()
    private let document = SettingsDocument()
    private var serviceHeaders: [ServiceHeader] = []
    private let cardInset: CGFloat = 9
    private let serviceIconWidth: CGFloat = 16
    private let serviceGap: CGFloat = 8
    private var offsets: [Section: NSPoint] = [:]
    private var controlsByID: [NSUserInterfaceItemIdentifier: NSControl] = [:]

    init(config: [String: Any], preview: Bool = false, pasteboard: NSPasteboard = .general) {
        self.preview = preview
        self.pasteboard = pasteboard
        super.init(nibName: nil, bundle: nil)
        refresh(config: config)
        NativeCore.flushSettings = { [weak self] in self?.flushPreferences() }
    }

    func refresh(config: [String: Any]) {
        guard let settings = config["settings"] as? [String: Any] else { return }
        let ready = config["_storageReady"] as? Bool ?? storageReady
        // A recoverable rejection resets the draft to the authoritative data.
        // After an ambiguous write Rust freezes the last requested settings
        // while the controls explain why further edits require a restart.
        let frozen = !ready && (!pendingPreferences.isEmpty || !storageReady)
        let next = Set(Preference.allCases.filter { key in
            if frozen { return pendingPreferences[key]?.value ?? enabled.contains(key) }
            return (settings[key.key] as? Bool) ?? Preference.clients.contains { $0.preference == key }
        })
        let reason = config["_storageReason"] as? String ?? recoveryHint
        guard next != enabled || storageReady != ready || (!ready && reason != recoveryHint)
            || controlsClosing != NativeCore.closing else { return }
        controlsClosing = NativeCore.closing
        enabled = next
        storageReady = ready
        if !reason.isEmpty { recoveryHint = reason }
        if isViewLoaded { show(section) }
    }
    required init?(coder: NSCoder) { fatalError("Use init()") }

    deinit {
        if let mcpHelpEvents { NSEvent.removeMonitor(mcpHelpEvents) }
    }

    override func loadView() {
        view = NSView(frame: NSRect(x: 0, y: 0, width: 552, height: 228))
        picker.selectedSegment = section.rawValue
        picker.segmentStyle = .capsule
        picker.segmentDistribution = .fillProportionally
        picker.setNativeAccessibilityLabel("Settings section")
        picker.translatesAutoresizingMaskIntoConstraints = false
        body.orientation = .vertical
        body.alignment = .leading
        body.spacing = 6
        body.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(picker)
        scroll.drawsBackground = false
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        scroll.documentView = document
        scroll.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)
        document.addSubview(body)
        NSLayoutConstraint.activate([
            picker.topAnchor.constraint(equalTo: view.topAnchor, constant: 9),
            picker.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            picker.leadingAnchor.constraint(greaterThanOrEqualTo: view.leadingAnchor, constant: 9),
            scroll.topAnchor.constraint(equalTo: picker.bottomAnchor, constant: 10),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -9),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 9),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -9),
            body.topAnchor.constraint(equalTo: document.topAnchor),
            body.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            body.trailingAnchor.constraint(equalTo: document.trailingAnchor)
        ])
        show(section)
    }

    @objc private func selectSection(_ sender: NSSegmentedControl) {
        guard sender === picker else { return }
        // AppKit changes selectedSegment before dispatching a retained AX action.
        guard sender.window != nil, let next = Section(rawValue: sender.selectedSegment) else {
            sender.selectedSegment = section.rawValue
            return
        }
        guard next != section else { return }
        leavingPage()
        show(next)
        becameVisible()
    }

    func becameVisible() {
        if section == .integrations {
            guard !NativeCore.closing, clientDiscoveryVisit != pageVisit else { return }
            let visit = pageVisit
            clientDiscoveryVisit = visit
            NativeCore.request(["op": "settings.mcpClients"]) { [weak self] result in
                guard let self, self.pageVisit == visit, self.section == .integrations else { return }
                switch result {
                case .success(let reply):
                    let clients = (reply["clients"] as? [String]).map { Set($0) }
                    if self.detectedClients != clients {
                        self.detectedClients = clients
                        self.show(.integrations)
                    }
                    if let status = reply["status"] as? String, !status.isEmpty { self.onStatus?(status) }
                case .failure(let error):
                    self.onStatus?(error.localizedDescription)
                }
            }
            return
        }
        guard section == .twoFactor, !twoFactorVisible else { return }
        twoFactorVisible = true
        checkServices()
    }

    func leavingPage() {
        dismissMCPHelp()
        twoFactorVisible = false
        needsTelegramCheck = false
        pageVisit += 1
    }

    @objc private func changePreference(_ sender: NativeSwitch) {
        guard isCurrent(sender), !NativeCore.closing, storageReady, let key = Preference(rawValue: sender.tag) else { return }
        let intent = (id: UUID(), value: sender.state == .on)
        pendingPreferences[key] = intent
        queuedPreferences[key] = intent
        flushPreferences()
    }

    private func flushPreferences() {
        guard !queuedPreferences.isEmpty else { return }
        // Rust gives accepted account edits the next write before rebasing the
        // latest preference values on the resulting configuration.
        NativeCore.flushAccountToggles()
        guard NativeCore.pendingConfigWrites == 0 else { return }
        let edits = queuedPreferences
        queuedPreferences.removeAll()
        var values: [String: Bool] = [:]
        for (key, edit) in edits {
            if storageReady, edit.value != enabled.contains(key) {
                values[key.key] = edit.value
            } else {
                pendingPreferences.removeValue(forKey: key)
            }
        }
        guard !values.isEmpty else {
            if isViewLoaded { show(section) }
            return
        }
        NativeCore.request(["op": "settings.set", "values": values]) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let response):
                if let status = response["status"] as? String, !status.isEmpty { self.onStatus?(status) }
            case .failure(let error):
                self.onStatus?(error.localizedDescription)
                if !NativeCore.closing {
                    // Successful reads deliver the authoritative storage state through didLoadConfig.
                    // A read error alone leaves the previous settings available for another attempt.
                    NativeCore.request(["op": "settings.read"]) { _ in }
                }
            }
            for (key, edit) in edits where self.pendingPreferences[key]?.id == edit.id {
                self.pendingPreferences.removeValue(forKey: key)
            }
            self.show(self.section)
        }
    }

    private func show(_ section: Section) {
        let sameSection = self.section == section
        let updateServices = sameSection && section == .twoFactor
        let telegram = TelegramCard(status: telegramStatus, generation: pendingGeneration,
                                    actions: telegramButtons, retry: telegramActions.isEmpty ? telegramRetry : nil,
                                    error: telegramError, openError: telegramOpenError, closing: NativeCore.closing)
        if updateServices && phone == displayedPhone && telegram == displayedTelegram { return }
        let selection = sameSection ? NativeLabelSelection(in: body, matchingByIdentifier: true) : nil
        if !sameSection { scroll.resetWheel() }
        offsets[self.section] = scroll.contentView.bounds.origin
        let focused = view.window?.firstResponder as? NSControl
        let focusID = sameSection && focused?.isDescendant(of: body) == true ? focused?.identifier : nil
        self.section = section
        if !updateServices {
            if !sameSection { controlsByID.removeAll() }
            serviceHeaders.removeAll()
            displayedPhone = nil
            displayedTelegram = nil
            for item in body.arrangedSubviews {
                body.removeArrangedSubview(item)
                item.removeFromSuperview()
            }
        }
        if let reason = disabledReason, section != .twoFactor {
            body.addArrangedSubview(text(reason, small: true))
        }
        switch section {
        case .system:
            addCard([
                row(.openAtLogin, "Open at Login", "Start Windows App AutoLogin when you sign in."),
                row(.hideWindow, "Hide main window at launch", "Start in the background when you open the app."),
                row(.hideMenuIcon, "Hide menu bar icon", "To restore the icon, reopen the app and turn this off.", showHint: true),
                row(.diagnostics, "Show diagnostic info in menu", "Include password storage status and the last fill result in the menu.")
            ])
        case .windowsApp:
            addCard([row(.closeDeviceList, "Close device list after connecting", "Your remote desktop stays open.", showHint: true)])
        case .security:
            addCard([
                row(.useKeychain, "Use system secure storage", "When off, passwords use an encrypted local file. Its key stays in the system credential store.", showHint: true),
                row(.requirePromptFocus, "Only autofill when Windows App is in front",
                    "When off, AutoLogin can fill a verified password prompt while you work in another app.")
            ])
        case .integrations:
            identify(mcpToolsInfo, as: "mcpToolsInfo")
            mcpToolsInfo.isEnabled = !NativeCore.closing
            let title = NSStackView(views: [text("Local MCP server"), mcpToolsInfo])
            title.alignment = .centerY
            title.spacing = 4
            let server = NSStackView(views: [title, text("Starts when a client connects.", small: true)])
            server.orientation = .vertical
            server.alignment = .leading
            server.spacing = 4
            copyMCPButton.isEnabled = !NativeCore.closing
            identify(copyMCPButton, as: "copyMCPConfiguration")
            let header = NSStackView(views: [server, NSView(), copyMCPButton])
            header.alignment = .centerY
            header.edgeInsets = NSEdgeInsets(top: cardInset, left: 0, bottom: cardInset, right: 4)
            var rows: [NSView] = [header]
            if let detectedClients {
                var missing: [String] = []
                for client in Preference.clients {
                    if detectedClients.contains(client.id) {
                        rows.append(row(client.preference, client.title, "Automatically configure AutoLogin in " + client.title + "."))
                    } else {
                        missing.append(client.title)
                    }
                }
                if !missing.isEmpty {
                    let label = text("Supported apps not found on this Mac: " + missing.joined(separator: ", "), small: true)
                    label.identifier = NSUserInterfaceItemIdentifier("missingMCPClients")
                    let footer = NSStackView(views: [label])
                    footer.edgeInsets = NSEdgeInsets(top: cardInset, left: 0, bottom: cardInset, right: 4)
                    rows.append(footer)
                }
            }
            addCard(rows)
        case .twoFactor:
            if !updateServices {
                addHeading("DEVICES")
                addCard([phoneRow])
                addHeading("NOTIFICATIONS")
                addCard([notificationRow])
            }
            if displayedPhone != phone {
                let phoneButton = button(.phoneDetails, retaining: true)
                phoneButton.isEnabled = phoneSetupAvailable
                setSummary(phoneSummary(button: phoneButton), in: phoneRow)
                displayedPhone = phone
            }
            if displayedTelegram != telegram {
                let usage = telegramState == "pending" ? ["Open Telegram and tap Start to connect."] :
                    ["Can wake your iPhone for faster sign-in.", "Only for Microsoft Authenticator 2FA requests."]
                let sameLink = displayedTelegram?.generation == telegram.generation
                    && displayedTelegram?.closing == telegram.closing
                let sameRetry = sameLink && displayedTelegram?.retry == telegram.retry
                let actions = telegram.actions.map { button($0, retaining: $0 == .retryTelegram ? sameRetry : sameLink) }
                let retry = telegramState == "pending" && telegram.retry != nil
                    ? button(.retryTelegram, retaining: sameRetry) : nil
                if telegram.closing {
                    for action in actions { action.isEnabled = false }
                    retry?.isEnabled = false
                }
                setSummary(telegramSummary(status: telegram.status,
                    details: usage, actions: actions, busy: actions.isEmpty, error: telegram.error,
                    retry: retry, openError: telegram.openError), in: notificationRow)
                displayedTelegram = telegram
            }
            serviceHeaders.removeAll { !$0.isDescendant(of: body) }
        }
        view.layoutSubtreeIfNeeded()
        updateSize()
        let clip = scroll.contentView
        let point = offsets[section] ?? .zero
        clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: point, size: clip.bounds.size)).origin)
        scroll.reflectScrolledClipView(clip)
        if let focusID, let control = controlsByID[focusID], control.isEnabled {
            view.window?.makeFirstResponder(control)
        }
        selection?.restore(in: body)
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        updateSize()
        positionMCPHelp()
    }

    private func toggleMCPHelp() {
        if mcpHelpBubble != nil { dismissMCPHelp(); return }
        guard section == .integrations, isCurrent(mcpToolsInfo),
              let window = view.window, !view.isHiddenOrHasHiddenAncestor else { return }
        let bubble = NativeHelpPopover(title: "What to ask your AI assistant", help: mcpToolsInfo.help, identifier: "mcpToolsHelp")
        view.addSubview(bubble)
        mcpHelpBubble = bubble
        mcpToolsInfo.showingHelp = true
        positionMCPHelp()
        NotificationCenter.default.addObserver(self, selector: #selector(positionMCPHelp),
            name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(self, selector: #selector(dismissMCPHelp),
            name: NSWindow.didResignKeyNotification, object: window)
        mcpHelpEvents = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) {
            [weak self] event in
            guard let self, let bubble = self.mcpHelpBubble, event.window === self.view.window else { return event }
            if event.type == .keyDown {
                if event.keyCode == 53 { self.dismissMCPHelp(); return nil }
            } else if !bubble.bounds.contains(bubble.convert(event.locationInWindow, from: nil))
                        && !self.mcpToolsInfo.bounds.contains(self.mcpToolsInfo.convert(event.locationInWindow, from: nil)) {
                self.dismissMCPHelp()
            }
            return event
        }
    }

    @objc private func positionMCPHelp() {
        guard let bubble = mcpHelpBubble else { return }
        bubble.position(nextTo: mcpToolsInfo, in: view)
    }

    @objc private func dismissMCPHelp() {
        guard let bubble = mcpHelpBubble else { return }
        if let mcpHelpEvents { NSEvent.removeMonitor(mcpHelpEvents) }
        mcpHelpEvents = nil
        NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.removeObserver(self, name: NSWindow.didResignKeyNotification, object: nil)
        bubble.removeFromSuperview()
        mcpHelpBubble = nil
        mcpToolsInfo.showingHelp = false
    }

    private func updateSize() {
        let width = max(1, view.bounds.width - 18)
        let serviceWidth = width - 2 * cardInset - serviceIconWidth - serviceGap - 2 // NSBox borders
        for header in serviceHeaders { header.fit(width: serviceWidth) }
        if document.frame.width != width { document.setFrameSize(NSSize(width: width, height: document.frame.height)) }
        document.layoutSubtreeIfNeeded()
        let contentHeight = ceil(body.fittingSize.height)
        if document.frame.height != contentHeight { document.setFrameSize(NSSize(width: width, height: contentHeight)) }
        let scrollable = contentHeight > scroll.bounds.height + 0.5
        if scroll.hasVerticalScroller != scrollable { scroll.hasVerticalScroller = scrollable }
        let height = ceil(9 + picker.fittingSize.height + 10 + contentHeight + 9)
        let preferred = NSSize(width: view.bounds.width, height: height)
        if preferredContentSize != preferred {
            preferredContentSize = preferred
            onPreferredHeight?(height)
        }
    }

    private func text(_ value: String, small: Bool = false) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: value)
        label.font = NativeTheme.font(small ? 12.5 : 14)
        label.textColor = small ? NativeTheme.muted : NativeTheme.text
        label.isSelectable = true
        label.focusRingType = .none
        label.setContentCompressionResistancePriority(.required, for: .vertical)
        return label
    }

    private func addHeading(_ value: String) {
        let title = text(value, small: true)
        title.attributedStringValue = NativeTheme.sectionHeading(value)
        if let previous = body.arrangedSubviews.last { body.setCustomSpacing(18, after: previous) }
        body.addArrangedSubview(title)
    }

    private var disabledReason: String? {
        if NativeCore.closing { return "Settings cannot be changed while this window is closing." }
        return storageReady ? nil : recoveryHint
    }

    private func row(_ key: Preference, _ title: String, _ hint: String, showHint: Bool = false) -> NSView {
        let state: NSControl.StateValue = (pendingPreferences[key]?.value ?? enabled.contains(key)) ? .on : .off
        let previewLoginItem = preview && key == .openAtLogin
        let editable = disabledReason == nil && !previewLoginItem
        let existing = controlsByID[NSUserInterfaceItemIdentifier(key.key)] as? NativeSwitch
        let toggle = existing.flatMap { $0.isEnabled == editable ? $0 : nil } ?? NativeSwitch()
        toggle.removeFromSuperview()
        toggle.controlSize = .small
        toggle.state = state
        toggle.tag = key.rawValue
        identify(toggle, as: key.key)
        toggle.isEnabled = editable
        toggle.target = self
        toggle.action = #selector(changePreference(_:))
        toggle.setAccessibilityLabel(title)
        toggle.toolTip = disabledReason ?? (previewLoginItem ? "Open at Login is managed by the installed app." : hint)
        let label = text(title)
        if disabledReason != nil { label.alphaValue = 0.5 }
        label.toolTip = toggle.isEnabled ? nil : toggle.toolTip
        let horizontal = NSView()
        for control in [label, toggle] as [NSControl] {
            horizontal.addSubview(control)
            control.translatesAutoresizingMaskIntoConstraints = false
        }
        NSLayoutConstraint.activate([
            horizontal.heightAnchor.constraint(greaterThanOrEqualToConstant: 36),
            label.leadingAnchor.constraint(equalTo: horizontal.leadingAnchor),
            label.trailingAnchor.constraint(lessThanOrEqualTo: toggle.leadingAnchor, constant: -8),
            label.centerYAnchor.constraint(equalTo: horizontal.centerYAnchor),
            label.topAnchor.constraint(greaterThanOrEqualTo: horizontal.topAnchor),
            toggle.trailingAnchor.constraint(equalTo: horizontal.trailingAnchor),
            toggle.centerYAnchor.constraint(equalTo: horizontal.centerYAnchor),
            toggle.widthAnchor.constraint(equalToConstant: toggle.intrinsicContentSize.width),
            toggle.heightAnchor.constraint(equalToConstant: toggle.intrinsicContentSize.height)
        ])
        guard showHint else { return horizontal }
        let detail = text(hint, small: true)
        if disabledReason != nil { detail.alphaValue = 0.5 }
        let stack = NSStackView(views: [horizontal, detail])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 0
        stack.edgeInsets.bottom = 9
        horizontal.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        detail.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -4).isActive = true
        return stack
    }

    private func addCard(_ rows: [NSView]) {
        let box = NSBox()
        box.boxType = .custom
        box.titlePosition = .noTitle
        box.cornerRadius = 10
        box.borderWidth = 1
        let opacity: CGFloat = section != .twoFactor && disabledReason != nil ? 0.5 : 1
        box.borderColor = NativeTheme.stroke.withAlphaComponent(opacity)
        box.fillColor = NSColor.white.withAlphaComponent(opacity)
        box.contentViewMargins = .zero
        if section != .twoFactor { box.toolTip = disabledReason }
        let content = NSStackView()
        content.orientation = .vertical
        content.alignment = .leading
        content.spacing = 0
        // The end of a switch's click target sits four points beyond the painted track and divider.
        let hitInset: CGFloat = section == .twoFactor ? 0 : 4
        for (index, row) in rows.enumerated() {
            if index > 0 {
                let separator = NSView()
                separator.identifier = NSUserInterfaceItemIdentifier("settings.rowDivider")
                separator.heightAnchor.constraint(equalToConstant: 1).isActive = true
                separator.wantsLayer = true
                separator.layer?.backgroundColor = NativeTheme.stroke.withAlphaComponent(0.70 * opacity).cgColor
                content.addArrangedSubview(separator)
                separator.widthAnchor.constraint(equalTo: content.widthAnchor, constant: -hitInset).isActive = true
            }
            content.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
        }
        guard let container = box.contentView else { return }
        container.addSubview(content)
        content.translatesAutoresizingMaskIntoConstraints = false
        let inset = cardInset
        let verticalInset: CGFloat = section == .twoFactor ? cardInset : 0
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: inset),
            content.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: hitInset - inset),
            content.topAnchor.constraint(equalTo: container.topAnchor, constant: verticalInset),
            content.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -verticalInset)
        ])
        body.addArrangedSubview(box)
        box.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
    }

    private func setSummary(_ summary: NSView, in row: NSView) {
        row.subviews.forEach { $0.removeFromSuperview() }
        row.addSubview(summary)
        summary.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            summary.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            summary.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            summary.topAnchor.constraint(equalTo: row.topAnchor),
            summary.bottomAnchor.constraint(equalTo: row.bottomAnchor)
        ])
    }

    private func phoneSummary(button: NSButton) -> NSView {
        let title = text(phone["title"] ?? "iPhone")
        title.identifier = NSUserInterfaceItemIdentifier("phone.title")
        title.textColor = .black
        title.toolTip = title.stringValue
        title.maximumNumberOfLines = 1
        title.lineBreakMode = .byTruncatingTail
        let detail = text(phone["detail"] ?? "", small: true)
        detail.identifier = NSUserInterfaceItemIdentifier("phone.detail")
        let captions = NSStackView(views: [title, detail])
        captions.orientation = .vertical
        captions.alignment = .leading
        captions.spacing = 3
        for field in [title, detail] {
            field.widthAnchor.constraint(equalTo: captions.widthAnchor).isActive = true
            field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        let row = NSStackView(views: [captions, button])
        row.distribution = .fill
        row.alignment = .centerY
        row.spacing = serviceGap
        return row
    }

    private func telegramSummary(status: String, details: [String], actions: [NSButton],
                            busy: Bool = false, error: String = "", retry: NSButton? = nil, openError: String = "") -> NSView {
        let icon = NSImageView()
        icon.image = NativeTheme.icon("contact-telegram", size: serviceIconWidth)
        icon.contentTintColor = .black
        icon.imageScaling = .scaleProportionallyDown
        icon.widthAnchor.constraint(equalToConstant: serviceIconWidth).isActive = true
        icon.heightAnchor.constraint(equalToConstant: serviceIconWidth).isActive = true
        let label = text("Telegram")
        label.textColor = .black
        var controls: [NSView] = actions
        if busy {
            controls.append(NativeSpinner(frame: NSRect(x: 0, y: 0, width: 28, height: 28)))
        }
        let caption = text(status, small: true)
        caption.identifier = NSUserInterfaceItemIdentifier("telegram.status")
        let header = ServiceHeader(captions: [label, caption], controls: controls)
        serviceHeaders.append(header)
        let labels = NSStackView(views: [header])
        labels.orientation = .vertical
        labels.alignment = .leading
        labels.spacing = 2
        labels.setCustomSpacing(3, after: header)
        header.widthAnchor.constraint(equalTo: labels.widthAnchor).isActive = true
        func addDetail(_ value: String, isError: Bool = false) {
            guard !value.isEmpty else { return }
            let line = text(value, small: true)
            if isError { line.textColor = NativeTheme.danger }
            labels.addArrangedSubview(line)
            line.widthAnchor.constraint(equalTo: labels.widthAnchor).isActive = true
        }
        for detail in details { addDetail(detail) }
        addDetail(error, isError: true)
        if let retry { labels.addArrangedSubview(retry) }
        addDetail(openError, isError: true)
        let iconColumn = NSView()
        iconColumn.addSubview(icon)
        icon.translatesAutoresizingMaskIntoConstraints = false
        let row = NSStackView(views: [iconColumn, labels])
        row.alignment = .top
        row.spacing = serviceGap
        NSLayoutConstraint.activate([
            iconColumn.widthAnchor.constraint(equalToConstant: serviceIconWidth),
            icon.leadingAnchor.constraint(equalTo: iconColumn.leadingAnchor),
            icon.centerYAnchor.constraint(equalTo: label.centerYAnchor),
            iconColumn.bottomAnchor.constraint(greaterThanOrEqualTo: icon.bottomAnchor),
            labels.widthAnchor.constraint(equalTo: row.widthAnchor, constant: -serviceIconWidth - serviceGap)
        ])
        return row
    }

    private func button(_ action: ServiceAction, retaining: Bool) -> NSButton {
        let title: String
        switch action {
        case .phoneDetails: title = phone["action"] ?? "Connect iPhone…"
        case .openTelegram: title = "Open Telegram"
        case .linkTelegram: title = "Link Telegram…"
        case .cancelTelegram: title = "Cancel"
        case .unlinkTelegram: title = "Unlink"
        case .retryTelegram: title = "Retry"
        }
        // Keep AppKit's pending press across a status-only redraw. An old page
        // or link generation must never inherit a click intended for its replacement.
        let identifier = NSUserInterfaceItemIdentifier(action.rawValue)
        if retaining, let existing = controlsByID[identifier] as? NSButton, existing.isDescendant(of: body) {
            existing.removeFromSuperview()
            existing.title = title
            return existing
        }
        let button = NativeActionButton(title: title, target: self, action: #selector(chooseService(_:)))
        identify(button, as: action.rawValue)
        button.applyStyle(.secondary)
        button.setContentHuggingPriority(.required, for: .horizontal)
        return button
    }

    @objc private func copyMCPConfiguration(_ sender: NSButton) {
        guard isCurrent(sender), !NativeCore.closing, let executable = Bundle.main.executableURL else { return }
        let server: [String: Any] = ["command": executable.path, "args": ["--mcp"]]
        let config = ["mcpServers": ["windows-app-autologin": server]]
        guard let data = try? JSONSerialization.data(withJSONObject: config,
            options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) else { return }
        pasteboard.clearContents()
        let copied = pasteboard.setString(String(decoding: data, as: UTF8.self), forType: .string)
        onStatus?(copied ? "MCP configuration copied" : "Could not copy MCP configuration.")
    }

    private func identify(_ control: NSControl, as key: String) {
        let id = NSUserInterfaceItemIdentifier(key)
        control.identifier = id
        controlsByID[id] = control
    }

    private func isCurrent(_ control: NSControl) -> Bool {
        guard control.isEnabled, control.window != nil, let id = control.identifier else { return false }
        return controlsByID[id] === control
    }

    @objc private func chooseService(_ sender: NSButton) {
        guard isCurrent(sender), let key = sender.identifier?.rawValue,
              let action = ServiceAction(rawValue: key) else { return }
        switch action {
        case .phoneDetails: NativeCore.openIPhoneSetup(phone["page"] ?? "phones")
        case .openTelegram:
            guard let pendingGeneration else { return }
            openPendingLink(pendingGeneration)
            show(section)
        case .linkTelegram: telegram(.begin)
        case .cancelTelegram:
            if let pendingGeneration { telegram(.cancel, generation: pendingGeneration) }
        case .unlinkTelegram: telegram(.unlink)
        case .retryTelegram: retryTelegram()
        }
    }

    private func checkServices() {
        pollPhoneSummary()
        if telegramActions.isEmpty {
            telegram(.check)
        } else {
            needsTelegramCheck = true
        }
    }

    // Read the same cached DeviceSnapshot as the Rust settings page. A wizard
    // completion can invalidate it after the user has already returned here.
    func pollPhoneSummary() {
        guard twoFactorVisible, !phoneBusy, phoneSetupAvailable else { return }
        let visit = pageVisit
        phoneBusy = true
        NativeCore.request(["op": "settings.phone"]) { [weak self] result in
            guard let self else { return }
            self.phoneBusy = false
            guard self.twoFactorVisible, self.phoneSetupAvailable else { return }
            guard self.pageVisit == visit else { self.pollPhoneSummary(); return }
            var next: [String: String] = [:]
            switch result {
            case .success(let reply):
                for key in ["title", "detail", "action", "page"] { next[key] = reply[key] as? String }
            case .failure(let error):
                next = ["title": "iPhone", "detail": error.localizedDescription, "action": "Connect iPhone…"]
            }
            if self.phone != next {
                self.phone = next
                self.show(.twoFactor)
            }
        }
    }

    private var telegramStatus: String {
        if let action = telegramActions.last {
            switch action {
            case .begin: return "Creating link…"
            case .cancel: return "Canceling…"
            case .unlink: return "Unlinking…"
            case .check: if telegramState == "checking" { return "Checking link…" }
            case .refresh: break
            }
        }
        if telegramState == "checking" { return "Link status unavailable" }
        return ["linked": "Linked", "unlinked": "Not linked", "pending": "Waiting for Start",
                "expired": "Link expired"][telegramState] ?? "Link status unavailable"
    }

    private var telegramButtons: [ServiceAction] {
        let busy = !telegramActions.isEmpty
        if busy && (telegramState != "pending" || !telegramActions.allSatisfy(\.readsStatus)) { return [] }
        if telegramState == "pending", pendingGeneration != nil {
            return [.cancelTelegram, .openTelegram]
        }
        if busy { return [] }
        if telegramRetry != nil { return [.retryTelegram] }
        if telegramState == "linked" { return [.unlinkTelegram] }
        return [.linkTelegram]
    }

    func refreshTelegramIfDue() {
        guard let next = nextTelegramRefresh, next <= .now(), !NativeCore.closing else { return }
        telegram(.refresh)
    }

    private func telegram(_ action: TelegramAction, generation: String? = nil) {
        guard !NativeCore.closing else { return }
        // The Rust bridge executes requests in order. Enqueue the clicked generation
        // immediately so closing the window will drain an accepted cancellation, too.
        guard telegramActions.isEmpty ||
                (action == .cancel && telegramActions.allSatisfy(\.readsStatus)) else { return }
        nextTelegramRefresh = nil
        var command: [String: Any] = ["op": "settings.telegram." + action.rawValue]
        if let generation { command["generation"] = generation }
        let visit = pageVisit
        telegramActions.append(action)
        if twoFactorVisible { show(section) }
        NativeCore.request(command) { [weak self] result in
            guard let self else { return }
            self.telegramActions.removeFirst()
            switch result {
            case .success(let value):
                self.telegramState = value["state"] as? String ?? "unknown"
                let next = value["generation"] as? String
                if next == nil { self.telegramOpenError = "" }
                self.pendingGeneration = next
                self.telegramError = ""
                self.telegramRetry = nil
                if action == .begin, self.pageVisit == visit, self.twoFactorVisible, let next {
                    self.openPendingLink(next)
                }
            case .failure(let error):
                self.telegramError = error.localizedDescription
                self.telegramRetry = TelegramRetry(action: action, generation: generation)
            }
            if self.twoFactorVisible { self.show(.twoFactor) }
            guard self.telegramActions.isEmpty else { return }
            if self.needsTelegramCheck && !NativeCore.closing {
                self.needsTelegramCheck = false
                self.telegram(.check)
            } else if self.pendingGeneration != nil {
                let delay = Int(waal_telegram_refresh_interval_ms(!self.telegramError.isEmpty))
                let deadline = DispatchTime.now() + .milliseconds(delay)
                self.nextTelegramRefresh = deadline
                DispatchQueue.main.asyncAfter(deadline: deadline) { [weak self] in self?.refreshTelegramIfDue() }
            }
        }
    }

    private func openPendingLink(_ generation: String) {
        guard twoFactorVisible, !NativeCore.closing, view.window?.isVisible == true,
              view.window?.isMiniaturized != true else { return }
        let opened = Array(generation.utf8).withUnsafeBufferPointer {
            waal_open_pending_telegram($0.baseAddress, $0.count)
        }
        telegramOpenError = opened ? "" : "Couldn’t open Telegram. Click Open Telegram to try again."
    }
    private func retryTelegram() {
        guard let retry = telegramRetry else { return }
        if telegramState == "pending" {
            telegramRetry = nil
            telegramError = ""
        }
        telegram(retry.action, generation: retry.generation)
    }
}

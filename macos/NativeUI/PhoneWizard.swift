import AppKit

private typealias WizardDescriptor = [String: Any]

private final class WizardDocument: NSView {
    override var isFlipped: Bool { true }
}

private final class WizardProgress: NSStackView {
    private let spinner = NativeSpinner(frame: NSRect(x: 0, y: 0, width: 28, height: 28))
    private let label: NSTextField

    init(label: NSTextField) {
        self.label = label
        super.init(frame: .zero)
        spacing = 8
        addArrangedSubview(spinner)
        addArrangedSubview(label)
    }

    required init?(coder: NSCoder) { fatalError("Use init(label:)") }
    var unwrappedWidth: CGFloat { spinner.frame.width + spacing + ceil(label.attributedStringValue.size().width) }
}

private final class WizardBackButton: NativeActionButton {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown, event.keyCode == 53 else { return super.performKeyEquivalent(with: event) }
        // egui matches Escape with optional Shift/Option on the phone pages.
        guard event.modifierFlags.intersection([.control, .command]).isEmpty,
              isEnabled, window != nil, !isHiddenOrHasHiddenAncestor else { return false }
        return sendAction(action, to: target)
    }
}

private final class DisclosureBody: NSView {
    let rows = NSStackView()

    override init(frame: NSRect) {
        super.init(frame: frame)
        rows.orientation = .vertical
        rows.alignment = .leading
        rows.spacing = 3
        rows.translatesAutoresizingMaskIntoConstraints = false
        addSubview(rows)
        NSLayoutConstraint.activate([
            rows.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 18),
            rows.trailingAnchor.constraint(equalTo: trailingAnchor),
            rows.topAnchor.constraint(equalTo: topAnchor),
            rows.bottomAnchor.constraint(equalTo: bottomAnchor)
        ])
    }

    required init?(coder: NSCoder) { fatalError("Use init(frame:)") }

    override func draw(_ dirtyRect: NSRect) {
        NativeTheme.stroke.withAlphaComponent(0.70).setFill()
        NSRect(x: 8.5, y: 2, width: 1, height: max(0, bounds.height - 2)).fill()
    }
}

private extension NSView {
    var enclosingDisclosure: Bool { self is DisclosureBody || superview?.enclosingDisclosure == true }
}

private final class WizardDisclosureButton: NativeClickButton {
    private var expanded = false
    private var hovered = false
    private var hoverTracking: NSTrackingArea?

    func configure(expanded: Bool) {
        self.expanded = expanded
        if hoverTracking == nil {
            let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                      owner: self, userInfo: nil)
            addTrackingArea(area)
            hoverTracking = area
        }
        font = NativeTheme.font(13, semibold: true)
        isBordered = false
        focusRingType = .none
        invalidateIntrinsicContentSize()
        needsDisplay = true
    }

    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override var intrinsicContentSize: NSSize {
        let text = (title as NSString).size(withAttributes: [.font: font ?? NativeTheme.font(13, semibold: true)])
        return NSSize(width: max(48, 18 + ceil(text.width) + 12), height: max(28, ceil(text.height) + 10))
    }

    override func draw(_ dirtyRect: NSRect) {
        let caption = NSAttributedString(string: title, attributes: [.font: font!, .foregroundColor: NativeTheme.text])
        caption.draw(at: NSPoint(x: 18, y: bounds.midY - caption.size().height / 2))
        let arrow = NSBezierPath()
        let center = bounds.midY
        let top: CGFloat = isFlipped ? -1 : 1
        if expanded {
            arrow.move(to: NSPoint(x: 6, y: center + top * 3))
            arrow.line(to: NSPoint(x: 12, y: center + top * 3))
            arrow.line(to: NSPoint(x: 9, y: center - top * 3))
        } else {
            arrow.move(to: NSPoint(x: 6, y: center - 3))
            arrow.line(to: NSPoint(x: 6, y: center + 3))
            arrow.line(to: NSPoint(x: 12, y: center))
        }
        arrow.close()
        let active = isHighlighted || (window?.isKeyWindow == true && window?.firstResponder === self)
        (hovered || active ? NSColor.black : NativeTheme.rgb(60, 60, 60)).setFill()
        arrow.fill()
    }

    override func mouseEntered(with event: NSEvent) { super.mouseEntered(with: event); hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { super.mouseExited(with: event); hovered = false; needsDisplay = true }
}

// egui hyperlinks also open on a completed middle click.
private final class WizardLinkButton: NativeActionButton, NativeSelectableLink {
    let captionField = NSTextField(labelWithString: "")
    private var pointerInside = false
    private var hover: NSTrackingArea?

    func configure() {
        isBordered = false
        focusRingType = .none
        font = NativeTheme.font(14)
        if hover == nil {
            captionField.isSelectable = true
            captionField.focusRingType = .none
            captionField.setAccessibilityElement(false)
            captionField.translatesAutoresizingMaskIntoConstraints = false
            addSubview(captionField)
            NSLayoutConstraint.activate([
                captionField.leadingAnchor.constraint(equalTo: leadingAnchor),
                captionField.trailingAnchor.constraint(equalTo: trailingAnchor),
                captionField.centerYAnchor.constraint(equalTo: centerYAnchor)
            ])
            let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                      owner: self, userInfo: nil)
            addTrackingArea(area)
            hover = area
        }
        updateCaption()
    }

    private func updateCaption(focused: Bool? = nil) {
        let underline = pointerInside || (focused ?? (window?.firstResponder === self))
        attributedTitle = NSAttributedString(string: title, attributes: [
            .font: NativeTheme.font(14), .foregroundColor: NativeTheme.rgb(0, 155, 255),
            .underlineStyle: underline ? NSUnderlineStyle.single.rawValue : 0
        ])
        if !captionField.attributedStringValue.isEqual(to: attributedTitle) {
            captionField.attributedStringValue = attributedTitle
        }
    }

    override func mouseEntered(with event: NSEvent) { super.mouseEntered(with: event); pointerInside = true; updateCaption() }
    override func mouseExited(with event: NSEvent) { super.mouseExited(with: event); pointerInside = false; updateCaption() }
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { updateCaption(focused: true) }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { updateCaption(focused: false) }
        return accepted
    }

    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override var intrinsicContentSize: NSSize { attributedTitle.size() }
    override func draw(_ dirtyRect: NSRect) {}
    override func hitTest(_ point: NSPoint) -> NSView? {
        super.hitTest(point) == nil ? nil : self
    }

    override func otherMouseDown(with event: NSEvent) {
        if event.buttonNumber == 2 { mouseDown(with: event) } else { super.otherMouseDown(with: event) }
    }
    override func otherMouseDragged(with event: NSEvent) {
        if event.buttonNumber == 2 { mouseDragged(with: event) } else { super.otherMouseDragged(with: event) }
    }
    override func otherMouseUp(with event: NSEvent) {
        if event.buttonNumber == 2 { mouseUp(with: event) } else { super.otherMouseUp(with: event) }
    }
}

final class NativePhoneWizard: NSViewController {
    // egui remembers scroll and disclosure separately for each wizard page for
    // the window's lifetime, even when its device discovery form is recreated.
    final class NavigationState {
        fileprivate var offsets: [String: NSPoint] = [:]
        fileprivate var expanded: Set<String> = []
    }

    weak var popupHost: NSView?
    var onPreferredHeight: ((CGFloat) -> Void)?
    var onClosed: (() -> Void)?
    private(set) var pendingExit = false

    private let heading = NSTextField(labelWithString: "")
    private let back = WizardBackButton()
    private let errorLabel = NSTextField(wrappingLabelWithString: "")
    private let scroll = NativeVerticalScrollView()
    private let document = WizardDocument()
    private let body = NSStackView()
    private var snapshot: WizardDescriptor = [:]
    private var rendered: NSDictionary?
    private var renderedPage = ""
    private var active = false
    private let navigation: NavigationState
    private weak var trackingPicker: NativeChoiceButton?
    private var sectionRows: [Int: NSStackView] = [:]
    private var currentActions: [String: WizardDescriptor] = [:]
    private var actionLines: [NSStackView] = []
    private var pairingSteps: [(row: NSStackView, titleWidth: NSLayoutConstraint, detailWidth: NSLayoutConstraint)] = []
    private var deviceHeader: (stack: NSStackView, actions: NSStackView)?
    private var focusTargets: [NSUserInterfaceItemIdentifier: NSControl] = [:]
    private var showError = ""

    init(navigation: NavigationState = NavigationState()) {
        self.navigation = navigation
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { fatalError("Use init(navigation:)") }

    override func loadView() {
        view = NSView(frame: NSRect(x: 0, y: 0, width: 552, height: 180))
        heading.font = NativeTheme.font(24, semibold: true)
        heading.textColor = NativeTheme.text
        heading.isSelectable = true
        heading.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        back.applyStyle(.secondary)
        back.target = self
        back.action = #selector(backClicked)
        back.keyEquivalent = "\u{1B}"
        back.keyEquivalentModifierMask = []
        let header = NSStackView(views: [heading, NSView(), back])
        header.alignment = .centerY
        header.spacing = 8

        errorLabel.font = NativeTheme.font(14)
        errorLabel.textColor = NativeTheme.danger
        errorLabel.isSelectable = true
        errorLabel.isHidden = true
        let top = NSStackView(views: [header, errorLabel])
        top.orientation = .vertical
        top.alignment = .leading
        top.spacing = 4
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        scroll.documentView = document
        body.orientation = .vertical
        body.alignment = .leading
        body.spacing = 6

        for item in [top, scroll] {
            view.addSubview(item)
            item.translatesAutoresizingMaskIntoConstraints = false
        }
        document.addSubview(body)
        body.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: view.topAnchor, constant: 9),
            top.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 9),
            top.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -9),
            header.widthAnchor.constraint(equalTo: top.widthAnchor),
            header.heightAnchor.constraint(greaterThanOrEqualToConstant: 36),
            errorLabel.widthAnchor.constraint(equalTo: top.widthAnchor),
            scroll.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 6),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -9),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 9),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -9),
            body.topAnchor.constraint(equalTo: document.topAnchor),
            body.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            body.trailingAnchor.constraint(equalTo: document.trailingAnchor)
        ])
    }

    func open(pageHint: String? = nil) {
        active = true
        showError = ""
        request("open", value: pageHint)
    }

    func leave() {
        guard active || pendingExit else { return }
        trackingPicker?.closePopup()
        request("leave")
    }

    func focused() {
        if active { request("focus") }
    }

    func tick() {
        if active || pendingExit { request("tick") }
    }

    func goBack() {
        guard active, back.window != nil, trackingPicker == nil, snapshot["backEnabled"] as? Bool == true,
              back.isEnabled, !back.isHidden else { return }
        request("back")
    }

    @objc private func backClicked() { goBack() }

    private func request(_ action: String, value: String? = nil) {
        do {
            let next = try NativeCore.phoneWizard(action, value: value)
            pendingExit = next["pendingExit"] as? Bool ?? false
            if next["page"] as? String == "closed" {
                let shouldNotify = active
                active = false
                if !renderedPage.isEmpty { navigation.offsets[renderedPage] = scroll.contentView.bounds.origin }
                snapshot = [:]
                rendered = nil
                renderedPage = ""
                currentActions.removeAll()
                trackingPicker?.closePopup()
                if shouldNotify { onClosed?() }
                return
            }
            if action != "tick" || next["page"] as? String != snapshot["page"] as? String { showError = "" }
            snapshot = next
        } catch {
            showError = error.localizedDescription
        }
        if active { render() }
    }

    private func render() {
        let trackedPicker = trackingPicker
        if let picker = trackedPicker {
            guard let id = picker.identifier?.rawValue, let row = currentChoice(id),
                  row["enabled"] as? Bool != false, (row["options"] as? [WizardDescriptor])?.isEmpty == false else {
                picker.closePopup()
                return
            }
        }
        _ = view
        let errorChanged = errorLabel.stringValue != showError
        if errorChanged {
            errorLabel.stringValue = showError
            errorLabel.isHidden = showError.isEmpty
        }
        let page = snapshot["page"] as? String ?? "loading"
        let pageChanged = page != renderedPage
        if rendered?.isEqual(to: snapshot) == true {
            if errorChanged { updateSize() }
            return
        }
        let blocks = snapshot["blocks"] as? [WizardDescriptor] ?? []
        let previous = rendered?["blocks"] as? [WizardDescriptor] ?? []
        let changed = blocks.indices.filter {
            !previous.indices.contains($0) || !(previous[$0] as NSDictionary).isEqual(to: blocks[$0])
        }
        // Pairing and Xcode can finish while the chooser is tracking. Keep the
        // section and its picker attached while refreshing the surrounding form.
        let reuseSections = rendered != nil && !pageChanged && previous.count == blocks.count && changed.allSatisfy {
            sectionRows[$0] != nil && blocks[$0]["trailingActions"] == nil &&
                blocks[$0]["title"] as? String == previous[$0]["title"] as? String
        }
        if !reuseSections, let trackedPicker { trackedPicker.closePopup(); return }
        let oldOrigin = scroll.contentView.bounds.origin
        let selection = pageChanged ? nil : NativeLabelSelection(in: body, matchingByIdentifier: true)
        let responder = view.window?.firstResponder as? NSControl
        let focusID = responder?.isDescendant(of: view) == true ? responder?.identifier : nil
        if pageChanged && !renderedPage.isEmpty { navigation.offsets[renderedPage] = oldOrigin }
        renderedPage = page
        rendered = snapshot as NSDictionary
        heading.stringValue = snapshot["title"] as? String ?? "iPhone connection"
        back.title = snapshot["backTitle"] as? String ?? "Back to Settings"
        back.isHidden = back.title.isEmpty
        back.isEnabled = snapshot["backEnabled"] as? Bool == true
        if pageChanged {
            scroll.resetWheel()
            currentActions.removeAll()
            focusTargets.removeAll()
        }
        if reuseSections {
            for index in changed {
                let stack = sectionRows[index]!
                let anchor = stack.arrangedSubviews.first { trackedPicker === $0 || trackedPicker?.isDescendant(of: $0) == true }
                for child in stack.arrangedSubviews where child !== anchor { child.removeFromSuperview() }
                addRows(blocks[index]["rows"] as? [WizardDescriptor] ?? [], to: stack,
                        prefix: String(index), keeping: trackedPicker)
            }
        } else {
            deviceHeader = nil
            sectionRows.removeAll()
            for child in body.arrangedSubviews { child.removeFromSuperview() }
            for (index, block) in blocks.enumerated() { addBlock(block, index: index) }
        }
        actionLines.removeAll { !$0.isDescendant(of: body) }
        pairingSteps.removeAll { !$0.row.isDescendant(of: body) }
        focusTargets = focusTargets.filter { $0.value.isDescendant(of: body) }
        currentActions = currentActions.filter { focusTargets[NSUserInterfaceItemIdentifier($0.key)] != nil }
        updateSize()
        let clip = scroll.contentView
        let origin = pageChanged ? navigation.offsets[page] ?? .zero : oldOrigin
        clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: origin, size: clip.bounds.size)).origin)
        scroll.reflectScrolledClipView(clip)
        if !pageChanged, trackedPicker == nil, let id = focusID, let control = focusTargets[id], control.isEnabled {
            view.window?.makeFirstResponder(control)
        }
        selection?.restore(in: body)
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        if !snapshot.isEmpty { updateSize() }
    }

    private func updateSize() {
        let width = max(1, view.bounds.width - 18)
        for step in pairingSteps {
            let available = width - 20 - (step.row.enclosingDisclosure ? 18 : 0)
            let horizontal = available >= 300
            let orientation: NSUserInterfaceLayoutOrientation = horizontal ? .horizontal : .vertical
            if step.row.orientation != orientation {
                step.titleWidth.isActive = false
                step.detailWidth.isActive = false
                step.row.orientation = orientation
                step.row.alignment = horizontal ? .firstBaseline : .leading
                step.row.spacing = horizontal ? 14 : 3
                (horizontal ? step.titleWidth : step.detailWidth).isActive = true
            }
        }
        for line in actionLines {
            let needed = line.arrangedSubviews.reduce(CGFloat(max(0, line.arrangedSubviews.count - 1)) * line.spacing) {
                $0 + (($1 as? WizardProgress)?.unwrappedWidth ?? max(0, $1.intrinsicContentSize.width))
            }
            let horizontal = needed <= width - 20 - (line.enclosingDisclosure ? 18 : 0)
            let orientation: NSUserInterfaceLayoutOrientation = horizontal ? .horizontal : .vertical
            if line.orientation != orientation {
                line.orientation = orientation
                line.alignment = horizontal ? .centerY : .leading
                for spacer in line.arrangedSubviews where type(of: spacer) == NSView.self { spacer.isHidden = !horizontal }
            }
        }
        if let (stack, actions) = deviceHeader {
            let horizontal = width - 20 >= actions.fittingSize.width + stack.spacing + 70
            stack.orientation = horizontal ? .horizontal : .vertical
            stack.alignment = horizontal ? .centerY : .leading
        }
        if document.frame.width != width { document.setFrameSize(NSSize(width: width, height: document.frame.height)) }
        document.layoutSubtreeIfNeeded()
        let contentHeight = ceil(body.fittingSize.height)
        if document.frame.height != contentHeight {
            document.setFrameSize(NSSize(width: width, height: contentHeight))
        }
        let errorHeight = errorLabel.isHidden ? 0 : ceil(errorLabel.fittingSize.height) + 4
        let height = 9 + max(36, heading.fittingSize.height, back.isHidden ? 0 : back.fittingSize.height) +
            errorHeight + 6 + contentHeight + 9
        let size = NSSize(width: view.bounds.width, height: max(64, height))
        if preferredContentSize != size {
            preferredContentSize = size
            onPreferredHeight?(size.height)
        }
    }

    private func addBlock(_ block: WizardDescriptor, index: Int) {
        let rows = block["rows"] as? [WizardDescriptor] ?? []
        let name = block["title"] as? String ?? ""
        if let previous = body.arrangedSubviews.last {
            body.setCustomSpacing(name.isEmpty ? 10 : 18, after: previous)
        }
        guard !name.isEmpty || block["card"] as? Bool == true else {
            addRows(rows, to: body, prefix: String(index))
            return
        }
        let box = NSBox()
        box.boxType = .custom
        box.titlePosition = .noTitle
        box.cornerRadius = 10
        box.borderWidth = 1
        box.borderColor = NativeTheme.stroke
        box.fillColor = .white
        box.contentViewMargins = .zero
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 3
        if !name.isEmpty {
            let label = NSTextField(labelWithAttributedString: NativeTheme.sectionHeading(name))
            label.isSelectable = true
            body.addArrangedSubview(label)
        }
        if let trailing = block["trailingActions"] as? [WizardDescriptor] {
            let nameAndStatus = NSStackView()
            nameAndStatus.orientation = .vertical
            nameAndStatus.alignment = .leading
            nameAndStatus.spacing = 0
            addRows(rows, to: nameAndStatus, prefix: String(index))
            let actions = NSStackView()
            addRows(trailing, to: actions, prefix: "\(index).actions", trailingButtons: true)
            actions.setContentHuggingPriority(.required, for: .horizontal)
            actions.setContentCompressionResistancePriority(.required, for: .horizontal)
            nameAndStatus.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let header = NSStackView(views: [nameAndStatus, actions])
            header.spacing = 8
            header.alignment = .centerY
            stack.addArrangedSubview(header)
            header.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            deviceHeader = (header, actions)
        } else {
            sectionRows[index] = stack
            addRows(rows, to: stack, prefix: String(index))
        }
        guard let inner = box.contentView else { return }
        inner.addSubview(stack)
        stack.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: inner.leadingAnchor, constant: 9),
            stack.trailingAnchor.constraint(equalTo: inner.trailingAnchor, constant: -9),
            stack.topAnchor.constraint(equalTo: inner.topAnchor, constant: 9),
            stack.bottomAnchor.constraint(equalTo: inner.bottomAnchor, constant: -9)
        ])
        body.addArrangedSubview(box)
        box.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
    }

    private func addRows(_ rows: [WizardDescriptor], to stack: NSStackView, prefix: String,
                         trailingButtons: Bool = false, keeping trackedPicker: NativeChoiceButton? = nil) {
        var buttons: NSStackView?
        for (index, row) in rows.enumerated() {
            let kind = row["kind"] as? String ?? "text"
            let text = row["text"] as? String ?? ""
            let position = kind == "disclosure" ? "\(renderedPage).\(text)" : String(index)
            let id = row["action"] as? String ?? "\(prefix).\(position)"
            let enabled = row["enabled"] as? Bool ?? true
            if let previous = stack.arrangedSubviews.last {
                if kind == "step" {
                    stack.setCustomSpacing(index > 0 && rows[index - 1]["kind"] as? String == "step" ? 8 : 7, after: previous)
                } else if let extra = (row["spaceBefore"] ?? (index > 0 ? rows[index - 1]["spaceAfter"] : nil)) as? CGFloat {
                    stack.setCustomSpacing(stack.spacing + extra, after: previous)
                }
            }
            if kind != "button" && kind != "link" { buttons = nil }
            if kind == "text" || kind == "progress" || kind == "step" {
                let label = NSTextField(wrappingLabelWithString: text)
                if let labelID = row["labelID"] as? String { label.identifier = NSUserInterfaceItemIdentifier(labelID) }
                let muted = row["muted"] as? Bool == true || row["color"] as? String == "muted"
                label.font = NativeTheme.font(muted ? 12.5 : 14)
                label.textColor = muted ? NativeTheme.muted : NativeTheme.text
                label.isSelectable = true
                label.toolTip = row["help"] as? String
                if row["truncate"] as? Bool == true {
                    label.maximumNumberOfLines = 1
                    label.lineBreakMode = .byTruncatingTail
                }
                label.setContentCompressionResistancePriority(.required, for: .vertical)
                let line: NSView
                if kind == "progress" {
                    let progress = WizardProgress(label: label)
                    if row["inlineActions"] as? Bool == true {
                        let actions = NSStackView(views: [progress])
                        actions.spacing = 8
                        actions.alignment = .centerY
                        stack.addArrangedSubview(actions)
                        actions.widthAnchor.constraint(lessThanOrEqualTo: stack.widthAnchor).isActive = true
                        actionLines.append(actions)
                        buttons = actions
                        continue
                    }
                    line = progress
                } else if kind == "step" {
                    let pairing = renderedPage == "phones"
                    let title = NSTextField(labelWithString: row["label"] as? String ?? "")
                    title.font = NativeTheme.font(14, semibold: pairing)
                    title.textColor = pairing ? NativeTheme.text : .black
                    title.isSelectable = true
                    let columns = NSStackView(views: [title, label])
                    columns.alignment = .firstBaseline
                    columns.spacing = 14
                    let titleWidth = title.widthAnchor.constraint(equalToConstant: pairing ? 88 : 106)
                    titleWidth.isActive = true
                    if pairing {
                        pairingSteps.append((columns, titleWidth, label.widthAnchor.constraint(equalTo: columns.widthAnchor)))
                    }
                    line = columns
                } else {
                    line = label
                }
                stack.addArrangedSubview(line)
                line.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
                continue
            }
            // Discovery updates a picker's options and the controls inside a disclosure.
            // Keep a press on the parent control alive until release.
            let previous = currentActions[id]
            if kind == "choice", let trackedPicker, trackedPicker.identifier?.rawValue == id {
                // AppKit tracks the menu against this exact control. Move the newly drawn
                // preceding rows ahead of its anchor without ever detaching the picker.
                for (offset, view) in Array(stack.arrangedSubviews.dropFirst()).enumerated() {
                    stack.removeArrangedSubview(view)
                    stack.insertArrangedSubview(view, at: offset)
                }
                if (previous as NSDictionary?)?.isEqual(to: row) != true { updateChoices(trackedPicker, row: row) }
                currentActions[id] = row
                continue
            }
            let sameContainer = (kind == "choice" || kind == "disclosure") && previous?["kind"] as? String == kind
                && previous?["enabled"] as? Bool == row["enabled"] as? Bool
            let existing = sameContainer || (previous as NSDictionary?)?.isEqual(to: row) == true
                ? focusTargets[NSUserInterfaceItemIdentifier(id)] : nil
            existing?.removeFromSuperview()
            currentActions[id] = row
            if kind == "choice" {
                let picker = existing as? NativeChoiceButton ?? NativeChoiceButton()
                picker.target = self
                picker.action = #selector(choiceChanged(_:))
                picker.popupHost = popupHost ?? view
                picker.maximumListHeight = 180
                picker.wrapsPopupChoices = row["wrapsOptions"] as? Bool ?? (row["showsLabel"] as? Bool == false)
                picker.popupWillOpen = { [weak self, weak picker] in self?.trackingPicker = picker }
                picker.popupDidClose = { [weak self, weak picker] in self?.didClose(picker) }
                picker.setNativeAccessibilityLabel(text)
                identify(picker, id: id)
                updateChoices(picker, row: row)
                picker.setContentHuggingPriority(.defaultLow, for: .horizontal)
                let control: NSView
                if row["showsLabel"] as? Bool == false {
                    control = picker
                } else {
                    let label = NSTextField(labelWithString: text)
                    label.font = NativeTheme.font(14)
                    label.textColor = NativeTheme.text
                    label.isSelectable = true
                    let line = NSStackView(views: [label, picker])
                    line.alignment = .centerY
                    line.spacing = 8
                    control = line
                }
                stack.addArrangedSubview(control)
                control.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
                continue
            }
            let buttonClass: NativeClickButton.Type
            switch kind {
            case "disclosure": buttonClass = WizardDisclosureButton.self
            case "link": buttonClass = WizardLinkButton.self
            default: buttonClass = NativeActionButton.self
            }
            let button = existing as? NativeClickButton ?? buttonClass.init(title: text, target: self, action: #selector(pressed(_:)))
            button.isEnabled = enabled
            button.toolTip = enabled ? row["help"] as? String : nil
            identify(button, id: id)
            if kind == "disclosure" {
                let open = navigation.expanded.contains(id)
                (button as? WizardDisclosureButton)?.configure(expanded: open)
                button.setAccessibilityRole(.disclosureTriangle)
                button.cell?.setAccessibilityRole(.disclosureTriangle)
                button.setNativeAccessibilityLabel(text)
                button.setAccessibilityExpanded(open)
                button.cell?.setAccessibilityExpanded(open)
                stack.addArrangedSubview(button)
                button.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
                if open {
                    let body = DisclosureBody()
                    stack.addArrangedSubview(body)
                    body.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
                    addRows(row["rows"] as? [WizardDescriptor] ?? [], to: body.rows, prefix: id)
                }
            } else if kind == "button" || kind == "link" {
                if kind == "link" {
                    (button as? WizardLinkButton)?.configure()
                    button.setAccessibilityRole(.link)
                    button.cell?.setAccessibilityRole(.link)
                    button.toolTip = row["url"] as? String
                } else {
                    button.applyStyle(row["primary"] as? Bool == true ? .primary : .secondary)
                }
                let oppositeEnds = row["startSides"] as? Bool == true
                if buttons == nil || oppositeEnds {
                    let line = NSStackView()
                    if trailingButtons { line.userInterfaceLayoutDirection = .rightToLeft }
                    line.spacing = 8
                    line.alignment = .centerY
                    stack.addArrangedSubview(line)
                    if oppositeEnds { line.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
                    actionLines.append(line)
                    buttons = line
                }
                buttons?.addArrangedSubview(button)
                if oppositeEnds { buttons?.addArrangedSubview(NSView()) }
            }
        }
    }

    private func identify(_ control: NSControl, id: String) {
        let identifier = NSUserInterfaceItemIdentifier(id)
        control.identifier = identifier
        focusTargets[identifier] = control
    }

    private func updateChoices(_ picker: NativeChoiceButton, row: WizardDescriptor) {
        guard let menu = picker.menu else { return }
        let options = row["options"] as? [WizardDescriptor] ?? []
        let selected = row["selected"] as? String
        let placeholder = row["placeholder"] as? String ?? "Choose…"
        picker.isEnabled = row["enabled"] as? Bool != false && !options.isEmpty
        let selectedChoice = options.first { $0["id"] as? String == selected }
        let items = options.compactMap { option -> NSMenuItem? in
            guard let id = option["id"] as? String, let title = option["title"] as? String else { return nil }
            let item = menu.items.first { $0.representedObject as? String == id } ?? NSMenuItem()
            item.title = title
            item.representedObject = id
            item.toolTip = option["help"] as? String
            return item
        }
        for item in menu.items where !items.contains(item) { menu.removeItem(item) }
        for (index, item) in items.enumerated() where menu.index(of: item) != index {
            if item.menu === menu { menu.removeItem(item) }
            menu.insertItem(item, at: index)
        }
        picker.select(items.first { $0.representedObject as? String == selected })
        let caption = selectedChoice?["shortTitle"] as? String ?? selectedChoice?["title"] as? String ?? placeholder
        if let cell = picker.cell as? NSPopUpButtonCell {
            cell.usesItemFromMenu = false
            cell.menuItem = NSMenuItem(title: caption, action: nil, keyEquivalent: "")
            cell.setAccessibilityValue(caption)
        }
        picker.setAccessibilityValue(caption)
        picker.reloadPopup()
    }

    @objc private func pressed(_ sender: NSButton) {
        guard active, sender.window != nil, trackingPicker == nil, sender.isEnabled,
              let identifier = sender.identifier, focusTargets[identifier] === sender,
              let row = currentActions[identifier.rawValue] else { return }
        let id = identifier.rawValue
        if row["kind"] as? String == "disclosure" {
            if !navigation.expanded.insert(id).inserted { navigation.expanded.remove(id) }
            rendered = nil
            render()
        } else if let action = row["action"] as? String {
            request(action)
        } else if let link = row["url"] as? String, let url = URL(string: link), url.scheme == "https" {
            NSWorkspace.shared.open(url)
        }
    }

    @objc private func choiceChanged(_ sender: NSPopUpButton) {
        guard active, sender.window != nil, sender.isEnabled, let identifier = sender.identifier, focusTargets[identifier] === sender,
              let row = currentChoice(identifier.rawValue),
              row["enabled"] as? Bool != false, let id = sender.selectedItem?.representedObject as? String,
              (row["options"] as? [WizardDescriptor] ?? []).contains(where: { $0["id"] as? String == id }) else { return }
        request(identifier.rawValue, value: id)
    }

    private func currentChoice(_ action: String) -> WizardDescriptor? {
        func find(_ rows: [WizardDescriptor]) -> WizardDescriptor? {
            for row in rows {
                if row["kind"] as? String == "choice", row["action"] as? String == action { return row }
                if let nested = row["rows"] as? [WizardDescriptor], let choice = find(nested) { return choice }
            }
            return nil
        }
        return find(snapshot["blocks"] as? [WizardDescriptor] ?? [])
    }

    private func didClose(_ picker: NativeChoiceButton?) {
        guard let picker, trackingPicker === picker else { return }
        trackingPicker = nil
        // Let the selection action finish before applying a pending page rebuild.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.active else { return }
            self.render()
        }
    }
}

import AppKit

final class NativePopupNote: NSMenuItem {
    var groupsWithWarnings = false
}

private final class PopupDocument: NSView {
    var warningRect: NSRect? { didSet { needsDisplay = true } }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        guard let warningRect else { return }
        NativeTheme.surface.setFill()
        NSBezierPath(roundedRect: warningRect, xRadius: 6, yRadius: 6).fill()
    }
}

private final class PopupChoice: NativeClickButton {
    let item: NSMenuItem
    let toolbar: Bool
    private(set) var wraps = false
    var selected = false
    private var hovered = false

    init(item: NSMenuItem, toolbar: Bool, owner: NativeChoicePopup) {
        self.item = item
        self.toolbar = toolbar
        super.init(frame: .zero)
        title = item.title
        target = owner
        action = #selector(NativeChoicePopup.choose(_:))
        isBordered = false
        focusRingType = .none
        update(selected: false)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.inVisibleRect, .activeInKeyWindow, .mouseEnteredAndExited],
                                       owner: self, userInfo: nil))
    }
    required init?(coder: NSCoder) { fatalError("Use init(item:toolbar:owner:)") }
    func update(selected: Bool, wraps: Bool = false) {
        self.wraps = wraps
        self.selected = selected
        title = item.title
        isEnabled = item.isEnabled
        toolTip = item.toolTip
        setNativeAccessibilityLabel(item.title)
        setNativeAccessibilityHelp(item.toolTip)
        needsDisplay = true
    }
    override var acceptsFirstResponder: Bool { isEnabled }
    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }
    override func highlight(_ flag: Bool) { super.highlight(flag); needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        let focused = isEnabled && window?.isKeyWindow == true && window?.firstResponder === self
        let active = isEnabled && (isHighlighted || focused)
        let over = isEnabled && hovered
        let fill: NSColor = selected || active ? NativeTheme.accentSoft : (over ? NativeTheme.surface : .clear)
        let outline: NSColor = selected || active ? NativeTheme.accent : (over ? NativeTheme.stroke : .clear)
        let frame = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 6, yRadius: 6)
        fill.setFill()
        frame.fill()
        outline.setStroke()
        frame.stroke()
        let opacity: CGFloat = isEnabled ? 1 : 0.5
        let ink = (toolbar ? (item.tag == -1 ? NativeTheme.accent : NativeTheme.muted) : NativeTheme.text)
            .withAlphaComponent(opacity)
        let icon = toolbar && item.tag == -1 ? NativeTheme.icon("refresh", size: 16) : item.image
        let pad: CGFloat = toolbar ? 8 : 12
        var x = pad
        if let icon {
            let tint = selected || toolbar ? NativeTheme.accent : NativeTheme.muted
            NativeTheme.drawIcon(icon, in: NSRect(x: x, y: bounds.midY - 8, width: 16, height: 16),
                                 color: tint.withAlphaComponent(opacity))
            x += 20
        }
        let caption = attributedTitle(ink)
        let width = max(1, bounds.width - x - pad)
        let h = captionHeight(width: width)
        let area = NSRect(x: x, y: bounds.midY - h / 2, width: width, height: h)
        caption.draw(with: area, options: [.usesLineFragmentOrigin, .usesFontLeading])
    }

    private func attributedTitle(_ color: NSColor) -> NSAttributedString {
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = wraps ? .byWordWrapping : .byTruncatingTail
        return NSAttributedString(string: title, attributes: [.font: NativeTheme.font(toolbar ? 12.5 : 14),
            .foregroundColor: color, .paragraphStyle: paragraph, .ligature: 0])
    }

    func captionHeight(width: CGFloat) -> CGFloat {
        let caption = attributedTitle(NativeTheme.text)
        if !wraps { return ceil(caption.size().height) }
        return ceil(caption.boundingRect(with: NSSize(width: max(1, width), height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading]).height)
    }
}

// One view in the logical window viewport. The menu model carries the same
// selection IDs as the picker. Only its list scrolls as discovery results arrive.
final class NativeChoicePopup: NSView {
    private weak var picker: NativeChoiceButton?
    private let scroll = NativeVerticalScrollView()
    private let document = PopupDocument()
    private let divider = NSView()
    private var toolbar: [PopupChoice] = []
    private var rows: [NSView] = []
    private var warningRows = Set<ObjectIdentifier>()
    private var observers: [NSObjectProtocol] = []
    private var repositioning = false

    init(picker: NativeChoiceButton) {
        self.picker = picker
        super.init(frame: .zero)
        wantsLayer = true
        layer?.backgroundColor = NSColor.white.cgColor
        layer?.borderColor = (picker.popupToolbarTags.isEmpty ? NativeTheme.rgb(190, 190, 190) : NativeTheme.stroke).cgColor
        layer?.borderWidth = 1
        layer?.cornerRadius = picker.popupToolbarTags.isEmpty ? 6 : 9
        layer?.shadowColor = NSColor.black.cgColor
        layer?.shadowOpacity = 25.0 / 255.0
        layer?.shadowRadius = 4
        layer?.shadowOffset = NSSize(width: 6, height: layer?.isGeometryFlipped == true ? 10 : -10)
        setAccessibilityElement(false)
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        scroll.documentView = document
        addSubview(scroll)
        divider.wantsLayer = true
        divider.layer?.backgroundColor = NativeTheme.stroke.cgColor
        addSubview(divider)
    }
    required init?(coder: NSCoder) { fatalError("Use init(picker:)") }
    override var isFlipped: Bool { true }
    deinit { for observer in observers { NotificationCenter.default.removeObserver(observer) } }

    func attach(to host: NSView) {
        host.addSubview(self, positioned: .above, relativeTo: nil)
        // Scrolling, window resizing and interface zoom can change the anchor
        // even when the list of choices hasn't changed.
        var view = picker as NSView?
        while let current = view {
            for name in [NSView.frameDidChangeNotification, NSView.boundsDidChangeNotification] {
                observers.append(NotificationCenter.default.addObserver(forName: name, object: current, queue: nil) {
                    [weak self] _ in self?.position()
                })
            }
            if current === host { break }
            view = current.superview
        }
        reload()
    }

    func reload() {
        guard let picker, let menu = picker.menu else { return }
        let focused = window?.firstResponder as? PopupChoice
        let oldItem = focused?.item
        let offset = scroll.contentView.bounds.origin
        var oldChoices = Dictionary(uniqueKeysWithValues: (toolbar + rows.compactMap { $0 as? PopupChoice }).map {
            (ObjectIdentifier($0.item), $0)
        })
        for row in rows where !(row is PopupChoice) { row.removeFromSuperview() }
        toolbar.removeAll()
        rows.removeAll()
        warningRows.removeAll()
        for item in menu.items where !item.isHidden {
            if picker.popupToolbarTags.contains(item.tag) {
                let button = oldChoices.removeValue(forKey: ObjectIdentifier(item)) ?? PopupChoice(item: item, toolbar: true, owner: self)
                button.update(selected: false)
                toolbar.append(button)
                if button.superview !== self { addSubview(button) }
                continue
            }
            // Group markers in the menu model precede their heading.
            if item.isSeparatorItem { continue }
            let view: NSView
            if item is NativePopupNote || (!item.isEnabled && item.tag == 0 && item.representedObject == nil) {
                let note = item as? NativePopupNote
                let label = NSTextField(wrappingLabelWithString: item.title)
                if let note {
                    label.font = NativeTheme.font(12.5)
                    label.textColor = NativeTheme.muted
                    if note.groupsWithWarnings { warningRows.insert(ObjectIdentifier(label)) }
                }
                else { label.attributedStringValue = NativeTheme.sectionHeading(item.title) }
                label.isSelectable = true
                label.focusRingType = .none
                view = label
            } else {
                let button = oldChoices.removeValue(forKey: ObjectIdentifier(item)) ?? PopupChoice(item: item, toolbar: false, owner: self)
                button.update(selected: item.state == .on || item === picker.selectedItem, wraps: picker.wrapsPopupChoices)
                view = button
            }
            rows.append(view)
            if view.superview !== document { document.addSubview(view) }
        }
        for stale in oldChoices.values { stale.removeFromSuperview() }
        position()
        let clip = scroll.contentView
        clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: offset, size: clip.bounds.size)).origin)
        scroll.reflectScrolledClipView(clip)
        if let oldItem, focused?.window == nil {
            let replacement = choices.first { $0.item === oldItem }
            window?.makeFirstResponder(replacement ?? picker as NSView)
        }
    }

    func position() {
        guard !repositioning, let picker, let host = superview, picker.window === host.window else { return }
        repositioning = true
        defer { repositioning = false }
        let anchor = picker.convert(picker.bounds, to: host)
        let viewport = host.bounds
        let above = max(0, host.isFlipped ? anchor.minY - viewport.minY : viewport.maxY - anchor.maxY)
        let below = max(0, host.isFlipped ? viewport.maxY - anchor.maxY : anchor.minY - viewport.minY)
        let width = min(anchor.width, viewport.width)
        let inset: CGFloat = toolbar.isEmpty ? 7 : 9
        let inner = max(0, width - 2 * inset)
        var y = inset
        if !toolbar.isEmpty {
            var x = inset
            for button in toolbar {
                let natural = ceil(NativeTheme.layoutWidth(button.title, size: 12.5)) + (button.item.tag == -1 ? 36 : 16)
                let w = min(max(0, width - inset - x), natural)
                button.frame = NSRect(x: x, y: y, width: w, height: 28)
                x += w + 8
            }
            y += 28 + 6
            divider.frame = NSRect(x: inset, y: y + 2, width: inner, height: 1)
            y += 6 + 6
        }
        divider.isHidden = toolbar.isEmpty
        var bottom: CGFloat = 0
        var warningsTop: CGFloat?
        for row in rows {
            if bottom > 0 { bottom += 6 }
            let isWarning = warningRows.contains(ObjectIdentifier(row))
            if isWarning && warningsTop == nil { warningsTop = bottom; bottom += 6 }
            let indent: CGFloat = isWarning ? 8 : 0
            let rowWidth = max(0, inner - 2 * indent)
            let height: CGFloat
            if let field = row as? NSTextField {
                height = ceil(field.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: max(1, rowWidth), height: .greatestFiniteMagnitude)).height ?? 17)
            } else if let choice = row as? PopupChoice, choice.wraps {
                height = max(28, choice.captionHeight(width: inner - 24) + 10)
            } else { height = 28 }
            row.frame = NSRect(x: indent, y: bottom, width: rowWidth, height: height)
            bottom += height
        }
        if let warningsTop {
            bottom += 6
            document.warningRect = NSRect(x: 0, y: warningsTop, width: inner, height: bottom - warningsTop)
        } else { document.warningRect = nil }
        // VM discovery explicitly limits its list to the larger side of the picker.
        // The fixed-height phone/team menu instead shifts within the whole viewport.
        let room = picker.maximumListHeight == nil ? max(above, below) : viewport.height
        let listHeight = max(0, min(bottom, picker.maximumListHeight ?? bottom, room - y - inset))
        let height = min(viewport.height, y + listHeight + inset)
        let down = below >= height || above < height
        let originY: CGFloat
        if host.isFlipped { originY = down ? anchor.maxY : anchor.minY - height }
        else { originY = down ? anchor.minY - height : anchor.maxY }
        frame = NSRect(x: max(viewport.minX, min(viewport.maxX - width, anchor.minX)),
                       y: max(viewport.minY, min(viewport.maxY - height, originY)), width: width, height: height)
        scroll.frame = NSRect(x: inset, y: y, width: inner, height: listHeight)
        document.frame = NSRect(x: 0, y: 0, width: inner, height: bottom)
    }

    private var choices: [PopupChoice] { (toolbar + rows.compactMap { $0 as? PopupChoice }).filter(\.isEnabled) }
    var keyboardControls: [NSControl] { choices }

    func isChoice(at view: NSView?) -> Bool {
        guard let row = view as? PopupChoice else { return false }
        return row.isEnabled && row.isDescendant(of: self)
    }

    @objc func choose(_ sender: NSButton) {
        guard let row = sender as? PopupChoice, let picker, picker.isEnabled, picker.popupIsOpen,
              row.isDescendant(of: self), row.isEnabled, row.item.menu === picker.menu, row.item.isEnabled else { return }
        if row.toolbar, let embedded = row.item.view?.subviews.compactMap({ $0 as? NSButton }).first {
            if embedded.isEnabled { embedded.sendAction(embedded.action, to: embedded.target) }
            return
        }
        picker.select(row.item)
        picker.closePopup()
        picker.sendAction(picker.action, to: picker.target)
    }

    func handleKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown, let picker else { return false }
        if event.keyCode == 53 { picker.closePopup(); return true }
        // Tab, arrows and activation use the window's ordinary widget order.
        // Opening the picker does not move focus into its first item.
        return false
    }
}

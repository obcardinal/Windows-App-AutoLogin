import AppKit

struct NativeHelp {
    let summary: String
    let sections: [(heading: String, body: String)]

    var accessibilityText: String {
        ([summary] + sections.map { $0.heading + "\n" + $0.body }).joined(separator: "\n\n")
    }
}

final class NativeHelpPopover: NSView {
    private final class Document: NSStackView {
        override var isFlipped: Bool { true }
    }

    private let stack = Document()
    private let scroll = NSScrollView()
    private var sectionBodies: [NSTextField] = []
    private lazy var documentWidth = stack.widthAnchor.constraint(equalToConstant: 1)
    private let inset: CGFloat = 12

    init(title: String, help: NativeHelp, identifier: String) {
        super.init(frame: .zero)
        scroll.identifier = NSUserInterfaceItemIdentifier(identifier)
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

        func addText(_ value: String, size: CGFloat, color: NSColor = NativeTheme.text, bold: Bool = false) -> NSTextField {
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
            _ = addText(section.heading, size: 12, color: NativeTheme.muted, bold: true)
            let body = addText(section.body, size: 13)
            sectionBodies.append(body)
            stack.setCustomSpacing(9, after: body)
        }
    }

    required init?(coder: NSCoder) { fatalError("Use init(title:help:identifier:)") }

    override func draw(_ dirtyRect: NSRect) {
        let outline = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        NSColor.white.setFill()
        outline.fill()
        NativeTheme.stroke.setStroke()
        outline.stroke()
    }

    func updateBodies(_ help: NativeHelp) {
        for (field, section) in zip(sectionBodies, help.sections) where field.stringValue != section.body {
            NativeLabelSelection.updateValue(of: field, to: section.body)
        }
    }

    func position(nextTo button: NSView, in surface: NSView) {
        let anchor = button.convert(button.bounds, to: surface)
        let size = fit(in: surface.bounds.size)
        let y = anchor.minY >= size.height + 4 ? anchor.minY - size.height - 4 : anchor.maxY + 4
        frame = NSRect(x: max(0, min(anchor.minX, surface.bounds.maxX - size.width)),
                       y: max(0, min(y, surface.bounds.maxY - size.height)),
                       width: size.width, height: size.height)
    }

    private func fit(in available: NSSize) -> NSSize {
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

final class NativeInfoButton: IconButton {
    var help: NativeHelp {
        didSet { setNativeAccessibilityHelp(help.accessibilityText) }
    }

    init(title: String, help: NativeHelp) {
        self.help = help
        super.init(symbol: "info", help: "About " + title)
        setNativeAccessibilityHelp(help.accessibilityText)
        NSLayoutConstraint.activate([
            widthAnchor.constraint(equalToConstant: 24),
            heightAnchor.constraint(equalToConstant: 28)
        ])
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
        layer?.borderColor = (active ? NativeTheme.accent : NativeTheme.stroke).cgColor
        layer?.borderWidth = showFrame ? 1 : 0
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; updateAppearance() }
    override func mouseExited(with event: NSEvent) { hovered = false; updateAppearance() }
    override func highlight(_ flag: Bool) { super.highlight(flag); updateAppearance() }
}

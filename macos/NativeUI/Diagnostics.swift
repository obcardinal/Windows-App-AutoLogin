#if WAAL_DIAGNOSTICS
import AppKit

private final class DiagnosticPage: NSView {
    var onWidthChange: ((CGFloat) -> Void)?
    override func setFrameSize(_ size: NSSize) {
        let previous = frame.width
        super.setFrameSize(size)
        if previous != size.width { onWidthChange?(size.width) }
    }
}

// egui lays a card out with the available page width, then paints the frame
// around the occupied content. Shrinking the layout before wrapping changes
// which words or actions fit on its last line.
private final class DiagnosticCard: NSView {
    private let layoutWidth: (CGFloat) -> CGFloat
    private let radius: CGFloat
    init(_ card: NSView, compact: Bool = false, layoutWidth: @escaping (CGFloat) -> CGFloat) {
        self.layoutWidth = layoutWidth
        radius = compact ? 10 : 8
        super.init(frame: .zero)
        card.layer?.backgroundColor = nil
        card.layer?.borderWidth = 0
        addSubview(card)
        card.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            card.leadingAnchor.constraint(equalTo: leadingAnchor), card.trailingAnchor.constraint(equalTo: trailingAnchor),
            card.topAnchor.constraint(equalTo: topAnchor), card.bottomAnchor.constraint(equalTo: bottomAnchor)
        ])
    }
    required init?(coder: NSCoder) { fatalError("Use init(_:compact:layoutWidth:)") }
    override func layout() { super.layout(); needsDisplay = true }
    override func draw(_ dirtyRect: NSRect) {
        let rect = NSRect(x: 0, y: 0, width: min(bounds.width, layoutWidth(bounds.width)), height: bounds.height)
        let path = NSBezierPath(roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), xRadius: radius - 0.5, yRadius: radius - 0.5)
        NSColor.white.setFill()
        path.fill()
        NativeTheme.stroke.setStroke()
        path.stroke()
    }
}

// Keep the same controls and keyboard order across both Rust header layouts.
private final class DiagnosticHeader: NSView {
    private let title: NSTextField
    private let subtitle: NSTextField
    private let buttons: [NativeActionButton]
    private var availableWidth: CGFloat = 1
    override var isFlipped: Bool { true }

    init(title: NSTextField, subtitle: NSTextField, buttons: [NativeActionButton]) {
        self.title = title
        self.subtitle = subtitle
        self.buttons = buttons
        super.init(frame: .zero)
        addSubview(title)
        addSubview(subtitle)
        for button in buttons { addSubview(button) }
        setContentHuggingPriority(.required, for: .vertical)
        setContentCompressionResistancePriority(.required, for: .vertical)
    }
    required init?(coder: NSCoder) { fatalError("Use init(title:subtitle:buttons:)") }

    // ActionButton creates its own egui scope. In horizontal_wrapped the
    // caption wraps inside the remaining space, but the button stays on that
    // row. Once space runs out, each scalar occupies its own line.
    private func wrappedTitle(_ button: NSButton, available: CGFloat) -> (lines: [String], size: NSSize) {
        let fontSize = button.font!.pointSize
        let lineHeight = (fontSize * 1.2).rounded(.up)
        let limit = max(0, available - 24)
        let glyphs = Array(button.title)
        let advances = glyphs.map { NativeTheme.layoutWidth(String($0), size: fontSize) }
        var rows: [String] = [], widest: CGFloat = 0, start = 0
        while start < glyphs.count {
            var end = start, lastSpace: Int?, used: CGFloat = 0
            while end < glyphs.count && (end == start || used + advances[end] <= limit) {
                used += advances[end]
                if glyphs[end].isWhitespace { lastSpace = end }
                end += 1
            }
            if end < glyphs.count, let lastSpace { end = lastSpace + 1 }
            rows.append(String(glyphs[start..<end]))
            widest = max(widest, advances[start..<end].reduce(0, +))
            start = end
        }
        return (rows, NSSize(width: widest + 24, height: max(28, CGFloat(rows.count) * lineHeight + 10)))
    }

    @discardableResult
    private func arrange(place: Bool) -> NSSize {
        let width = availableWidth
        let spacing: CGFloat = 8
        let sizes = buttons.map(\.intrinsicContentSize)
        let wide = width >= 620
        let actionsWidth = min(360, max(190, width * 0.34))
        let textWidth = wide ? max(180, width - actionsWidth - 12) : width
        let titleHeight = title.intrinsicContentSize.height
        let titleY: CGFloat = wide ? 14 : 0
        let subtitleY = titleY + titleHeight + 10
        let subtitleHeight = ceil(subtitle.cell!.cellSize(forBounds:
            NSRect(x: 0, y: 0, width: textWidth, height: .greatestFiniteMagnitude)).height)
        let textHeight = subtitleY + subtitleHeight
        if place {
            title.frame = NSRect(x: 0, y: titleY, width: textWidth, height: titleHeight)
            subtitle.frame = NSRect(x: 0, y: subtitleY, width: textWidth, height: subtitleHeight)
        }
        var x = wide ? width : 0, y = wide ? 0 : textHeight + 16
        var rowHeight: CGFloat = 0
        for (button, natural) in zip(buttons, sizes) {
            var size = natural
            var rows: [String] = []
            if wide {
                x -= size.width
                y = max(0, (textHeight - size.height) / 2)
            } else if x + size.width > width {
                (rows, size) = wrappedTitle(button, available: width - x)
            }
            if place {
                button.titleRows = rows
                button.frame = NSRect(origin: NSPoint(x: x, y: y), size: size)
            }
            x += wide ? -spacing : size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
        return NSSize(width: wide ? width : max(width, x - spacing), height: wide ? max(textHeight, rowHeight) : y + rowHeight)
    }

    func fit(available: CGFloat) -> CGFloat {
        availableWidth = max(1, available)
        invalidateIntrinsicContentSize()
        needsLayout = true
        return arrange(place: false).width
    }
    override var intrinsicContentSize: NSSize {
        NSSize(width: NSView.noIntrinsicMetric, height: arrange(place: false).height)
    }
    override func setFrameSize(_ newSize: NSSize) {
        let previousWidth = frame.width
        super.setFrameSize(newSize)
        if newSize.width != previousWidth { invalidateIntrinsicContentSize() }
    }
    override func layout() {
        super.layout()
        arrange(place: true)
    }

    func occupiedWidth(_ available: CGFloat) -> CGFloat {
        if availableWidth >= 620 { return available }
        return max(NativePageCard.textWidth(subtitle, upTo: availableWidth) - 4,
                   NativePageCard.textWidth(title, upTo: availableWidth) - 4, buttons.map(\.frame.maxX).max() ?? 0)
    }
}

// egui gives a word boundary in a diagnostic identifier (e.g. "lookup_")
// priority over splitting its next word. TextKit treats the whole identifier
// as one word. Trailing glyph spacing gives it the same discretionary breaks
// without inserting newlines into the selectable or accessible key.
private final class DiagnosticKeyField: NSTextField {
    private var capacity: Int?
    private var keyFont: NSFont { font ?? NativeTheme.monospace(15.75) }
    private var advance: CGFloat { ("0" as NSString).size(withAttributes: [.font: keyFont]).width }
    var naturalWidth: CGFloat { ceil(CGFloat(stringValue.utf16.count) * advance) + 4 }

    func wrap(to width: CGFloat) {
        let advance = self.advance
        let columns = max(1, Int((max(1, width - 4) / advance).rounded(.down)))
        let text = stringValue as NSString
        let newCapacity = min(columns, text.length)
        guard newCapacity != capacity else { return }
        let wasWrapped = capacity != nil
        capacity = newCapacity
        if columns >= text.length && !wasWrapped { return }
        let styled = NSMutableAttributedString(string: stringValue, attributes: [.font: keyFont, .foregroundColor: NativeTheme.text])
        var start = 0
        while start + columns < text.length {
            let available = NSRange(location: start, length: columns)
            let underscore = text.range(of: "_", options: .backwards, range: available)
            let end = underscore.location == NSNotFound ? NSMaxRange(available) : NSMaxRange(underscore)
            if end < NSMaxRange(available) {
                let padding = CGFloat(columns - (end - start)) * advance
                styled.addAttribute(.kern, value: padding, range: NSRange(location: end - 1, length: 1))
            }
            start = end
        }
        displayCaption(styled)
    }
}

private final class DiagnosticValueField: NSTextField {
    private var inset: CGFloat = 0
    private var styledValue: String?
    private var valueFont: NSFont { font ?? .systemFont(ofSize: 14) }

    func setFirstLineInset(_ next: CGFloat) {
        let text = stringValue
        if next == 0 && inset == 0 { return }
        guard next != inset || styledValue?.utf8.elementsEqual(text.utf8) != true else { return }
        inset = next
        styledValue = text
        guard !text.isEmpty else { return }
        let style = NSMutableParagraphStyle()
        style.firstLineHeadIndent = next
        style.lineBreakMode = .byWordWrapping
        let first = (text as NSString).paragraphRange(for: .init(location: 0, length: 0))
        let value = NSMutableAttributedString(string: text, attributes: [.font: valueFont, .foregroundColor: textColor ?? NSColor.labelColor])
        value.addAttribute(.paragraphStyle, value: style, range: first)
        displayCaption(value)
    }

    var naturalWidth: CGFloat {
        // Measuring the cell's styled value would include the preceding key.
        ceil((stringValue as NSString).size(withAttributes: [.font: valueFont]).width) + 4
    }

    var firstWordWidth: CGFloat {
        let word = stringValue.prefix { !$0.isWhitespace }
        return ceil((String(word) as NSString).size(withAttributes: [.font: valueFont]).width) + 4
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        let top = isFlipped ? local.y - bounds.minY : bounds.maxY - local.y
        if inset > 0, local.x < inset, top < ceil(valueFont.ascender - valueFont.descender + valueFont.leading) { return nil }
        return super.hitTest(point)
    }
}

// Rust renders each key and value as a separate selectable label on a wrapping row.
final class DiagnosticFields: NSView {
    private var lines: [[NSTextField]] = []
    private let placeholder: String
    override var isFlipped: Bool { true }

    init(placeholder: String) {
        self.placeholder = placeholder
        super.init(frame: .zero)
        setContentCompressionResistancePriority(.required, for: .vertical)
        show(nil)
    }
    required init?(coder: NSCoder) { fatalError("Use init(placeholder:)") }

    func occupiedWidth(_ available: CGFloat) -> CGFloat {
        let used = lines.map { line -> CGFloat in
            guard let key = line[0] as? DiagnosticKeyField, let value = line.last as? DiagnosticValueField else {
                return NativePageCard.textWidth(line[0], upTo: available) - 4
            }
            return key.naturalWidth - 4 + 8 + value.naturalWidth
        }.max() ?? 0
        return min(available, used)
    }

    func show(_ rows: [[String]]?) {
        let pairs = rows?.filter { $0.count == 2 }
        if let pairs, lines.count == pairs.count,
           zip(lines, pairs).allSatisfy({ $0.count == 2 && $0[0].stringValue == $1[0] + ":" }) {
            for (line, pair) in zip(lines, pairs) where !line[1].stringValue.utf8.elementsEqual(pair[1].utf8) {
                NativeLabelSelection.updateValue(of: line[1], to: pair[1])
            }
            invalidateIntrinsicContentSize()
            needsLayout = true
            return
        }
        let selection = NativeLabelSelection(in: self)
        for field in lines.joined() { field.removeFromSuperview() }
        func field(_ text: String, key: Bool = false) -> NSTextField {
            let field = key ? DiagnosticKeyField(wrappingLabelWithString: text) :
                (pairs == nil ? NSTextField(wrappingLabelWithString: text) : DiagnosticValueField(wrappingLabelWithString: text))
            field.isSelectable = true
            field.allowsEditingTextAttributes = pairs != nil
            field.focusRingType = .none
            field.font = key ? NativeTheme.monospace(15.75) : NativeTheme.font(14)
            field.textColor = NativeTheme.text
            addSubview(field)
            return field
        }
        if let pairs {
            lines = pairs.map { [field($0[0] + ":", key: true), field($0[1])] }
        } else {
            let hint = NativePageCard.caption(placeholder, muted: true)
            addSubview(hint)
            lines = [[hint]]
        }
        invalidateIntrinsicContentSize()
        needsLayout = true
        selection?.restore(in: self)
    }

    @discardableResult
    private func measure(place: Bool) -> CGFloat {
        let width = max(1, bounds.width)
        var y: CGFloat = 0
        func size(_ field: NSTextField, width: CGFloat) -> NSSize {
            let box = NSRect(x: 0, y: 0, width: width, height: .greatestFiniteMagnitude)
            return .init(width: width, height: ceil(field.cell!.cellSize(forBounds: box).height))
        }
        for (index, line) in lines.enumerated() {
            if index != 0 { y += 6 }
            let key = line[0]
            (key as? DiagnosticKeyField)?.wrap(to: width)
            let naturalKeyWidth = (key as? DiagnosticKeyField)?.naturalWidth ?? ceil(key.cell!.cellSize.width)
            let keySize = size(key, width: min(width, max(1, naturalKeyWidth)))
            if place { key.frame = .init(origin: .init(x: 0, y: y), size: keySize) }
            guard let value = line.last as? DiagnosticValueField else { y += keySize.height; continue }
            let gap: CGFloat = 8
            var inset = keySize.width - 4 + gap // only the visible key precedes the gap
            var valueY = y
            // If the key itself wraps, the value can start after its final
            // glyph on the last line, just as it can after a single-line key.
            if naturalKeyWidth > width {
                let measured = LabelCellLayout(key, bounds: .init(origin: .zero, size: keySize))
                let glyphs = measured.layout.glyphRange(for: measured.box)
                if glyphs.length > 0 {
                    let last = measured.layout.lineFragmentUsedRect(forGlyphAt: NSMaxRange(glyphs) - 1, effectiveRange: nil)
                    inset = ceil(last.maxX) + keySize.width - measured.box.size.width + gap
                    valueY += last.minY
                }
            }
            let valueWidth = value.naturalWidth
            let wraps = inset + valueWidth > width
            let nextLine = wraps && inset + value.firstWordWidth > width
            value.setFirstLineInset(wraps && !nextLine ? inset : 0)
            let valueSize = size(value, width: wraps ? width : valueWidth)
            if place {
                value.frame = .init(origin: .init(x: wraps ? 0 : inset, y: nextLine ? y + keySize.height : valueY), size: valueSize)
            }
            y = max(y + 28, nextLine ? y + keySize.height + valueSize.height : max(y + keySize.height, valueY + valueSize.height))
        }
        return y
    }
    override var intrinsicContentSize: NSSize {
        NSSize(width: NSView.noIntrinsicMetric, height: measure(place: false))
    }
    override func setFrameSize(_ size: NSSize) {
        let oldWidth = frame.width
        super.setFrameSize(size)
        if size.width != oldWidth { invalidateIntrinsicContentSize() }
    }
    override func layout() {
        super.layout()
        measure(place: true)
    }
}

final class DiagnosticsController: NSViewController {
    var onStatus: ((String) -> Void)?
    var snapshot: () -> [String: Any] = { [:] }
    private let pasteboard: NSPasteboard
    private let refresh = NativeActionButton(title: "Refresh Status", target: nil, action: nil)
    private let run = NativeActionButton(title: "Run Diagnosis", target: nil, action: nil)
    private let copy = NativeActionButton(title: "Copy Output", target: nil, action: nil)
    private let clear = NativeActionButton(title: "Clear Diagnosis", target: nil, action: nil)
    private let runWhenEmpty = NativeActionButton(title: "Run Diagnosis", target: nil, action: nil)
    private let statusFields = DiagnosticFields(placeholder: "Refresh status to inspect the bundled app identity and visible prompt state.")
    private let lastFields = DiagnosticFields(placeholder: "No fill attempt has been reported yet.")
    private let statusProgress = NSStackView()
    private let runningState = NSStackView()
    private let emptyState = NSStackView()
    private let scroll = NativeVerticalScrollView()
    private let report = NativeLabelTextView()
    private let outputCard = NSView()
    private var running = false
    private var refreshing = false
    private var output = ""
    private var outputScrollOffset: CGFloat = 0
    private var attempt: String?
    private var fillFields: [[String]]?

    init(pasteboard: NSPasteboard = .general) {
        self.pasteboard = pasteboard
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { fatalError("Use init(pasteboard:)") }

    override func loadView() {
        func progress(_ line: NSStackView, _ title: String) {
            let spinner = NSProgressIndicator()
            spinner.style = .spinning
            spinner.controlSize = .small
            spinner.sizeToFit()
            spinner.startAnimation(nil)
            line.addArrangedSubview(spinner)
            line.addArrangedSubview(NativePageCard.caption(title))
            line.spacing = 6
        }
        let title = NativePageCard.caption("Diagnose", heading: true)
        let detail = NativePageCard.caption("Inspect Windows App windows and accessibility elements on macOS.", muted: true)
        let header = DiagnosticHeader(title: title, subtitle: detail, buttons: [refresh, run, copy, clear])
        for (button, action) in [(refresh, #selector(refreshStatus)), (run, #selector(runDiagnosis)),
                                 (runWhenEmpty, #selector(runDiagnosis)), (copy, #selector(copyOutput)),
                                 (clear, #selector(clearOutput))] {
            button.target = self
            button.action = action
            button.applyStyle(button === run || button === runWhenEmpty ? .primary : .secondary)
        }
        progress(statusProgress, "Refreshing status...")
        runningState.orientation = .vertical
        runningState.alignment = .leading
        runningState.spacing = 6
        progress(runningState, "Running diagnosis...")
        runningState.addArrangedSubview(NativePageCard.caption("Reading visible windows and accessibility elements.", muted: true))
        let hint = NativePageCard.caption("Run a diagnosis to inspect visible Windows App windows and controls.", muted: true)
        hint.alignment = .center
        emptyState.orientation = .vertical
        emptyState.alignment = .centerX
        emptyState.spacing = 6
        for item in [NativePageCard.caption("No diagnostic output", heading: true), hint, runWhenEmpty] as [NSView] {
            emptyState.addArrangedSubview(item)
        }
        emptyState.setCustomSpacing(12, after: hint)
        hint.widthAnchor.constraint(equalTo: emptyState.widthAnchor, constant: -34).isActive = true
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        report.isEditable = false
        report.isSelectable = true
        report.copyPasteboard = pasteboard
        report.drawsBackground = false
        report.isVerticallyResizable = true
        report.autoresizingMask = [.width]
        report.textContainer?.widthTracksTextView = true
        report.textContainerInset = .zero
        report.textContainer?.lineFragmentPadding = 0
        report.font = NativeTheme.monospace(15.75)
        report.textColor = NativeTheme.text
        scroll.documentView = report
        let heading = NativePageCard.stack([header])
        let runtime = NativePageCard.stack([NativePageCard.caption("Runtime status", heading: true), statusProgress, statusFields], compact: true)
        let last = NativePageCard.stack([NativePageCard.caption("Last fill attempt", heading: true), lastFields], compact: true)
        header.widthAnchor.constraint(equalTo: heading.widthAnchor, constant: -34).isActive = true
        statusFields.widthAnchor.constraint(equalTo: runtime.widthAnchor, constant: -26).isActive = true
        lastFields.widthAnchor.constraint(equalTo: last.widthAnchor, constant: -26).isActive = true
        for card in [runningState, emptyState] {
            NativePageCard.style(card)
            card.edgeInsets = NSEdgeInsets(top: 15, left: 17, bottom: 15, right: 17)
        }
        let headingCard = DiagnosticCard(heading) { header.occupiedWidth(max(1, $0 - 34)) + 34 }
        func reportCard(_ stack: NSStackView, _ fields: DiagnosticFields) -> DiagnosticCard {
            let heading = stack.arrangedSubviews[0] as! NSTextField
            return DiagnosticCard(stack, compact: true) { width in
                let available = max(1, width - 26)
                return max(fields.occupiedWidth(available), NativePageCard.textWidth(heading, upTo: available)) + 26
            }
        }
        let runtimeCard = reportCard(runtime, statusFields)
        let lastCard = reportCard(last, lastFields)
        let cards: [NSView] = [headingCard, runtimeCard, lastCard, runningState, emptyState]
        let stack = NSStackView(views: cards)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 14
        stack.setCustomSpacing(18, after: headingCard)
        stack.setContentHuggingPriority(.required, for: .vertical)
        for card in cards { card.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        let page = DiagnosticPage(frame: NSRect(x: 0, y: 0, width: 552, height: 440))
        view = page
        view.clipsToBounds = true
        view.wantsLayer = true
        view.layer?.backgroundColor = NativeTheme.surface.cgColor
        NativePageCard.style(outputCard, compact: true)
        for item in [stack, outputCard] as [NSView] {
            view.addSubview(item)
            item.translatesAutoresizingMaskIntoConstraints = false
        }
        outputCard.addSubview(scroll)
        scroll.translatesAutoresizingMaskIntoConstraints = false
        // Both reports precede the output. Only the text within the last card scrolls.
        let bottom = outputCard.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -12)
        bottom.priority = .init(249)
        let stackWidth = stack.widthAnchor.constraint(equalToConstant: 0)
        page.onWidthChange = { width in stackWidth.constant = header.fit(available: width - 70) + 34 }
        page.onWidthChange?(page.frame.width)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.topAnchor, constant: 12),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 18),
            stackWidth,
            outputCard.leadingAnchor.constraint(equalTo: stack.leadingAnchor), outputCard.trailingAnchor.constraint(equalTo: stack.trailingAnchor),
            outputCard.topAnchor.constraint(equalTo: stack.bottomAnchor, constant: 14),
            scroll.topAnchor.constraint(equalTo: outputCard.topAnchor, constant: 9), scroll.bottomAnchor.constraint(equalTo: outputCard.bottomAnchor, constant: -9),
            scroll.leadingAnchor.constraint(equalTo: outputCard.leadingAnchor, constant: 13), scroll.trailingAnchor.constraint(equalTo: outputCard.trailingAnchor, constant: -13),
            scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 0), bottom
        ])
        if let fillFields { lastFields.show(fillFields) }
        render()
    }

    func updateLastFill(_ last: [String: Any]?) {
        guard let last, let fields = last["fields"] as? [[String]] else { return }
        let attempt = last["attempt"] as? String
        guard attempt != self.attempt else { return }
        self.attempt = attempt
        fillFields = fields
        if isViewLoaded { lastFields.show(fields) }
    }

    // VoiceOver can retain a button after its state or its entire page disappears.
    private func acceptsPress(_ button: NSButton) -> Bool {
        button.window != nil && button.isEnabled && !button.isHiddenOrHasHiddenAncestor
    }

    @objc private func refreshStatus(_ sender: NSButton) {
        guard acceptsPress(sender), !refreshing else { return }
        refreshing = true
        render()
        NativeCore.request(["op": "diagnostics.status", "snapshot": snapshot()]) { [weak self] result in
            guard let self else { return }
            self.refreshing = false
            if case .success(let reply) = result, let fields = reply["fields"] as? [[String]] {
                self.statusFields.show(fields)
                self.onStatus?("Runtime status refreshed")
            } else { self.onStatus?("Runtime status failed") }
            self.render()
        }
    }

    @objc private func runDiagnosis(_ sender: NSButton) {
        guard acceptsPress(sender), !running else { return }
        running = true
        output = ""
        render()
        NativeCore.request(["op": "diagnostics.run"]) { [weak self] result in
            guard let self else { return }
            self.running = false
            if case .success(let reply) = result, let output = reply["output"] as? String {
                self.output = output
                self.onStatus?("Diagnosis complete")
            } else {
                self.output = "Diagnostic failed: worker stopped unexpectedly"
                self.onStatus?("Diagnosis failed")
            }
            self.render()
        }
    }

    @objc private func copyOutput(_ sender: NSButton) {
        guard acceptsPress(sender) else { return }
        pasteboard.clearContents()
        pasteboard.setString(output, forType: .string)
        onStatus?("Diagnostic output copied")
    }

    @objc private func clearOutput(_ sender: NSButton) {
        guard acceptsPress(sender) else { return }
        output = ""
        render()
        onStatus?("Diagnosis cleared")
    }

    private func render() {
        let hasOutput = !output.isEmpty && !output.hasPrefix("Running diagnosis")
        refresh.isEnabled = !refreshing
        run.isEnabled = !running
        copy.isEnabled = !running && hasOutput
        clear.isEnabled = !running && !output.isEmpty
        runWhenEmpty.isEnabled = !running
        runWhenEmpty.isHidden = hasOutput
        emptyState.isHidden = hasOutput
        let wasShowingOutput = !scroll.isHidden
        if wasShowingOutput && !hasOutput { outputScrollOffset = scroll.contentView.bounds.minY }
        scroll.isHidden = !hasOutput
        outputCard.isHidden = !hasOutput
        statusProgress.isHidden = !refreshing
        runningState.isHidden = !running
        let next = hasOutput ? output : ""
        if !report.string.utf8.elementsEqual(next.utf8) { report.string = next }
        if hasOutput && !wasShowingOutput && outputScrollOffset > 0 {
            // The Rust ScrollArea keeps its offset while a new report is running.
            view.layoutSubtreeIfNeeded()
            if let container = report.textContainer { report.layoutManager?.ensureLayout(for: container) }
            let clip = scroll.contentView
            var bounds = clip.bounds
            bounds.origin.y = outputScrollOffset
            clip.scroll(to: clip.constrainBoundsRect(bounds).origin)
            scroll.reflectScrolledClipView(clip)
        }
    }

}
#endif

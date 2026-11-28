import AppKit

extension NSEvent {
    private var resolvedKey: UInt8 {
        (charactersIgnoringModifiers ?? "").withCString { waal_command_key($0, keyCode) }
    }

    var nativeCommandKey: UInt8 {
        guard type == .keyDown, modifierFlags.contains(.command) else { return 0 }
        return resolvedKey
    }

    var nativeControlLetter: String? {
        guard type == .keyDown, modifierFlags.contains(.control) else { return nil }
        let byte = resolvedKey
        return (97...122).contains(byte) ? String(UnicodeScalar(byte)) : nil
    }
}

// A selectable caption uses a shared field editor. The scrollable diagnostic
// output owns its own text view. Both participate in a single label selection.
private protocol LabelSurface: NSView {
    var stringValue: String { get }
    var font: NSFont? { get }
    func currentEditor() -> NSText?
    func selectText(_ sender: Any?)
}
extension NSTextField: LabelSurface {}
extension NativeLabelTextView: LabelSurface {
    fileprivate var stringValue: String { string }
    fileprivate func currentEditor() -> NSText? { self }
    fileprivate func selectText(_ sender: Any?) { window?.makeFirstResponder(self) }
}

private extension LabelSurface {
    var selectionBounds: NSRect { self is NativeLabelTextView ? visibleRect : bounds }
}

private extension NSString {
    func scalarCluster(containingBoundary offset: Int) -> NSRange? {
        guard offset > 0, offset < length, !(0xDC00...0xDFFF).contains(character(at: offset)) else { return nil }
        let cluster = rangeOfComposedCharacterSequence(at: offset)
        return cluster.location < offset ? cluster : nil
    }
}

private final class ScalarMetrics {
    private var context: OpaquePointer?

    func handle() -> OpaquePointer? {
        if context == nil { context = waal_email_history_new() }
        return context
    }

    func clear() {
        waal_email_history_free(context)
        context = nil
    }

    deinit { clear() }
}

private func scalarFraction(_ contents: NSString, in cluster: NSRange, at offset: Int, window: NSWindow?,
                            metrics: () -> OpaquePointer?) -> CGFloat {
    if offset == cluster.location { return 0 }
    if offset == NSMaxRange(cluster) { return 1 }
    let prefix = contents.substring(with: NSRange(location: cluster.location, length: offset - cluster.location))
    var composed = contents.substring(with: cluster)
    let scale = Float((window?.backingScaleFactor ?? 1) * NativeZoom.factor)
    return composed.withUTF8 {
        waal_email_cluster_fraction(metrics(), $0.baseAddress, $0.count, prefix.unicodeScalars.count, scale)
    }
}

private func scalarHit(_ contents: NSString, in cluster: NSRange, fraction: CGFloat, window: NSWindow,
                       metrics: () -> OpaquePointer?) -> Int {
    var composed = contents.substring(with: cluster)
    let scale = Float(window.backingScaleFactor * NativeZoom.factor)
    return cluster.location + composed.withUTF8 {
        waal_email_cluster_hit(metrics(), $0.baseAddress, $0.count, fraction, scale)
    }
}

private func isRightToLeft(_ layout: NSLayoutManager, at index: Int) -> Bool {
    let glyph = layout.glyphIndexForCharacter(at: index)
    var level: UInt8 = 0
    layout.getGlyphs(in: .init(location: glyph, length: 1), glyphs: nil, properties: nil, characterIndexes: nil, bidiLevels: &level)
    return !level.isMultiple(of: 2)
}

// Split a scalar range into at most two partial glyphs and a native middle.
// Both the active text editor and overlays on other labels use these boundaries.
private func visitSelection(_ range: NSRange, in text: NSString,
                            partial: (Range<Int>, NSRange) -> Void, whole: (NSRange) -> Void) {
    var lower = range.location, upper = NSMaxRange(range)
    guard lower < upper else { return }
    if let cluster = text.scalarCluster(containingBoundary: lower) {
        let next = min(upper, NSMaxRange(cluster))
        partial(lower..<next, cluster)
        lower = next
    }
    if lower < upper, let cluster = text.scalarCluster(containingBoundary: upper) {
        partial(cluster.location..<upper, cluster)
        upper = cluster.location
    }
    if lower < upper { whole(NSRange(location: lower, length: upper - lower)) }
}

struct LabelCellLayout {
    let storage: NSTextStorage
    let layout = NSLayoutManager()
    let box: NSTextContainer

    init(_ field: NSTextField, bounds: NSRect? = nil) {
        storage = NSTextStorage(attributedString: field.attributedStringValue)
        let bounds = bounds ?? field.bounds
        let title = field.cell?.titleRect(forBounds: bounds) ?? bounds
        box = NSTextContainer(size: title.size)
        // The cell already accounts for the text insets.
        box.lineFragmentPadding = 0
        box.maximumNumberOfLines = field.maximumNumberOfLines
        box.lineBreakMode = field.lineBreakMode
        layout.addTextContainer(box)
        storage.addLayoutManager(layout)
        layout.ensureLayout(for: box)
    }
}

private extension NSTextView {
    func restoreLabelSelection(_ range: NSRange, affinity: NSSelectionAffinity) {
        if let editor = self as? NativeLabelTextView { editor.setScalarSelection(range, affinity: affinity) }
        else { setSelectedRange(range, affinity: affinity, stillSelecting: false) }
    }
}

private struct LabelSpan {
    let field: any LabelSurface
    let range: NSRange
    let text: String
    var characterRange: Range<Int>?

    init(field: any LabelSurface, range: NSRange) {
        self.field = field
        self.range = range
        text = field.stringValue
    }
}

// A link remains a keyboard-accessible button while its caption participates in text selection.
protocol NativeSelectableLink: AnyObject {
    var captionField: NSTextField { get }
}

private func selectableFields(in root: NSView) -> [any LabelSurface] {
    guard !root.isHidden, !root.coveredByNativeModal else { return [] }
    if let field = root as? NSTextField {
        return field.isSelectable && !field.isEditable && !(field is NSSecureTextField) ? [field] : []
    }
    if let report = root as? NativeLabelTextView, !report.isFieldEditor, !report.isEditable, report.isSelectable { return [report] }
    if let link = root as? NativeSelectableLink { return [link.captionField] }
    if root is NSControl || root is NSTextView { return [] }
    return root.subviews.flatMap { selectableFields(in: $0) }
}

private func fieldsInReadingOrder(_ fields: [any LabelSurface]) -> [any LabelSurface] {
    fields.sorted {
        let a = $0.convert($0.selectionBounds, to: nil), b = $1.convert($1.selectionBounds, to: nil)
        let rowA = a.midY.rounded(), rowB = b.midY.rounded()
        return rowA == rowB ? a.minX < b.minX : rowA > rowB
    }
}

private struct SavedSpan {
    let text: String
    let id: String?
    let position: Int
    let range: NSRange
    let characterRange: Range<Int>?

    init?(_ span: LabelSpan, in root: NSView, matchingByIdentifier: Bool) {
        text = span.field.stringValue
        id = span.field.identifier?.rawValue
        range = span.range
        if matchingByIdentifier && id != nil {
            let editor = span.field.currentEditor() as? NativeLabelTextView
            characterRange = span.characterRange ?? editor?.characterRange ?? text.scalarRange(for: range)
        } else {
            characterRange = nil
        }
        guard let index = Self.matches(in: root, text: characterRange == nil ? text : nil, id: id)
            .firstIndex(where: { $0 === span.field }) else { return nil }
        position = index
    }

    func restored(in root: NSView, first: Bool, last: Bool) -> LabelSpan? {
        let fields = Self.matches(in: root, text: characterRange == nil ? text : nil, id: id)
        guard fields.indices.contains(position) else { return nil }
        let field = fields[position]
        if field.enclosingScrollView is NativeVerticalScrollView,
           field.bounds.intersection(field.visibleRect).isEmpty { return nil }
        guard let characterRange else { return LabelSpan(field: field, range: range) }
        var span = LabelSpan(field: field, range: field.stringValue.utf16Range(for: characterRange, first: first, last: last))
        span.characterRange = characterRange
        return span
    }

    private static func matches(in root: NSView, text: String?, id: String?) -> [any LabelSurface] {
        selectableFields(in: root).filter {
            if let id, $0.identifier?.rawValue.utf8.elementsEqual(id.utf8) != true { return false }
            guard let text else { return true }
            return $0.stringValue.utf8.elementsEqual(text.utf8)
        }
    }
}

// Rebuilds can replace the fields while the entries or the selection stay the same.
struct NativeLabelSelection {
    private let first: SavedSpan
    private var last: SavedSpan?
    private var affinity: NSSelectionAffinity = .downstream
    private weak var drag: NativeLabelDragSelection?

    static func clearClippedSelection(in scroll: NSScrollView) {
        guard let window = scroll.window, let document = scroll.documentView else { return }
        func clipped(_ field: NSView?) -> Bool {
            guard let field, field === document || field.isDescendant(of: document) else { return false }
            return field.bounds.intersection(field.visibleRect).isEmpty
        }
        if let drag = window.firstResponder as? NativeLabelDragSelection {
            guard clipped(drag.spans.first?.field) || clipped(drag.spans.last?.field) else { return }
        } else if let text = window.firstResponder as? NativeLabelTextView {
            let field: NSView? = text.isFieldEditor ? text.delegate as? NSTextField : text
            guard clipped(field) else { return }
            if !text.isFieldEditor { text.setSelectedRange(.init(location: text.selectedRange().location, length: 0)) }
        } else { return }
        window.makeFirstResponder(nil)
    }

    init?(in root: NSView, matchingByIdentifier: Bool = false) {
        if let drag = root.window?.firstResponder as? NativeLabelDragSelection {
            guard let start = drag.spans.first, let end = drag.spans.last,
                  let first = SavedSpan(start, in: root, matchingByIdentifier: matchingByIdentifier),
                  let last = SavedSpan(end, in: root, matchingByIdentifier: matchingByIdentifier) else { return nil }
            self.drag = drag
            self.first = first
            self.last = last
        } else {
            guard let editor = root.window?.firstResponder as? NSTextView, editor.isFieldEditor,
                  let field = editor.delegate as? NSTextField, !field.isEditable,
                  let saved = SavedSpan(LabelSpan(field: field, range: editor.selectedRange()), in: root,
                                        matchingByIdentifier: matchingByIdentifier) else { return nil }
            first = saved
            affinity = editor.selectionAffinity
        }
    }

    func restore(in root: NSView) {
        root.layoutSubtreeIfNeeded()
        if let drag {
            guard root.window?.firstResponder === drag else { return }
            guard let start = first.restored(in: root, first: true, last: false),
                  let end = last?.restored(in: root, first: false, last: true) else {
                _ = root.window?.makeFirstResponder(nil)
                return
            }
            drag.restore(in: root, start: start, end: end)
        } else if let single = first.restored(in: root, first: true, last: true) {
            single.field.selectText(nil)
            let editor = single.field.currentEditor() as? NSTextView
            editor?.restoreLabelSelection(single.range, affinity: affinity)
            (editor as? NativeLabelTextView)?.characterRange = single.characterRange
        }
    }
}

private final class LabelHighlight: NSView {
    let rectangles: [NSRect]
    init(field: any LabelSurface, range: NSRange, window: NSWindow, metrics: () -> OpaquePointer?) {
        let text = field.stringValue as NSString
        var cellLayout: LabelCellLayout?
        var rectangles: [NSRect] = []
        var index = range.location
        while index < NSMaxRange(range) {
            let line = field.accessibilityLine(for: index)
            let part = NSIntersectionRange(range, field.accessibilityRange(forLine: line))
            guard part.length > 0, NSMaxRange(part) > index else { break }
            visitSelection(part, in: text) { selected, cluster in
                let rect = field.accessibilityFrame(for: cluster)
                let layout: NSLayoutManager?
                if let editor = field.currentEditor() as? NSTextView {
                    layout = editor.layoutManager
                } else if let cell = field as? NSTextField {
                    if cellLayout == nil { cellLayout = LabelCellLayout(cell) }
                    layout = cellLayout?.layout
                } else { layout = nil }
                let rtl = layout.map { isRightToLeft($0, at: cluster.location) } ?? false
                func x(_ index: Int) -> CGFloat {
                    let fraction = scalarFraction(text, in: cluster, at: index, window: window, metrics: metrics)
                    return rect.minX + (rtl ? 1 - fraction : fraction) * rect.width
                }
                let start = x(selected.lowerBound), end = x(selected.upperBound)
                let screen = NSRect(x: min(start, end), y: rect.minY, width: abs(end - start), height: rect.height)
                rectangles.append(field.convert(window.convertFromScreen(screen), from: nil))
            } whole: { whole in
                let screen = field.accessibilityFrame(for: whole)
                rectangles.append(field.convert(window.convertFromScreen(screen), from: nil))
            }
            index = NSMaxRange(part)
        }
        self.rectangles = rectangles
        super.init(frame: field.bounds)
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("Use init(field:range:window:)") }
    override var isFlipped: Bool { superview?.isFlipped ?? false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.selectedTextBackgroundColor.withAlphaComponent(0.55).setFill()
        for rect in rectangles { rect.fill() }
    }
}

final class NativeLabelDragSelection: NSResponder {
    fileprivate var spans: [LabelSpan] = []
    private var overlays: [LabelHighlight] = []
    private let metrics = ScalarMetrics()
    private weak var selectionWindow: NSWindow?
    private var primaryAtStart = false
    private weak var secondaryOrigin: (any LabelSurface)?
    private var secondaryAnchor = 0
    private var secondaryButton = -1
    private weak var pressedLink: NSButton?
    override var acceptsFirstResponder: Bool { true }

    private var editor: NativeLabelTextView?

    func fieldEditor(for object: Any?, create: Bool) -> NSText? {
        let field = (object as? NSTextField) ?? ((object as? NSCell)?.controlView as? NSTextField)
        guard let field, field.isSelectable, !field.isEditable, !(field is NSSecureTextField) else { return nil }
        if create && editor == nil {
            editor = NativeLabelTextView()
            editor?.isFieldEditor = true
        }
        return editor
    }

    // NSTextField tracks the drag in mouseDown. Let it handle normal clicks,
    // word selection, keyboard navigation and the first label's native caret.
    func track(_ down: NSEvent, in window: NSWindow, currentEvent: @escaping () -> NSEvent? = { NSApp.currentEvent },
               dispatch: () -> Void) -> Bool {
        switch down.type {
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            secondaryOrigin = nil
            pressedLink = nil
        default: break
        }
        if window.firstResponder === self || window.firstResponder is NativeLabelTextView {
            let escape = down.type == .keyDown && down.keyCode == 53
            let pointerDown = [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains(down.type)
            if escape || (pointerDown && field(at: down.locationInWindow, in: window) == nil) {
                if let text = window.firstResponder as? NativeLabelTextView, !text.isFieldEditor {
                    text.setSelectedRange(NSRange(location: text.selectedRange().location, length: 0))
                }
                window.makeFirstResponder(nil)
                // The same event can still activate another control or dismiss a modal.
                return false
            }
        }
        if trackDirectSelection(down, in: window) { return true }
        if down.type != .leftMouseDown { return false }
        let flags = down.modifierFlags.intersection([.shift, .command, .control, .option])
        let anchor = flags == .shift ? selectionAnchor(in: window) : nil
        if window.firstResponder === self { window.makeFirstResponder(nil) }
        guard down.clickCount == 1, flags.isEmpty || anchor != nil,
              let start = field(at: down.locationInWindow, in: window) else { return false }
        defer { if window.firstResponder !== self { metrics.clear() } }
        let origin = anchor?.field ?? start
        let startIndex = anchor?.index ?? offset(in: start, at: down.locationInWindow)
        let initialEvent = currentEvent()
        var last: NSEvent?
        func follow(_ type: NSEvent.EventType) -> [LabelSpan] {
            guard let current = currentEvent(), current.type == type, current.window === window,
                  current !== initialEvent, current.timestamp + 1e-8 >= down.timestamp,
                  origin.window === window else { return [] }
            if field(at: current.locationInWindow, in: window) === origin,
               anchor != nil || type == .leftMouseUp || origin.stringValue.contains(where: { $0.unicodeScalars.count > 1 }) {
                let end = offset(in: origin, at: current.locationInWindow)
                return [LabelSpan(field: origin, range: .init(location: min(startIndex, end), length: abs(startIndex - end)))]
            }
            return selection(in: window, from: origin, index: startIndex, to: current.locationInWindow)
        }
        let timer = Timer(timeInterval: 1 / 30, repeats: true) { [weak self] _ in
            guard let self, let current = currentEvent(), current.type == .leftMouseDragged, last !== current else { return }
            last = current
            self.highlight(follow(.leftMouseDragged))
        }
        RunLoop.main.add(timer, forMode: .eventTracking)
        dispatch()
        timer.invalidate()
        let result = follow(.leftMouseUp)
        guard !result.isEmpty, window.firstResponder is NSTextView else { highlight([]); return true }
        apply(result, from: origin, index: startIndex, in: window)
        return true
    }

    // AppKit normally uses a secondary press on text to open its context menu.
    // egui uses it (and the middle button) for the same cross-label selection.
    // Links use the same selection path while tracking their click until release.
    private func trackDirectSelection(_ event: NSEvent, in window: NSWindow) -> Bool {
        switch event.type {
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            guard event.type != .otherMouseDown || event.buttonNumber == 2,
                  let field = field(at: event.locationInWindow, in: window) else { return false }
            let link = field.superview as? (NSButton & NativeSelectableLink)
            guard event.type != .leftMouseDown || link != nil else { return false }
            pressedLink = event.type == .rightMouseDown ? nil : link
            let anchor = event.modifierFlags.contains(.shift) ? selectionAnchor(in: window) : nil
            secondaryOrigin = anchor?.field ?? field
            secondaryAnchor = anchor?.index ?? offset(in: field, at: event.locationInWindow)
            secondaryButton = event.buttonNumber
            if pressedLink != nil && anchor == nil &&
                (window.firstResponder === self || window.firstResponder is NativeLabelTextView) {
                window.makeFirstResponder(nil)
            }
        case .leftMouseDragged, .leftMouseUp, .rightMouseDragged, .rightMouseUp, .otherMouseDragged, .otherMouseUp:
            guard event.buttonNumber == secondaryButton else { return false }
        default: return false
        }
        guard let origin = secondaryOrigin, origin.window === window else { return false }
        let link = pressedLink
        switch event.type {
        case .leftMouseDown, .otherMouseDown: link?.mouseDown(with: event)
        case .leftMouseDragged, .otherMouseDragged: link?.mouseDragged(with: event)
        case .leftMouseUp, .rightMouseUp, .otherMouseUp:
            secondaryOrigin = nil
            pressedLink = nil
            link?.mouseUp(with: event)
            if origin.window !== window { return true }
        default: break
        }
        let position = event.locationInWindow
        let start = min(secondaryAnchor, origin.stringValue.utf16.count)
        let result: [LabelSpan]
        if field(at: position, in: window) === origin {
            let end = offset(in: origin, at: position)
            result = [LabelSpan(field: origin, range: .init(location: min(start, end), length: abs(end - start)))]
        } else {
            result = selection(in: window, from: origin, index: start, to: position)
        }
        if !result.isEmpty && (link == nil || result.count > 1 || result[0].range.length > 0) {
            apply(result, from: origin, index: start, in: window)
        }
        return true
    }

    private func apply(_ result: [LabelSpan], from origin: any LabelSurface, index startIndex: Int, in window: NSWindow) {
        if result.count == 1, let span = result.first {
            highlight([])
            if span.field.currentEditor() == nil || window.firstResponder !== span.field.currentEditor() {
                span.field.selectText(nil)
            }
            let affinity: NSSelectionAffinity = span.range.location < startIndex ? .upstream : .downstream
            (span.field.currentEditor() as? NSTextView)?.restoreLabelSelection(span.range, affinity: affinity)
            return
        }
        nextResponder = window
        selectionWindow = window
        primaryAtStart = result.last?.field === origin
        if window.makeFirstResponder(self) { highlight(result) } else { highlight([]) }
    }

    private func selectionAnchor(in window: NSWindow) -> (field: any LabelSurface, index: Int)? {
        if window.firstResponder === self, let span = primaryAtStart ? spans.last : spans.first {
            return (span.field, primaryAtStart ? NSMaxRange(span.range) : span.range.location)
        }
        guard let text = window.firstResponder as? NativeLabelTextView else { return nil }
        let field: any LabelSurface
        if text.isFieldEditor {
            guard let caption = text.delegate as? NSTextField, caption.isSelectable, !caption.isEditable else { return nil }
            field = caption
        } else {
            guard text.isSelectable, !text.isEditable else { return nil }
            field = text
        }
        let range = text.selectedRange()
        return (field, text.selectionAffinity == .upstream ? NSMaxRange(range) : range.location)
    }

    private func field(at point: NSPoint, in window: NSWindow) -> (any LabelSurface)? {
        guard let root = window.contentView else { return nil }
        let hit = root.hitTest(root.superview?.convert(point, from: nil) ?? point)
        if let report = hit as? NativeLabelTextView, !report.isFieldEditor, !report.isEditable,
           report.isSelectable && !report.string.isEmpty { return report }
        let field = (hit as? NativeSelectableLink)?.captionField ?? (hit as? NSTextField)
            ?? ((hit as? NSTextView)?.delegate as? NSTextField)
        guard let field, field.isSelectable, !field.isEditable, !(field is NSSecureTextField),
              !field.stringValue.isEmpty else { return nil }
        return field
    }

    private func offset(in field: any LabelSurface, at point: NSPoint) -> Int {
        if let editor = field.currentEditor() as? NSTextView {
            return editor.characterIndexForInsertion(at: editor.convert(point, from: nil))
        }
        // Ask TextKit to hit-test the same attributed string, accounting for field
        // padding and vertical centering using the first glyph's actual position.
        guard let field = field as? NSTextField else { return 0 }
        let cell = LabelCellLayout(field), layout = cell.layout, box = cell.box
        guard layout.numberOfGlyphs > 0, let window = field.window else { return 0 }
        let origin = field.convert(window.convertFromScreen(field.accessibilityFrame(for: .init(location: 0, length: 1))), from: nil)
        let glyph = layout.boundingRect(forGlyphRange: NSRange(location: 0, length: 1), in: box)
        let local = field.convert(point, from: nil)
        let location = NSPoint(x: glyph.minX + local.x - origin.minX, y: glyph.midY + (local.y - origin.midY) * (field.isFlipped ? 1 : -1))
        var fraction: CGFloat = 0
        let index = layout.characterIndex(for: location, in: box, fractionOfDistanceBetweenInsertionPoints: &fraction)
        guard index < cell.storage.length else { return cell.storage.length }
        let text = field.stringValue as NSString
        let cluster = text.rangeOfComposedCharacterSequence(at: index)
        if text.substring(with: cluster).unicodeScalars.count > 1 {
            let glyph = field.accessibilityFrame(for: cluster)
            if glyph.width > 0 {
                let x = (window.convertPoint(toScreen: point).x - glyph.minX) / glyph.width
                return scalarHit(text, in: cluster, fraction: isRightToLeft(layout, at: cluster.location) ? 1 - x : x,
                                 window: window, metrics: metrics.handle)
            }
        }
        return fraction > 0.5 ? NSMaxRange(cluster) : cluster.location
    }

    private func selection(in window: NSWindow, from first: any LabelSurface, index from: Int, to point: NSPoint) -> [LabelSpan] {
        guard let content = window.contentView else { return [] }
        func scope(for field: any LabelSurface) -> NSView {
            var next: NSView? = field
            while let view = next {
                if view.isAccessibilityModal() { return view }
                next = view.superview
            }
            return content
        }
        let root = scope(for: first)
        guard root.bounds.contains(root.convert(point, from: nil)) else { return [] }
        let hit = field(at: point, in: window)
        if let hit, hit === first || scope(for: hit) !== root { return [] }
        // Use the visual order, including rows in flipped scroll views.
        let fields = fieldsInReadingOrder(selectableFields(in: root).filter {
            !$0.bounds.intersection($0.visibleRect).isEmpty && !$0.stringValue.isEmpty
        })
        guard let a = fields.firstIndex(where: { $0 === first }) else { return [] }
        let b: Int, to: Int
        if let hit, let index = fields.firstIndex(where: { $0 === hit }) {
            b = index
            to = offset(in: hit, at: point)
        } else {
            // A release in the vertical margin includes fully traversed labels.
            let anchor = first.convert(first.selectionBounds, to: nil)
            let upwards = point.y > anchor.midY
            let passed = fields.indices.filter { i in
                let rect = fields[i].convert(fields[i].selectionBounds, to: nil)
                guard rect.minX < anchor.maxX && rect.maxX > anchor.minX else { return false }
                return upwards ? i < a && rect.maxY <= point.y : i > a && rect.minY >= point.y
            }
            guard let index = upwards ? passed.first : passed.last else { return [] }
            b = index
            to = upwards ? 0 : (fields[b].stringValue as NSString).length
        }
        let lo = min(a, b), hi = max(a, b)
        return (lo...hi).map { i in
            let field = fields[i], length = (field.stringValue as NSString).length
            let start = i == lo ? min(length, a < b ? from : to) : 0
            let end = i == hi ? min(length, a < b ? to : from) : length
            return LabelSpan(field: field, range: NSRange(location: start, length: end - start))
        }
    }

    // egui keeps one cursor at each end. Each repaint selects every label now
    // between them, even when discovery or an account refresh changes the rows.
    fileprivate func restore(in root: NSView, start: LabelSpan, end: LabelSpan) {
        let fields = fieldsInReadingOrder(selectableFields(in: root).filter {
            $0 === start.field || $0 === end.field || (!$0.stringValue.isEmpty && !$0.bounds.intersection($0.visibleRect).isEmpty)
        })
        guard let a = fields.firstIndex(where: { $0 === start.field }),
              let b = fields.firstIndex(where: { $0 === end.field }), a != b else { highlight([]); return }
        let from = start.characterRange?.lowerBound ?? start.text.scalarRange(for: start.range).lowerBound
        let to = end.characterRange?.upperBound ?? end.text.scalarRange(for: end.range).upperBound
        let reversed = a > b
        if reversed { primaryAtStart.toggle() }
        let lower = min(a, b), upper = max(a, b)
        let selection = (lower...upper).map { i -> LabelSpan in
            let field = fields[i]
            guard i == lower || i == upper else {
                return LabelSpan(field: field, range: NSRange(location: 0, length: field.stringValue.utf16.count))
            }
            let cursor = i == a ? from : to
            let offset = cursor..<cursor
            var span = LabelSpan(field: field, range: field.stringValue.utf16Range(for: offset, first: i == lower, last: i == upper))
            span.characterRange = offset
            return span
        }
        highlight(selection)
    }

    fileprivate func highlight(_ selection: [LabelSpan]) {
        for overlay in overlays { overlay.removeFromSuperview() }
        overlays.removeAll()
        spans = selection
        for span in spans {
            guard let window = span.field.window else { continue }
            let overlay = LabelHighlight(field: span.field, range: span.range, window: window, metrics: metrics.handle)
            span.field.addSubview(overlay)
            overlays.append(overlay)
        }
    }

    override func resignFirstResponder() -> Bool {
        highlight([])
        metrics.clear()
        return super.resignFirstResponder()
    }

    override func selectAll(_ sender: Any?) { moveEndpoint(nil) }

    override func keyDown(with event: NSEvent) {
        switch event.nativeCommandKey {
        case UInt8(ascii: "a"): selectAll(nil); return
        case UInt8(ascii: "c"), UInt8(ascii: "x"): copy(nil); return
        default: break
        }
        let controlMovement = !event.modifierFlags.contains(.shift)
            && event.nativeControlLetter.map { ["a", "b", "e", "f", "n", "p"].contains($0) } == true
        if [115, 119, 123, 124, 125, 126].contains(event.keyCode) || controlMovement {
            moveEndpoint(event)
        } else { super.keyDown(with: event) }
    }

    // egui moves the endpoint in the last label touched. The opposite edge of
    // that label stands in for the anchor in the other label until a key moves it.
    private func moveEndpoint(_ event: NSEvent?) {
        guard let window = selectionWindow, window.firstResponder === self, !spans.isEmpty else { return }
        var updated = spans
        let index = primaryAtStart ? 0 : spans.count - 1
        let span = spans[index], field = span.field
        guard field.window === window, field.stringValue.utf8.elementsEqual(span.text.utf8) else { return }
        let length = (span.text as NSString).length
        let localAnchor = primaryAtStart ? length : 0
        let head = primaryAtStart ? span.range.location : NSMaxRange(span.range)
        field.selectText(nil)
        guard let text = field.currentEditor() as? NSTextView else { return }
        var next = length, anchor = 0
        if let event {
            let flags = event.modifierFlags.intersection([.shift, .option, .command, .control])
            if flags.isEmpty, span.range.length > 0, [123, 124].contains(event.keyCode) {
                next = event.keyCode == 123 ? span.range.location : NSMaxRange(span.range)
            } else if let label = text as? NativeLabelTextView, let boundary = label.selectionTarget(for: event, from: head) {
                next = boundary
            } else {
                text.restoreLabelSelection(.init(location: head, length: 0), affinity: .downstream)
                // Move a caret with TextKit, then extend the original selection
                // across labels ourselves when Shift was held.
                if let key = NSEvent.keyEvent(with: .keyDown, location: event.locationInWindow,
                    modifierFlags: event.modifierFlags.subtracting(.shift), timestamp: event.timestamp,
                    windowNumber: window.windowNumber, context: nil, characters: event.characters ?? "",
                    charactersIgnoringModifiers: event.charactersIgnoringModifiers ?? "",
                    isARepeat: event.isARepeat, keyCode: event.keyCode) {
                    text.interpretKeyEvents([key])
                }
                next = text.selectedRange().location
            }
            anchor = flags.contains(.shift) ? localAnchor : next
        }
        let range = NSRange(location: min(next, anchor), length: abs(next - anchor))
        if anchor != localAnchor {
            text.restoreLabelSelection(range, affinity: next < anchor ? .upstream : .downstream)
        } else if window.makeFirstResponder(self) {
            updated[index] = LabelSpan(field: field, range: range)
            highlight(updated)
        }
    }

    @objc func copy(_ sender: Any?) { _ = copy(to: .general) }
    // A Cut command on read-only label text copies the selection in egui.
    @objc func cut(_ sender: Any?) { copy(sender) }

    @discardableResult
    func copy(to board: NSPasteboard) -> Bool {
        guard let window = selectionWindow, window.firstResponder === self, !spans.isEmpty else { return false }
        var text = "", previous: NSRect?
        for span in spans {
            let field = span.field
            guard field.window === window, !field.isHiddenOrHasHiddenAncestor, field.stringValue.utf8.elementsEqual(span.text.utf8) else { return false }
            // An empty local range copies that label in full, including when
            // the primary cursor of a cross-label selection reaches its edge.
            let range = span.range.length == 0 ? NSRange(location: 0, length: (span.text as NSString).length) : span.range
            // egui orders labels by their visible placement, then uses the
            // whole (possibly scrolled) text block to pick space or newline.
            let current = field is NativeLabelTextView
                ? window.convertToScreen(field.convert(field.bounds, to: nil))
                : field.accessibilityFrame(for: range)
            let part = (field.stringValue as NSString).substring(with: range)
            if let previous {
                if current.maxY <= previous.minY {
                    text += previous.minY - current.maxY > (field.font?.pointSize ?? 13) * 0.6 ? "\n\n" : "\n"
                } else if text.last?.isWhitespace == false, let next = part.first, !next.isWhitespace && !(next.isASCII && next.isPunctuation) { text += " " }
            }
            text += part
            previous = current
        }
        board.clearContents()
        return board.setString(text, forType: .string)
    }
}

// Keep AppKit's event tracking for drags and marked text. Apply the Rust
// word or line boundaries once a double or triple click is complete.
class NativeScalarTextView: NSTextView {
    private var selectionClick: NativePointerClick?

    // winit delivers the activation click to the Rust UI. Keep this true
    // after a label or email field installs its native text editor.
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    func cursorBoundary(from index: Int, forward: Bool, word: Bool) -> Int {
        var text = string
        return text.withUTF8 { waal_email_cursor_boundary($0.baseAddress, $0.count, index, forward, word) }
    }

    private func clickSelection(at offset: Int, selectLine: Bool) -> NSRange {
        var text = string
        return text.withUTF8 {
            let range = waal_text_click_selection($0.baseAddress, $0.count, offset, selectLine)
            return NSRange(location: range.location, length: range.length)
        }
    }

    override func mouseDown(with event: NSEvent) {
        guard (2...3).contains(event.clickCount), !hasMarkedText(),
              event.modifierFlags.intersection([.command, .control, .option]).isEmpty else {
            super.mouseDown(with: event)
            return
        }
        selectionClick = NativePointerClick()
        selectionClick?.begin(event, in: self)
        defer { selectionClick = nil }
        super.mouseDown(with: event)
        // Queuing the mouse-up rounds its timestamp to nanoseconds.
        if let up = NSApp.currentEvent, up.type == .leftMouseUp, up.window === window,
           up.timestamp + 1e-8 >= event.timestamp, selectionClick?.finish(up, in: self) == true, !hasMarkedText() {
            let offset = characterIndexForInsertion(at: convert(up.locationInWindow, from: nil))
            setScalarSelection(clickSelection(at: offset, selectLine: event.clickCount == 3), affinity: .downstream)
        }
    }

    private(set) var scalarSelection: NSRange?
    private var scalarCaret: CALayer?
    private let metrics = ScalarMetrics()

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            if let window { NotificationCenter.default.removeObserver(self, name: name, object: window) }
            if let newWindow { NotificationCenter.default.addObserver(self, selector: #selector(updateScalarCaret), name: name, object: newWindow) }
        }
        super.viewWillMove(toWindow: newWindow)
    }

    func metricsContext() -> OpaquePointer? { metrics.handle() }
    func scalarSelectionChanged() {}

    func clearScalarSelectionForInput() {
        setSelectedRange(super.selectedRange(), affinity: selectionAffinity, stillSelecting: false)
    }

    override func resignFirstResponder() -> Bool {
        guard super.resignFirstResponder() else { return false }
        scalarCaret?.isHidden = true
        metrics.clear()
        return true
    }

    // TextKit can only highlight a composed glyph as a whole. Keep its normal
    // drawing and IME handling until an endpoint actually falls inside one.
    func setScalarSelection(_ range: NSRange, affinity: NSSelectionAffinity) {
        guard (string as NSString).scalarCluster(containingBoundary: range.location) != nil ||
              (string as NSString).scalarCluster(containingBoundary: NSMaxRange(range)) != nil else {
            setSelectedRange(range, affinity: affinity, stillSelecting: false)
            return
        }
        let active = affinity == .upstream ? range.location : NSMaxRange(range)
        let native = (string as NSString).scalarCluster(containingBoundary: active).map(NSMaxRange) ?? active
        // Leave the system selection empty so its expanded highlight cannot
        // cover adjacent scalars. NSTextView still owns the actual string.
        setSelectedRange(.init(location: native, length: 0), affinity: affinity, stillSelecting: false)
        scalarSelection = range
        updateInsertionPointStateAndRestartTimer(false)
        updateScalarCaret()
        needsDisplay = true
        scalarSelectionChanged()
    }

    override func selectedRange() -> NSRange { scalarSelection ?? super.selectedRange() }

    override func setSelectedRanges(_ ranges: [NSValue], affinity: NSSelectionAffinity, stillSelecting: Bool) {
        if selectionClick != nil, let drag = NSApp.currentEvent, drag.type == .leftMouseDragged, drag.window === window {
            _ = selectionClick?.track(drag, in: self)
        }
        if scalarSelection != nil {
            scalarSelection = nil
            scalarCaret?.removeFromSuperlayer()
            scalarCaret = nil
            needsDisplay = true
        }
        super.setSelectedRanges(ranges, affinity: affinity, stillSelecting: stillSelecting)
    }

    override func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard range.length == 0, !hasMarkedText(), let cluster = (string as NSString).scalarCluster(containingBoundary: range.location),
              let rect = clusterCaret(at: range.location, in: cluster) else {
            return super.firstRect(forCharacterRange: range, actualRange: actualRange)
        }
        actualRange?.pointee = range
        return rect
    }

    private func clusterCaret(at offset: Int, in cluster: NSRange) -> NSRect? {
        guard let manager = layoutManager else { return nil }
        let fraction = scalarFraction(string as NSString, in: cluster, at: offset, window: window, metrics: metricsContext)
        var rect = super.firstRect(forCharacterRange: cluster, actualRange: nil)
        rect.origin.x += rect.width * (isRightToLeft(manager, at: cluster.location) ? 1 - fraction : fraction)
        rect.size.width = 0
        return rect
    }

    override func characterIndexForInsertion(at point: NSPoint) -> Int {
        let fallback = super.characterIndexForInsertion(at: point)
        guard let manager = layoutManager, let container = textContainer, let window,
              manager.numberOfGlyphs > 0, !hasMarkedText() else { return fallback }
        let origin = textContainerOrigin
        let local = NSPoint(x: point.x - origin.x, y: point.y - origin.y)
        let glyph = manager.glyphIndex(for: local, in: container)
        guard glyph < manager.numberOfGlyphs else { return fallback }
        let contents = string as NSString
        let cluster = contents.rangeOfComposedCharacterSequence(at: manager.characterIndexForGlyph(at: glyph))
        guard contents.substring(with: cluster).unicodeScalars.count > 1,
              let first = clusterCaret(at: cluster.location, in: cluster),
              let last = clusterCaret(at: NSMaxRange(cluster), in: cluster), first.minX != last.minX else { return fallback }
        let x = window.convertPoint(toScreen: convert(point, to: nil)).x
        let fraction = (x - first.minX) / (last.minX - first.minX)
        guard (0...1).contains(fraction) else { return fallback }
        return scalarHit(contents, in: cluster, fraction: fraction, window: window, metrics: metricsContext)
    }

    private func caretRect(at offset: Int) -> NSRect {
        guard let window else { return .zero }
        let screen = firstRect(forCharacterRange: .init(location: offset, length: 0), actualRange: nil)
        return convert(window.convertFromScreen(screen), from: nil)
    }

    override var shouldDrawInsertionPoint: Bool { scalarSelection == nil && super.shouldDrawInsertionPoint }

    @objc func updateScalarCaret() {
        guard let range = scalarSelection, window?.firstResponder === self, window?.isKeyWindow == true else {
            scalarCaret?.isHidden = true
            return
        }
        let position = selectionAffinity == .upstream ? range.location : NSMaxRange(range)
        var rect = caretRect(at: position)
        rect.size.width = 1
        wantsLayer = true
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if scalarCaret == nil {
            let caret = CALayer()
            let blink = CAKeyframeAnimation(keyPath: "opacity")
            blink.calculationMode = .discrete
            blink.values = [1, 0, 1]
            blink.keyTimes = [0, 0.5, 1]
            blink.duration = 1
            blink.repeatCount = .infinity
            caret.add(blink, forKey: "blink")
            layer?.addSublayer(caret)
            scalarCaret = caret
        }
        scalarCaret?.isHidden = false
        scalarCaret?.frame = rect
        scalarCaret?.backgroundColor = insertionPointColor.cgColor
        CATransaction.commit()
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let range = scalarSelection else { return }
        updateScalarCaret()
        guard range.length > 0, let manager = layoutManager, let container = textContainer, let window else { return }
        // Bidirectional text can place selected runs on either side of an
        // unselected run. Let TextKit supply the rectangles for whole glyphs.
        let highlight = NSBezierPath()
        visitSelection(range, in: string as NSString) { part, cluster in
            guard let first = clusterCaret(at: part.lowerBound, in: cluster),
                  let last = clusterCaret(at: part.upperBound, in: cluster) else { return }
            let rect = convert(window.convertFromScreen(first.union(last)), from: nil)
            if !rect.isEmpty { highlight.appendRect(rect) }
        } whole: { whole in
            let glyphs = manager.glyphRange(forCharacterRange: whole, actualCharacterRange: nil)
            let origin = textContainerOrigin
            manager.enumerateEnclosingRects(forGlyphRange: glyphs, withinSelectedGlyphRange: NSRange(location: NSNotFound, length: 0), in: container) { rect, _ in
                highlight.appendRect(rect.offsetBy(dx: origin.x, dy: origin.y))
            }
        }
        guard !highlight.isEmpty, highlight.bounds.intersects(dirtyRect) else { return }
        NSGraphicsContext.saveGraphicsState()
        highlight.addClip()
        (selectedTextAttributes[.backgroundColor] as? NSColor ?? .selectedTextBackgroundColor).setFill()
        highlight.fill()
        manager.drawGlyphs(forGlyphRange: manager.glyphRange(for: container), at: textContainerOrigin)
        NSGraphicsContext.restoreGraphicsState()
    }

    override func accessibilitySelectedTextRange() -> NSRange { scalarSelection ?? super.accessibilitySelectedTextRange() }

}

// egui copies the whole read-only label if a click left a caret without a
// selection. Cut copies the same text and leaves the label intact.
final class NativeLabelTextView: NativeScalarTextView {
    var copyPasteboard: NSPasteboard = .general
    fileprivate var characterRange: Range<Int>?

    // egui uses the same scalar and word navigation for selectable labels and
    // text edits. TextKit's Option-arrow skips an entire dotted domain.
    fileprivate func selectionTarget(for event: NSEvent, from head: Int) -> Int? {
        let flags = event.modifierFlags.intersection([.shift, .option, .command, .control])
        if flags.contains(.control), !flags.contains(.shift) {
            switch event.nativeControlLetter {
            case "b": return cursorBoundary(from: head, forward: false, word: false)
            case "f": return cursorBoundary(from: head, forward: true, word: false)
            case let key? where ["a", "e", "p", "n"].contains(key):
                setScalarSelection(.init(location: head, length: 0), affinity: .downstream)
                switch key {
                case "a": moveToBeginningOfLine(nil)
                case "e": moveToEndOfLine(nil)
                case "p": moveUp(nil)
                default: moveDown(nil)
                }
                return selectedRange().location
            default: return [115, 119, 123, 124, 125, 126].contains(event.keyCode) ? head : nil
            }
        }
        if event.keyCode == 115 || event.keyCode == 119 {
            let home = event.keyCode == 115
            if flags.contains(.control) { return home ? 0 : string.utf16.count }
            // TextKit binds Home/End to scrolling. egui moves the caret to
            // the edge of its displayed row, including when Shift extends it.
            setScalarSelection(.init(location: head, length: 0), affinity: selectionAffinity)
            if home { moveToBeginningOfLine(nil) } else { moveToEndOfLine(nil) }
            return selectedRange().location
        }
        guard [123, 124].contains(event.keyCode) else { return nil }
        let word = !flags.intersection([.option, .control]).isEmpty
        if flags.contains(.command) && !word { return nil }
        return cursorBoundary(from: head, forward: event.keyCode == 124, word: word)
    }

    override func keyDown(with event: NSEvent) {
        switch event.nativeCommandKey {
        case UInt8(ascii: "a"): selectAll(nil); return
        case UInt8(ascii: "c"), UInt8(ascii: "x"): copy(nil); return
        default: break
        }
        let selection = selectedRange()
        let backwards = selectionAffinity == .upstream
        let head = backwards ? selection.location : NSMaxRange(selection)
        guard let target = selectionTarget(for: event, from: head) else { super.keyDown(with: event); return }
        let flags = event.modifierFlags.intersection([.shift, .option, .command, .control])
        let collapses = flags.isEmpty && selection.length > 0 && [123, 124].contains(event.keyCode)
        let edge = event.keyCode == 123 ? selection.location : NSMaxRange(selection)
        let next = collapses ? edge : target
        let fixedEdge = backwards ? NSMaxRange(selection) : selection.location
        let anchor = flags.contains(.shift) ? fixedEdge : next
        setScalarSelection(NSRange(location: min(anchor, next), length: abs(next - anchor)),
                           affinity: next < anchor ? .upstream : .downstream)
        scrollRangeToVisible(NSRange(location: next, length: 0))
    }

    override func setSelectedRanges(_ ranges: [NSValue], affinity: NSSelectionAffinity, stillSelecting: Bool) {
        characterRange = nil
        super.setSelectedRanges(ranges, affinity: affinity, stillSelecting: stillSelecting)
    }

    override func resignFirstResponder() -> Bool {
        guard super.resignFirstResponder() else { return false }
        characterRange = nil
        return true
    }

    private var canCopy: Bool {
        guard !string.isEmpty else { return false }
        if isFieldEditor {
            guard let field = delegate as? NSTextField else { return false }
            return !field.isEditable && !(field is NSSecureTextField)
        }
        return isSelectable && !isEditable
    }

    @discardableResult
    func copy(to board: NSPasteboard) -> Bool {
        guard canCopy else { return false }
        let range = selectedRange()
        let value = range.length == 0 ? string : (string as NSString).substring(with: range)
        board.clearContents()
        return board.setString(value, forType: .string)
    }

    override func copy(_ sender: Any?) { _ = copy(to: copyPasteboard) }
    override func cut(_ sender: Any?) { copy(sender) }

    override func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        if menuItem.action == #selector(copy(_:)) || menuItem.action == #selector(cut(_:)) {
            return canCopy
        }
        return super.validateMenuItem(menuItem)
    }
}

// A stable egui label keeps its selection by scalar index when its text changes.
// AppKit uses UTF-16 offsets, including for non-BMP characters.
private extension String {
    func scalarRange(for range: NSRange) -> Range<Int> {
        func offset(_ utf16Offset: Int) -> Int {
            var index = utf16.index(startIndex, offsetBy: utf16Offset, limitedBy: endIndex) ?? endIndex
            if index.samePosition(in: unicodeScalars) == nil { utf16.formIndex(before: &index) }
            return unicodeScalars.distance(from: startIndex, to: index)
        }
        return offset(range.location)..<offset(NSMaxRange(range))
    }

    func utf16Range(for range: Range<Int>, first: Bool = true, last: Bool = true) -> NSRange {
        func offset(_ count: Int) -> Int {
            let index = unicodeScalars.index(startIndex, offsetBy: count, limitedBy: endIndex) ?? endIndex
            return index.utf16Offset(in: self)
        }
        let start = first ? offset(range.lowerBound) : 0
        let end = last ? offset(range.upperBound) : utf16.count
        return NSRange(location: start, length: end - start)
    }
}

extension NativeLabelSelection {
    static func updateValue(of field: NSTextField, to value: String) {
        if let editor = field.currentEditor() as? NSTextView {
            let native = editor as? NativeLabelTextView
            let range = native?.characterRange ?? field.stringValue.scalarRange(for: editor.selectedRange())
            let affinity = editor.selectionAffinity
            field.stringValue = value
            editor.string = value
            editor.restoreLabelSelection(value.utf16Range(for: range), affinity: affinity)
            // A shorter report clips the displayed range. A later report can
            // grow back before the user changes the selection.
            native?.characterRange = range
        } else if let drag = field.window?.firstResponder as? NativeLabelDragSelection,
                  let index = drag.spans.firstIndex(where: { $0.field === field }) {
            var updated = drag.spans
            let range = updated[index].characterRange ?? field.stringValue.scalarRange(for: updated[index].range)
            // Only the selection's two endpoints retain character offsets.
            // Intermediate labels and the edges adjoining them stay fully selected.
            let restored = value.utf16Range(for: range, first: index == 0, last: index == updated.count - 1)
            field.stringValue = value
            updated[index] = LabelSpan(field: field, range: restored)
            updated[index].characterRange = range
            drag.highlight(updated)
        } else {
            field.stringValue = value
        }
    }
}

extension NSTextField {
    func displayCaption(_ value: NSAttributedString) {
        let editor = currentEditor() as? NSTextView
        let selection = editor?.selectedRange()
        let affinity = editor?.selectionAffinity
        let label = editor as? NativeLabelTextView
        let endpoints = label?.characterRange
        attributedStringValue = value
        if let editor, let selection, let affinity {
            editor.textStorage?.setAttributedString(value)
            editor.restoreLabelSelection(selection, affinity: affinity)
            // The active report may be shorter than the user's original selection.
            label?.characterRange = endpoints
        }
    }
}

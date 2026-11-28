import AppKit
import CoreText

enum NativeTheme {
    static func rgb(_ red: CGFloat, _ green: CGFloat, _ blue: CGFloat) -> NSColor {
        NSColor(srgbRed: red / 255, green: green / 255, blue: blue / 255, alpha: 1)
    }

    static let text = rgb(29, 38, 54)
    static let muted = rgb(84, 96, 114)
    static let accent = rgb(54, 87, 198)
    static let accentSoft = rgb(233, 238, 255)
    static let danger = rgb(166, 49, 61)
    static let dangerSoft = rgb(252, 235, 238)
    static let surface = rgb(246, 247, 250)
    static let stroke = rgb(216, 221, 229)
    static let rail = rgb(238, 240, 245)
    static let hover = rgb(226, 230, 238)
    static let pressed = rgb(205, 213, 225)

    private static func asset(_ name: String) -> Data {
        var length = 0
        guard let bytes = waal_ui_asset(name, &length) else { preconditionFailure("Missing UI asset: \(name)") }
        return Data(bytesNoCopy: UnsafeMutableRawPointer(mutating: bytes), count: length, deallocator: .none)
    }

    private static func fontDescriptor(_ name: String) -> CTFontDescriptor {
        let descriptors = CTFontManagerCreateFontDescriptorsFromData(asset(name) as CFData) as? [CTFontDescriptor]
        guard let descriptor = descriptors?.first else { preconditionFailure("Invalid bundled font: \(name)") }
        return descriptor
    }
    private static let inter = fontDescriptor("InterVariable")
    private static let mono = fontDescriptor("monospace")

    static func monospace(_ size: CGFloat) -> NSFont {
        CTFontCreateWithFontDescriptor(mono, size, nil) as NSFont
    }

    private struct FontKey: Hashable {
        let size: CGFloat
        let weight: Int
    }
    private static var fonts: [FontKey: NSFont] = [:]
    static func font(_ size: CGFloat, semibold: Bool = false) -> NSFont {
        interFont(size, weight: semibold ? 620 : 430)
    }

    private static func interFont(_ size: CGFloat, weight: Int) -> NSFont {
        let key = FontKey(size: size, weight: weight)
        if let cached = fonts[key] { return cached }
        // Pin both axes. Core Text may otherwise adjust optical size with the point size.
        let axes: [UInt32: CGFloat] = [0x77676874: CGFloat(weight), 0x6F70737A: 14]
        let descriptor = CTFontDescriptorCreateCopyWithAttributes(inter, [kCTFontVariationAttribute: axes] as CFDictionary)
        let result = CTFontCreateWithFontDescriptor(descriptor, size, nil) as NSFont
        fonts[key] = result
        return result
    }

    // epaint takes horizontal advances from the unvaried Inter face even
    // when it renders semibold outlines. Inter has no legacy kern table.
    static func layoutWidth(_ title: String, size: CGFloat) -> CGFloat {
        (title as NSString).size(withAttributes: [.font: interFont(size, weight: 400), .kern: 0, .ligature: 0]).width
    }

    static func sectionHeading(_ value: String) -> NSAttributedString {
        NSAttributedString(string: value, attributes: [.font: font(10.5, semibold: true), .kern: 0.75, .foregroundColor: muted])
    }

    private struct IconKey: Hashable {
        let name: String
        let size: CGFloat
    }
    private static var icons: [IconKey: NSImage] = [:]
    static func icon(_ name: String, size: CGFloat) -> NSImage {
        let key = IconKey(name: name, size: size)
        if let cached = icons[key] { return cached }
        guard let image = NSImage(data: asset(name)) else { preconditionFailure("Invalid bundled icon: \(name)") }
        image.size = NSSize(width: size, height: size)
        image.isTemplate = true
        icons[key] = image
        return image
    }

    static func drawIcon(_ image: NSImage, in frame: NSRect, color: NSColor) {
        guard let graphics = NSGraphicsContext.current?.cgContext, !frame.isEmpty else { return }
        graphics.saveGState()
        graphics.beginTransparencyLayer(in: frame, auxiliaryInfo: nil)
        image.draw(in: frame, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
        graphics.setBlendMode(.sourceIn)
        graphics.setFillColor(color.cgColor)
        graphics.fill(frame)
        graphics.endTransparencyLayer()
        graphics.restoreGState()
    }
}

enum NativeButtonStyle { case primary, secondary, danger }

// egui::Spinner paints a single rotating arc, expanding and contracting as it turns.
final class NativeSpinner: NSProgressIndicator {
    private var animation: Timer?

    override init(frame: NSRect) {
        super.init(frame: frame)
        isIndeterminate = true
        isDisplayedWhenStopped = true
        setContentHuggingPriority(.required, for: .horizontal)
        setContentCompressionResistancePriority(.required, for: .horizontal)
        setAccessibilityRole(.progressIndicator)
    }

    required init?(coder: NSCoder) { fatalError("Use init(frame:)") }
    deinit { animation?.invalidate() }

    override var intrinsicContentSize: NSSize { NSSize(width: 28, height: 28) }
    override var alignmentRectInsets: NSEdgeInsets { .init() }
    override var isFlipped: Bool { true }

    override func viewWillMove(toWindow next: NSWindow?) {
        if let window {
            NotificationCenter.default.removeObserver(self, name: NSWindow.didChangeOcclusionStateNotification, object: window)
        }
        super.viewWillMove(toWindow: next)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let window {
            NotificationCenter.default.addObserver(self, selector: #selector(updateAnimation),
                name: NSWindow.didChangeOcclusionStateNotification, object: window)
        }
        updateAnimation()
    }

    override func viewDidHide() { super.viewDidHide(); updateAnimation() }
    override func viewDidUnhide() { super.viewDidUnhide(); updateAnimation() }

    @objc private func updateAnimation() {
        guard window?.occlusionState.contains(.visible) == true, !isHiddenOrHasHiddenAncestor else {
            animation?.invalidate()
            animation = nil
            return
        }
        guard animation == nil else { return }
        let timer = Timer(timeInterval: 1 / 60, repeats: true) { [weak self] _ in
            guard let self, !self.visibleRect.isEmpty else { return }
            self.needsDisplay = true
        }
        RunLoop.main.add(timer, forMode: .common)
        animation = timer
    }

    func arc(at time: TimeInterval) -> NSBezierPath {
        let path = NSBezierPath()
        let radius = min(bounds.width, bounds.height) / 2 - 2
        guard radius > 0 else { return path }
        let count = max(8, min(128, Int(radius.rounded())))
        let start = time * 2 * .pi
        let sweep = (4 * .pi / 3) * sin(time)
        for index in 0..<count {
            let angle = start + sweep * Double(index) / Double(count)
            let point = NSPoint(x: bounds.midX + radius * cos(angle), y: bounds.midY + radius * sin(angle))
            if index == 0 { path.move(to: point) } else { path.line(to: point) }
        }
        path.lineWidth = 3
        path.lineJoinStyle = .round
        return path
    }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.black.setStroke()
        arc(at: ProcessInfo.processInfo.systemUptime).stroke()
    }
}

import AppKit
import SwiftUI

struct SourceView: NSViewRepresentable {
    let source: String
    let firstLine: Int
    let lastLine: Int
    let share: Double
    var findRequest = 0
    @Environment(\.colorScheme) private var colorScheme

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.wantsLayer = true
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        let storage = NSTextStorage()
        let layout = NSLayoutManager()
        let container = NSTextContainer(size: NSSize(width: 800, height: 10_000_000))
        storage.addLayoutManager(layout)
        layout.addTextContainer(container)
        let text = NSTextView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), textContainer: container)
        text.isEditable = false
        text.isSelectable = true
        text.isRichText = false
        text.usesFindBar = true
        text.isIncrementalSearchingEnabled = true
        scroll.findBarPosition = .aboveContent
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        text.isHorizontallyResizable = true
        text.isVerticallyResizable = true
        text.minSize = .zero
        text.maxSize = NSSize(width: 10_000_000, height: 10_000_000)
        text.autoresizingMask = [.width]
        text.textContainerInset = NSSize(width: 14, height: 14)
        text.textContainer?.widthTracksTextView = false
        text.textContainer?.containerSize = NSSize(width: 100_000, height: 10_000_000)
        scroll.documentView = text
        let ruler = LineRuler(text: text, scroll: scroll)
        scroll.verticalRulerView = ruler
        scroll.hasVerticalRuler = true
        scroll.rulersVisible = true
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let text = scroll.documentView as? NSTextView else { return }
        defer {
            if context.coordinator.findRequest != findRequest {
                context.coordinator.findRequest = findRequest
                Self.showFindBar(in: text)
            }
        }
        let identity = "\(firstLine):\(lastLine):\(share):\(colorScheme)"
        guard !text.string.utf8.elementsEqual(source.utf8) || context.coordinator.identity != identity else { return }
        context.coordinator.identity = identity
        let font = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
        let content = NSMutableAttributedString(string: source, attributes: [.font: font, .foregroundColor: NSColor.textColor])
        if let regex = try? NSRegularExpression(pattern: #"(?m)//[^\n]*|"(?:\\.|[^"\\])*"|\b(?:as|async|await|break|const|continue|crate|dyn|else|enum|extern|false|fn|for|if|impl|in|let|loop|match|mod|move|mut|pub|ref|return|self|Self|static|struct|super|trait|true|type|unsafe|use|where|while)\b"#) {
            for match in regex.matches(in: source, range: NSRange(location: 0, length: content.length)) {
                let token = (source as NSString).substring(with: match.range)
                let color: NSColor = token.hasPrefix("//") ? .secondaryLabelColor : token.hasPrefix("\"") ? .systemRed : .systemPurple
                content.addAttribute(.foregroundColor, value: color, range: match.range)
            }
        }
        let range = Self.functionRange(source: source, firstLine: firstLine, lastLine: lastLine)
        if range.length > 0 {
            let alpha = 0.06 + 0.44 * min(max(share, 0), 1)
            content.addAttribute(.backgroundColor, value: NSColor.systemOrange.withAlphaComponent(alpha), range: range)
        }
        text.textStorage?.setAttributedString(content)
        if let layout = text.layoutManager, let container = text.textContainer {
            layout.ensureLayout(for: container)
            let used = layout.usedRect(for: container)
            text.setFrameSize(NSSize(width: max(scroll.contentSize.width, used.maxX + 2 * text.textContainerInset.width),
                                     height: max(scroll.contentSize.height, used.maxY + 2 * text.textContainerInset.height)))
        }
        (scroll.verticalRulerView as? LineRuler)?.setSource(source)
        text.scrollRangeToVisible(NSRange(location: range.location, length: 0))
        text.needsDisplay = true
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSScrollView, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 600, height: proposal.height ?? 400)
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator {
        var identity = ""
        var findRequest = 0
    }

    static func showFindBar(in text: NSTextView) {
        text.window?.makeFirstResponder(text)
        let action = NSMenuItem()
        action.tag = NSTextFinder.Action.showFindInterface.rawValue
        text.performFindPanelAction(action)
    }

    static func functionRange(source: String, firstLine: Int, lastLine: Int) -> NSRange {
        let text = source as NSString
        guard firstLine > 0, lastLine >= firstLine else { return NSRange(location: 0, length: 0) }
        var offset = 0
        var line = 1
        var start: Int?
        while offset < text.length {
            let range = text.lineRange(for: NSRange(location: offset, length: 0))
            if line == firstLine { start = range.location }
            offset = NSMaxRange(range)
            if line == lastLine { break }
            line += 1
        }
        guard let start else { return NSRange(location: 0, length: 0) }
        return NSRange(location: start, length: offset - start)
    }
}

final class LineRuler: NSRulerView {
    private weak var text: NSTextView?
    private var starts: [Int] = []

    init(text: NSTextView, scroll: NSScrollView) {
        self.text = text
        super.init(scrollView: scroll, orientation: .verticalRuler)
        clientView = text
        ruleThickness = 58
    }

    required init(coder: NSCoder) { fatalError("Use init(text:scroll:).") }

    func setSource(_ source: String) {
        starts = [0]
        let text = source as NSString
        var offset = 0
        while offset < text.length {
            offset = NSMaxRange(text.lineRange(for: NSRange(location: offset, length: 0)))
            if offset < text.length { starts.append(offset) }
        }
        needsDisplay = true
    }

    override func drawHashMarksAndLabels(in rect: NSRect) {
        guard let text, let layout = text.layoutManager, let container = text.textContainer,
              layout.numberOfGlyphs > 0 else { return }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: bounds).addClip()
        NSColor.windowBackgroundColor.setFill()
        bounds.fill()
        let visible = text.visibleRect
        let glyphs = layout.glyphRange(forBoundingRect: visible.offsetBy(dx: -text.textContainerInset.width, dy: -text.textContainerInset.height), in: container)
        let characters = layout.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 10, weight: .regular),
            .foregroundColor: NSColor.secondaryLabelColor
        ]
        for (index, start) in starts.enumerated() where start >= characters.location && start <= NSMaxRange(characters) {
            let glyph = layout.glyphIndexForCharacter(at: start)
            let line = layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
            let point = convert(NSPoint(x: 0, y: line.minY + text.textContainerInset.height), from: text)
            let label = "\(index + 1)" as NSString
            label.draw(at: NSPoint(x: ruleThickness - label.size(withAttributes: attributes).width - 10, y: point.y), withAttributes: attributes)
        }
    }
}

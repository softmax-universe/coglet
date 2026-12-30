import AppKit
import SoftmaxCore
import SwiftUI

@MainActor final class SourceSurfaceSession: ObservableObject {
    @Published var content: DisplayContent
    @Published var decisions: [Int: Bool] = [:]
    var onDecision: (@MainActor (Int, Bool) -> Void)?
    init(content: DisplayContent) { self.content = content }
    var text: String {
        switch content {
        case .code(let code): return code.text
        case .diff(let diff): return diff.text
        case .log(let log): return log.text
        default: return ""
        }
    }
    func decide(_ hunk: Int, approved: Bool) {
        guard case .diff(let diff) = content, diff.review, diff.hunks.indices.contains(hunk),
              decisions[hunk] == nil, let onDecision else { return }
        decisions[hunk] = approved
        onDecision(hunk, approved)
    }
    func release() { onDecision = nil; content = .text(""); decisions = [:] }
}

struct SourceSurfaceView: View {
    @ObservedObject var session: SourceSurfaceSession
    @State private var jump = "1"
    @State private var line = 1
    @State private var jumpRevision = 0
    @State private var follow = true
    @State private var sideBySide = false
    @State private var exportError: String?
    @State private var scrollSync = SourceScrollSync()
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        GeometryReader { geometry in
        VStack(spacing: 0) {
            // Two rows keep toolbar actions accessible at the 320-point minimum,
            // even with the largest Settings text. No fixed-height clipping.
            HStack {
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(session.text, forType: .string)
                }.accessibilityLabel("Copy visible content")
                Button("Export…", action: export)
                Spacer(minLength: 0)
            }.padding(8)
            HStack {
                if case .code = session.content {
                    TextField("Line", text: $jump).frame(maxWidth: 100)
                        .accessibilityLabel("Jump to line").onSubmit(jumpToLine)
                    Button("Go", action: jumpToLine)
                } else if case .diff = session.content {
                    Toggle("Side by side", isOn: $sideBySide)
                } else {
                    Toggle("Follow tail", isOn: $follow)
                }
                Spacer(minLength: 0)
            }.padding(.horizontal, 8).padding(.bottom, 8)
            if let exportError {
                Text(exportError).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true).padding(8)
            }
            Divider()
            if case .diff(let diff) = session.content, sideBySide {
                HStack(spacing: 1) {
                    source(diff.columns.0, language: "diff", sync: scrollSync)
                    Divider()
                    source(diff.columns.1, language: "diff", sync: scrollSync)
                }
            } else {
                switch session.content {
                case .code(let code): source(code.text, language: code.language)
                case .diff(let diff): source(diff.text, language: "diff")
                case .log(let log): SourceTextView(text: log.text, language: "log", runs: log.runs, follow: follow)
                default: EmptyView()
                }
            }
            if case .diff(let diff) = session.content, diff.review {
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(Array(diff.hunks.enumerated()), id: \.offset) { index, header in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: "Hunk \(index + 1): \(header)").textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let approved = session.decisions[index] {
                                    Text(approved ? "Approved" : "Rejected")
                                } else {
                                    HStack {
                                        Button("Approve") { session.decide(index, approved: true) }
                                        Button("Reject") { session.decide(index, approved: false) }
                                    }.accessibilityLabel("Review hunk \(index + 1)")
                                }
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
                }.frame(maxHeight: min(120 * scale, geometry.size.height / 4))
            }
        }
        }
        .onAppear {
            if case .code(let code) = session.content { line = code.line; jump = String(line); jumpRevision += 1 }
            if case .diff(let diff) = session.content { sideBySide = diff.sideBySide }
        }
    }

    private func source(_ text: String, language: String, sync: SourceScrollSync? = nil) -> some View {
        SourceTextView(text: text, language: language, line: line, jumpRevision: jumpRevision, sync: sync)
    }
    private func jumpToLine() {
        guard let requested = Int(jump) else { return }
        line = min(max(requested, 1), session.text.components(separatedBy: "\n").count)
        jump = String(line); jumpRevision += 1
    }
    private func export() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "display.txt"
        // Capture the visible tail at user invocation, not a later stream update.
        let text = session.text
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            do { try text.write(to: url, atomically: true, encoding: .utf8); exportError = nil }
            catch { exportError = "The content could not be exported. Choose another location." }
        }
    }
}

/// Native selectable read-only source text, with two-axis scrolling for long lines.
struct SourceTextView: NSViewRepresentable {
    let text: String
    let language: String
    var runs: [DisplayLog.Run] = []
    var line = 1
    var jumpRevision = 0
    var follow = false
    var sync: SourceScrollSync?
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    final class Coordinator {
        var text: String?
        var runs: [DisplayLog.Run] = []
        var scale = 0.0
        var dark = false
        var high = false
        var jump = -1
    }
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.hasHorizontalScroller = true
        scroll.drawsBackground = false
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        sync?.add(scroll)
        view.isEditable = false; view.isSelectable = true; view.isRichText = false
        view.isAutomaticLinkDetectionEnabled = false; view.isAutomaticDataDetectionEnabled = false
        view.isHorizontallyResizable = true; view.isVerticallyResizable = true
        view.autoresizingMask = [.width]
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        view.textContainer?.widthTracksTextView = false
        view.textContainer?.containerSize = view.maxSize
        view.textContainerInset = NSSize(width: 10, height: 10)
        view.drawsBackground = false
        view.setAccessibilityLabel(language == "log" ? "Terminal output" : "Read-only source with line numbers")
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        let c = context.coordinator
        let dark = scheme == .dark, high = contrast == .increased
        if c.text != text || c.runs != runs || c.scale != scale || c.dark != dark || c.high != high {
            let selection = view.selectedRange(), origin = scroll.contentView.bounds.origin
            view.textStorage?.setAttributedString(SourceSurfaceStyle.render(text, language: language, runs: runs,
                scale: scale, dark: dark, highContrast: high))
            // NSTextView ranges address UTF-16, not Swift characters. Clamp the
            // start first, then the remaining length without adding (and risking
            // overflow in) the old range's location and length.
            let count = view.string.utf16.count
            let location = min(selection.location, count)
            view.setSelectedRange(NSRange(location: location, length: min(selection.length, count - location)))
            scroll.contentView.scroll(to: origin)
            c.text = text; c.runs = runs; c.scale = scale; c.dark = dark; c.high = high
        }
        // Follow on every stream update; no automatic scrolling when paused.
        // After AppKit has sized the new text.
        if follow { DispatchQueue.main.async { view.scrollToEndOfDocument(nil) } }
        if language != "log", c.jump != jumpRevision {
            let lines = view.string.components(separatedBy: "\n")
            let offset = lines.prefix(max(0, min(line, lines.count) - 1)).reduce(0) { $0 + $1.utf16.count + 1 }
            c.jump = jumpRevision
            if language != "diff" {
                // Select the line so that the target is visible, after AppKit has sized the view.
                let length = lines.isEmpty ? 0 : lines[max(0, min(line, lines.count) - 1)].utf16.count
                let range = NSRange(location: offset, length: length)
                view.setSelectedRange(range)
                DispatchQueue.main.async { view.scrollRangeToVisible(range) }
            }
        }
    }
}

/// Keeps the two diff columns on the same rows. Both hold equally many unwrapped lines.
@MainActor final class SourceScrollSync: NSObject {
    private let views = NSHashTable<NSScrollView>.weakObjects()
    func add(_ scroll: NSScrollView) {
        views.add(scroll)
        scroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled(_:)),
                                               name: NSView.boundsDidChangeNotification, object: scroll.contentView)
    }
    @objc private func scrolled(_ notification: Notification) {
        guard let source = notification.object as? NSClipView else { return }
        for scroll in views.allObjects where scroll.contentView !== source {
            let origin = scroll.contentView.bounds.origin
            guard abs(origin.y - source.bounds.origin.y) > 0.5 else { continue }
            scroll.contentView.scroll(to: NSPoint(x: origin.x, y: source.bounds.origin.y))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
    }
}

/// All foregrounds use reviewed theme tokens (including ANSI classes), never
/// terminal-provided RGB or background colors that could conceal output.
enum SourceSurfaceStyle {
    static func color(_ tone: Int, dark: Bool, high: Bool) -> NSColor {
        if high { return .textColor }
        if tone == 3 { return NSColor(dark ? SoftmaxDesignTokens.Dark.muted : SoftmaxDesignTokens.Light.muted) }
        if tone == 1 { return NSColor(dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger) }
        if tone == 2 { return NSColor(dark ? SoftmaxDesignTokens.Dark.accent : SoftmaxDesignTokens.Light.accent) }
        return NSColor(dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
    }
    static func render(_ text: String, language: String, runs: [DisplayLog.Run] = [],
                       scale: Double, dark: Bool, highContrast: Bool = false) -> NSAttributedString {
        let font = NSFont.monospacedSystemFont(ofSize: SoftmaxDesignTokens.fontBody * scale, weight: .regular)
        let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color(0, dark: dark, high: highContrast)]
        let result = NSMutableAttributedString(string: "")
        if language == "log" {
            for run in runs {
                var attributes = base
                attributes[.foregroundColor] = color(run.color == 1 ? 1 : run.color == nil ? 0 : 2, dark: dark, high: highContrast)
                result.append(NSAttributedString(string: run.text, attributes: attributes))
            }
            return result
        }
        let lines = text.components(separatedBy: "\n")
        let digits = String(lines.count).count
        let keywords = "\\b(?:let|var|func|struct|class|enum|public|private|import|return|if|else|for|while|try|throw|def|from|as|in|fn|pub|use|impl|const|function|async|await|true|false|null|None|nil)\\b"
        // Keywords, then strings, then comments: a later tone wins where they overlap.
        let patterns: [(String, Int)] = language == "plain" || language == "diff" ? []
            : [(keywords, 2), ("\"(?:[^\"\\\\]|\\\\.)*\"|'(?:[^'\\\\]|\\\\.)*'", 1), (language == "python" || language == "shell" ? "#.*$" : "//.*$", 3)]
        let expressions = patterns.compactMap { pattern, tone in (try? NSRegularExpression(pattern: pattern)).map { ($0, tone) } }
        for (index, line) in lines.enumerated() {
            let prefix = String(repeating: " ", count: digits - String(index + 1).count) + "\(index + 1)  "
            result.append(NSAttributedString(string: prefix, attributes: base))
            let start = result.length
            result.append(NSAttributedString(string: line, attributes: base))
            if language == "diff", line.hasPrefix("+") || line.hasPrefix("-") {
                result.addAttribute(.foregroundColor, value: color(line.hasPrefix("-") ? 1 : 2, dark: dark, high: highContrast), range: NSRange(location: start, length: line.utf16.count))
            }
            for (regex, tone) in expressions {
                for match in regex.matches(in: line, range: NSRange(location: 0, length: line.utf16.count)) {
                    result.addAttribute(.foregroundColor, value: color(tone, dark: dark, high: highContrast), range: NSRange(location: start + match.range.location, length: match.range.length))
                }
            }
            if index < lines.count - 1 { result.append(NSAttributedString(string: "\n", attributes: base)) }
        }
        return result
    }
}

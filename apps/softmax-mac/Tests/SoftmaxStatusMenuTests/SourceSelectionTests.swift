import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class SourceSelectionTests: XCTestCase {
    func testLogAppendAndAppearanceScaleRerendersKeepCopyableSelectionAndPausedScroll() throws {
        var log = DisplayLog()
        try log.append((0..<120).map { "output \($0)" }.joined(separator: "\n"))
        let fixture = Fixture(text: log.text, language: "log", runs: log.runs)
        let mounted = Mounted(fixture)
        defer { mounted.close() }
        let text = try mounted.textView()
        let scroll = try XCTUnwrap(text.enclosingScrollView)
        let range = (text.string as NSString).range(of: "output 12\noutput 13")
        text.setSelectedRange(range)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 100))
        scroll.reflectScrolledClipView(scroll.contentView)
        let origin = scroll.contentView.bounds.origin

        try log.append("\nappended chunk")
        fixture.runs = log.runs; fixture.text = log.text
        mounted.settle()
        XCTAssertTrue(try mounted.textView() === text, "Exercise the existing native editor, not a replacement")
        XCTAssertTrue(text.string.hasSuffix("appended chunk"))
        assertSelection(text, range, "output 12\noutput 13")
        XCTAssertEqual(scroll.contentView.bounds.origin, origin)

        fixture.dark = true
        mounted.settle()
        assertSelection(text, range, "output 12\noutput 13")
        XCTAssertEqual(scroll.contentView.bounds.origin, origin)
        fixture.high = true; fixture.scale = 1.6
        mounted.settle()
        assertSelection(text, range, "output 12\noutput 13")
        XCTAssertEqual(scroll.contentView.bounds.origin, origin)
        let font = try XCTUnwrap(text.textStorage?.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)
        XCTAssertEqual(font.pointSize, SoftmaxDesignTokens.fontBody * 1.6, accuracy: 0.01)
    }

    func testShrinkingSourceClampsBothEndsAndEmptyContent() throws {
        let fixture = Fixture(text: "abcdefghij", language: "plain")
        let mounted = Mounted(fixture)
        defer { mounted.close() }
        let text = try mounted.textView()
        text.setSelectedRange(NSRange(location: 5, length: 7))
        fixture.text = "abcde"
        mounted.settle()
        // Rendered source includes the three UTF-16 units of the line-number prefix.
        assertSelection(text, NSRange(location: 5, length: 3), "cde")
        text.setSelectedRange(NSRange(location: 7, length: 1))
        fixture.text = "a"
        mounted.settle()
        assertSelection(text, NSRange(location: 4, length: 0), "")

        var log = DisplayLog()
        try log.append("abcdef")
        let logFixture = Fixture(text: log.text, language: "log", runs: log.runs)
        let logMounted = Mounted(logFixture)
        defer { logMounted.close() }
        let logView = try logMounted.textView()
        logView.setSelectedRange(NSRange(location: 2, length: 4))
        logFixture.text = ""; logFixture.runs = []
        logMounted.settle()
        assertSelection(logView, NSRange(location: 0, length: 0), "")
    }

    func testNonASCIISelectionUsesRenderedUTF16AndJumpStillSelectsTargetLine() throws {
        let fixture = Fixture(text: "前🙂e\u{301}\n次の行", language: "plain")
        let mounted = Mounted(fixture)
        defer { mounted.close() }
        let text = try mounted.textView()
        let selected = "🙂e\u{301}"
        let range = (text.string as NSString).range(of: selected)
        XCTAssertEqual(range.length, 4)
        text.setSelectedRange(range)
        fixture.scale = 1.6; fixture.dark = true
        mounted.settle()
        assertSelection(text, range, selected)
        fixture.text += "\n追加"
        mounted.settle()
        assertSelection(text, range, selected)
        fixture.line = 2; fixture.jump += 1
        mounted.settle()
        assertSelection(text, (text.string as NSString).range(of: "2  次の行"), "2  次の行")
    }

    func testFollowTailStillScrollsOnAppendWithoutCollapsingSelection() throws {
        var log = DisplayLog()
        try log.append("selected\n" + String(repeating: "line\n", count: 120))
        let fixture = Fixture(text: log.text, language: "log", runs: log.runs)
        fixture.follow = true
        let mounted = Mounted(fixture)
        defer { mounted.close() }
        let text = try mounted.textView()
        let scroll = try XCTUnwrap(text.enclosingScrollView)
        text.setSelectedRange(NSRange(location: 0, length: 8))
        scroll.contentView.scroll(to: .zero)
        try log.append(String(repeating: "new line\n", count: 30))
        fixture.runs = log.runs; fixture.text = log.text
        mounted.settle()
        assertSelection(text, NSRange(location: 0, length: 8), "selected")
        XCTAssertGreaterThan(scroll.contentView.bounds.origin.y, 0)
        XCTAssertGreaterThanOrEqual(scroll.contentView.bounds.maxY, text.bounds.maxY - 2)
    }

    private func assertSelection(_ view: NSTextView, _ range: NSRange, _ expected: String,
                                 file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(view.selectedRange(), range, file: file, line: line)
        // The exact selected bytes remain available to the native Copy command.
        let selected = view.selectedRange()
        guard selected.location <= (view.string as NSString).length,
              selected.length <= (view.string as NSString).length - selected.location else {
            XCTFail("Out-of-bounds selection", file: file, line: line); return
        }
        XCTAssertEqual((view.string as NSString).substring(with: selected), expected, file: file, line: line)
    }

    @MainActor private final class Fixture: ObservableObject {
        @Published var text: String
        let language: String
        @Published var runs: [DisplayLog.Run]
        @Published var scale = 1.0
        @Published var dark = false
        @Published var high = false
        @Published var line = 1
        @Published var jump = 0
        @Published var follow = false
        init(text: String, language: String, runs: [DisplayLog.Run] = []) {
            self.text = text; self.language = language; self.runs = runs
        }
    }

    private struct Harness: View {
        @ObservedObject var fixture: Fixture
        var body: some View {
            SourceTextView(text: fixture.text, language: fixture.language, runs: fixture.runs,
                           line: fixture.line, jumpRevision: fixture.jump, follow: fixture.follow)
                .environment(\.softmaxTextScale, fixture.scale)
                .environment(\.colorScheme, fixture.dark ? .dark : .light)
        }
    }

    @MainActor private final class Mounted {
        let host: NSHostingView<Harness>
        let window: NSWindow
        private let fixture: Fixture
        init(_ fixture: Fixture) {
            self.fixture = fixture
            host = NSHostingView(rootView: Harness(fixture: fixture))
            window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 240),
                              styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host; window.orderBack(nil)
            settle()
        }
        func settle() {
            // colorSchemeContrast is read-only: the window appearance supplies it.
            window.appearance = NSAppearance(named: fixture.high
                ? (fixture.dark ? .accessibilityHighContrastDarkAqua : .accessibilityHighContrastAqua)
                : (fixture.dark ? .darkAqua : .aqua))
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
            host.layoutSubtreeIfNeeded()
        }
        func textView() throws -> NSTextView {
            func find(_ view: NSView) -> NSTextView? {
                if let text = view as? NSTextView { return text }
                return view.subviews.lazy.compactMap(find).first
            }
            return try XCTUnwrap(find(host))
        }
        func close() { window.contentView = nil; window.close() }
    }
}

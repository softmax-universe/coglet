import AppKit
import SwiftUI
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
final class ConversationImagePasteTests: XCTestCase {
    private func png() throws -> Data {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 240, pixelsHigh: 120,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        for x in 0..<240 { for y in 0..<120 { bitmap.setColor(.systemBlue, atX: x, y: y) } }
        return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
    }
    private func board() -> NSPasteboard { NSPasteboard.withUniqueName() }

    func testPasteRemoveAndPlainText() throws {
        _ = NSApplication.shared
        let board = board(); defer { board.releaseGlobally() }
        board.setData(try png(), forType: .png)
        let state = BubbleState()
        state.draft = "What color?"
        XCTAssertTrue(state.pasteImage(board))
        let attachment = try XCTUnwrap(state.attachment)
        XCTAssertEqual(attachment.image.type, "image/jpeg")
        XCTAssertLessThanOrEqual(attachment.image.data.count, ConversationImage.maximumBase64Bytes)
        XCTAssertEqual(state.draft, "What color?")
        state.removeImage(); XCTAssertNil(state.attachment)
        board.clearContents(); board.setString("plain text", forType: .string)
        XCTAssertFalse(state.pasteImage(board)); XCTAssertNil(state.imageError)
    }

    func testCopiedImageFileAndLimits() throws {
        let board = board(); defer { board.releaseGlobally() }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("fixture.png")
        try png().write(to: file)
        board.writeObjects([file as NSURL])
        XCTAssertNotNil(try ConversationImagePaste.read(board))
        XCTAssertThrowsError(try ConversationImagePaste.decode(Data(repeating: 0, count: ConversationImagePaste.maximumInputBytes + 1)))
        XCTAssertThrowsError(try ConversationImage(type: "image/png", bytes: Data(repeating: 0, count: 122_881)))
        XCTAssertThrowsError(try ConversationImage(type: "image/svg+xml", bytes: Data("<svg/>".utf8)))
        board.clearContents(); board.setData(Data("bad".utf8), forType: .png)
        let state = BubbleState(); XCTAssertTrue(state.pasteImage(board))
        XCTAssertNil(state.attachment); XCTAssertNotNil(state.imageError)
    }

    func testNativePasteHandlerDoesNotInsertAttachmentIntoText() throws {
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        editor.string = "keep words"
        var pasted = 0
        editor.onPasteImage = { _ in pasted += 1; return true }
        editor.paste(nil)
        XCTAssertEqual(pasted, 1); XCTAssertEqual(editor.string, "keep words")
    }

    func testAttachmentLayoutAtBothTextSizes() throws {
        _ = NSApplication.shared
        for scale in [1.0, 1.5] {
            let state = BubbleState(); state.presentation = .composer
            state.attachment = try ConversationImagePaste.decode(png())
            let model = ShellModel(testing: true)
            var frames: [String: CGRect] = [:]
            let view = BabybearComposerView(model: model, state: state, dismiss: {}, frameChanged: { frames[$0] = $1 })
                .environment(\.softmaxTextScale, scale)
            let host = NSHostingView(rootView: view)
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 600), styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            window.orderBack(nil)
            host.frame.size = host.fittingSize
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.1))
            let bubble = try XCTUnwrap(frames["bubble"])
            for key in ["chat.image", "chat.draft", "chat.send"] {
                let frame = try XCTUnwrap(frames[key])
                XCTAssertTrue(bubble.insetBy(dx: -1, dy: -1).contains(frame), "\(key), scale \(scale)")
            }
            window.contentView = nil; window.close()
        }
    }
}

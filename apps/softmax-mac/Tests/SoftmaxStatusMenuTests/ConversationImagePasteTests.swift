import AppKit
import ImageIO
import UniformTypeIdentifiers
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

    func testPasteRemoveAndPlainText() async throws {
        _ = NSApplication.shared
        let board = board(); defer { board.releaseGlobally() }
        board.setData(try png(), forType: .png)
        let state = BubbleState()
        state.draft = "What color?"
        XCTAssertTrue(state.pasteImage(board))
        await state.imagePasteTask?.value
        let attachment = try XCTUnwrap(state.attachment)
        XCTAssertEqual(attachment.image.type, "image/jpeg")
        XCTAssertLessThanOrEqual(attachment.image.data.count, ConversationImage.maximumBase64Bytes)
        XCTAssertEqual(state.draft, "What color?")
        state.removeImage(); XCTAssertNil(state.attachment)
        board.clearContents(); board.setString("plain text", forType: .string)
        XCTAssertFalse(state.pasteImage(board)); XCTAssertNil(state.imageError)
    }

    func testCopiedImageFileAndLimits() async throws {
        let board = board(); defer { board.releaseGlobally() }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("fixture.png")
        try png().write(to: file)
        board.writeObjects([file as NSURL])
        let input = try XCTUnwrap(ConversationImagePaste.capture(board))
        let decoded = try await Task.detached { try input.load() }.value
        XCTAssertEqual(decoded.image.type, "image/jpeg")
        // Exercise the default decoder, not the suspending fake. Input.load's
        // queue precondition fails if production file I/O/decoding returns to
        // the main queue, even if all ordering tests still pass.
        let fileState = BubbleState()
        XCTAssertTrue(fileState.pasteImage(board))
        await fileState.imagePasteTask?.value
        XCTAssertNotNil(fileState.attachment)
        XCTAssertNil(fileState.imageError)
        XCTAssertThrowsError(try ConversationImagePaste.decode(Data(repeating: 0, count: ConversationImagePaste.maximumInputBytes + 1)))
        XCTAssertThrowsError(try ConversationImage(type: "image/png", bytes: Data(repeating: 0, count: 122_881)))
        XCTAssertThrowsError(try ConversationImage(type: "image/svg+xml", bytes: Data("<svg/>".utf8)))
        board.clearContents(); board.setData(Data("bad".utf8), forType: .png)
        let state = BubbleState(); XCTAssertTrue(state.pasteImage(board))
        await state.imagePasteTask?.value
        XCTAssertNil(state.attachment); XCTAssertNotNil(state.imageError)
    }

    /// The worker cannot finish until the test releases it. No sleeps or timing thresholds.
    private actor HeldDecoder {
        private var pending: [Int: CheckedContinuation<ConversationImagePaste.Decoded, Error>] = [:]
        private var started: Set<Int> = []
        private var waiters: [Int: CheckedContinuation<Void, Never>] = [:]
        private var next = 0

        func decode(_ input: ConversationImagePaste.Input) async throws -> ConversationImagePaste.Decoded {
            let id = next; next += 1
            return try await withCheckedThrowingContinuation { continuation in
                pending[id] = continuation
                started.insert(id)
                waiters.removeValue(forKey: id)?.resume()
            }
        }
        func waitForStart(_ id: Int) async {
            if started.contains(id) { return }
            await withCheckedContinuation { waiters[id] = $0 }
        }
        func finish(_ id: Int, _ result: Result<ConversationImagePaste.Decoded, Error>) {
            pending.removeValue(forKey: id)!.resume(with: result)
        }
    }

    func testHeldDecoderLeavesMainActorResponsiveAndNewerPasteWins() async throws {
        let held = HeldDecoder()
        let state = BubbleState(imageDecoder: { try await held.decode($0) })
        let board = board(); defer { board.releaseGlobally() }
        let bytes = try png()
        let decoded = try await Task.detached { try ConversationImagePaste.decodeImage(bytes) }.value
        board.setData(bytes, forType: .png)
        XCTAssertTrue(state.pasteImage(board))
        let first = try XCTUnwrap(state.imagePasteTask)
        await held.waitForStart(0)
        // This main-actor work runs while decoding is still held.
        state.draft = "still responsive"
        XCTAssertEqual(state.draft, "still responsive")
        XCTAssertNil(state.attachment)
        XCTAssertTrue(state.pasteImage(board))
        let second = try XCTUnwrap(state.imagePasteTask)
        await held.waitForStart(1)
        await held.finish(1, .success(decoded)); await second.value
        let newer = try XCTUnwrap(state.attachment?.id)
        await held.finish(0, .success(decoded)); await first.value
        XCTAssertEqual(state.attachment?.id, newer)
        XCTAssertNil(state.imageError)
    }

    func testRemovalAndCompletedSendRetireHeldPaste() async throws {
        for send in [false, true] {
            let held = HeldDecoder()
            let state = BubbleState(imageDecoder: { try await held.decode($0) })
            let board = board(); defer { board.releaseGlobally() }
            let bytes = try png()
            state.attachment = try ConversationImagePaste.decode(bytes)
            board.setData(bytes, forType: .png)
            XCTAssertTrue(state.pasteImage(board))
            let task = try XCTUnwrap(state.imagePasteTask)
            await held.waitForStart(0)
            if send {
                state.imageSendCompleted(request: state.imagePasteRequest, attachmentID: state.attachment?.id)
            } else { state.removeImage() }
            let decoded = try await Task.detached { try ConversationImagePaste.decodeImage(bytes) }.value
            await held.finish(0, .success(decoded)); await task.value
            XCTAssertNil(state.attachment); XCTAssertNil(state.imageError)
        }
    }

    func testSendDoesNotRetireNewerPasteAndStaleErrorCannotOverwriteIt() async throws {
        let held = HeldDecoder()
        let state = BubbleState(imageDecoder: { try await held.decode($0) })
        let board = board(); defer { board.releaseGlobally() }
        let bytes = try png()
        state.attachment = try ConversationImagePaste.decode(bytes)
        let submittedID = state.attachment?.id
        let submittedRequest = state.imagePasteRequest
        board.setData(bytes, forType: .png)
        XCTAssertTrue(state.pasteImage(board))
        let first = try XCTUnwrap(state.imagePasteTask)
        await held.waitForStart(0)
        XCTAssertTrue(state.pasteImage(board))
        let second = try XCTUnwrap(state.imagePasteTask)
        await held.waitForStart(1)
        state.imageSendCompleted(request: submittedRequest, attachmentID: submittedID)
        let decoded = try await Task.detached { try ConversationImagePaste.decodeImage(bytes) }.value
        await held.finish(1, .success(decoded)); await second.value
        let newer = state.attachment?.id
        await held.finish(0, .failure(ConversationImagePaste.Failure.unreadable)); await first.value
        XCTAssertNotNil(newer); XCTAssertEqual(state.attachment?.id, newer); XCTAssertNil(state.imageError)
    }

    func testDecodeFailurePreservesPreviousAttachment() async throws {
        let state = BubbleState()
        state.attachment = try ConversationImagePaste.decode(png())
        let previous = state.attachment?.id
        let board = board(); defer { board.releaseGlobally() }
        board.setData(Data("bad".utf8), forType: .png)
        XCTAssertTrue(state.pasteImage(board)); await state.imagePasteTask?.value
        XCTAssertEqual(state.attachment?.id, previous); XCTAssertNotNil(state.imageError)
    }

    func testFileRefusalsAndMetadataStripping() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("fixture.png")
        let bytes = try png()
        try bytes.write(to: file)
        let link = folder.appendingPathComponent("link.png")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: file)
        let directory = folder.appendingPathComponent("directory.png")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        let oversized = folder.appendingPathComponent("large.png")
        FileManager.default.createFile(atPath: oversized.path, contents: nil)
        let handle = try FileHandle(forWritingTo: oversized)
        try handle.truncate(atOffset: UInt64(ConversationImagePaste.maximumInputBytes + 1)); try handle.close()
        for url in [link, directory, oversized] {
            do {
                _ = try await Task.detached { try ConversationImagePaste.Input.file(url).load() }.value
                XCTFail("accepted nonregular, linked, or oversized file")
            } catch { /* Refused without replacing any draft state. */ }
        }
        let source = try XCTUnwrap(CGImageSourceCreateWithData(bytes as CFData, nil))
        let pixels = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        let tagged = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(tagged, UTType.jpeg.identifier as CFString, 1, nil))
        let comment = "private fixture metadata"
        CGImageDestinationAddImage(destination, pixels, [
            kCGImagePropertyExifDictionary: [kCGImagePropertyExifUserComment: comment]
        ] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        func properties(_ data: Data) throws -> [String: Any] {
            let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
            return try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [String: Any])
        }
        let inputProperties = try properties(tagged as Data)
        let inputExif = try XCTUnwrap(inputProperties[kCGImagePropertyExifDictionary as String] as? [String: Any])
        XCTAssertEqual(inputExif[kCGImagePropertyExifUserComment as String] as? String, comment)
        let taggedBytes = tagged as Data
        let decoded = try await Task.detached { try ConversationImagePaste.decodeImage(taggedBytes) }.value
        let jpeg = try XCTUnwrap(Data(base64Encoded: decoded.image.data))
        let outputProperties = try properties(jpeg)
        let outputExif = outputProperties[kCGImagePropertyExifDictionary as String] as? [String: Any] ?? [:]
        // ImageIO synthesizes color space and dimensions when encoding fresh pixels.
        // Permit only those structural fields, never any source EXIF payload.
        let structural = Set([kCGImagePropertyExifColorSpace, kCGImagePropertyExifPixelXDimension,
                              kCGImagePropertyExifPixelYDimension].map { $0 as String })
        XCTAssertTrue(Set(outputExif.keys).isSubset(of: structural), "Unexpected EXIF: \(outputExif)")
        XCTAssertNil(outputExif[kCGImagePropertyExifUserComment as String])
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

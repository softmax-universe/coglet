import AppKit
import CoreImage
import ImageIO
import SoftmaxCore
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import Softmax

/// Pairing QR images are read off the main actor, within bounds, and only the current import counts.
@MainActor
final class HubPairingQRImportTests: XCTestCase {
    private let envelope = #"{"name":"Test router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:443"]}"#
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    func testOneValidCodeIsReturned() throws {
        XCTAssertEqual(try HubPairingQRDecoder.decode(try qrFile([envelope])), envelope)
    }

    func testMissingMultipleAndInvalidCodesAreRefused() throws {
        let blank = try write("blank.png", png(width: 400, height: 400))
        let refused = try [blank, qrFile([envelope, envelope]), qrFile(["not a pairing envelope"])]
        for url in refused {
            assertFailure(.noPairingCode, url)
        }
    }

    func testUnreadableUndecodableAndOversizedFilesAreRefused() throws {
        try makeDirectory()
        assertFailure(.unreadable, directory.appendingPathComponent("missing.png"))
        assertFailure(.unreadable, directory)
        assertFailure(.undecodable, try write("garbage.png", Data("not an image".utf8)))
        assertFailure(.undecodable, try write("empty.png", Data()))
        assertFailure(.tooLarge, try write("bytes.png", Data(count: HubPairingQRDecoder.maxBytes + 1)))
        // Both are small files whose decoded size is over a limit.
        assertFailure(.tooLarge, try write("wide.png", png(width: HubPairingQRDecoder.maxSide + 1, height: 8)))
        assertFailure(.tooLarge, try write("pixels.png", png(width: 8_000, height: 6_251)))
    }

    func testHeldDecoderLeavesTheMainActorFree() async throws {
        let gate = DispatchSemaphore(value: 0)
        let importer = HubPairingQRImport { _ in
            // Fails instead of hanging if the decoder were ever run on the main thread.
            guard !Thread.isMainThread, gate.wait(timeout: .now() + 10) == .success else {
                throw HubPairingQRFailure.unreadable
            }
            return "held"
        }
        var accepted: [String] = []
        importer.start(directory) { accepted.append($0) }
        var beats = 0
        for _ in 0..<5 {
            try await Task.sleep(for: .milliseconds(10))
            beats += 1
        }
        XCTAssertEqual(beats, 5)
        XCTAssertEqual(importer.phase, .reading)
        XCTAssertTrue(accepted.isEmpty)
        gate.signal()
        await importer.task?.value
        XCTAssertEqual(accepted, ["held"])
        XCTAssertEqual(importer.phase, .idle)
    }

    /// Dismissal, typing, manual entry and connecting all call `cancel`.
    func testCancelledResultIsIgnored() async {
        let gate = DispatchSemaphore(value: 0)
        let importer = HubPairingQRImport { _ in
            _ = gate.wait(timeout: .now() + 10)
            return "late"
        }
        var accepted: [String] = []
        importer.start(directory) { accepted.append($0) }
        let stale = importer.task
        importer.cancel()
        XCTAssertEqual(importer.phase, .idle)
        gate.signal()
        await stale?.value
        XCTAssertTrue(accepted.isEmpty)
        XCTAssertEqual(importer.phase, .idle)
    }

    func testNewerImportWinsOverAnOlderOneThatFinishesLater() async {
        let gate = DispatchSemaphore(value: 0)
        let importer = HubPairingQRImport { url in
            if url.lastPathComponent == "old" { _ = gate.wait(timeout: .now() + 10) }
            return url.lastPathComponent
        }
        var accepted: [String] = []
        importer.start(directory.appendingPathComponent("old")) { accepted.append($0) }
        let stale = importer.task
        importer.start(directory.appendingPathComponent("new")) { accepted.append($0) }
        await importer.task?.value
        gate.signal()
        await stale?.value
        XCTAssertEqual(accepted, ["new"])
        XCTAssertEqual(importer.phase, .idle)
    }

    func testFailureIsShownAndTheNextImportRecovers() async {
        let importer = HubPairingQRImport { url in
            if url.lastPathComponent == "large" { throw HubPairingQRFailure.tooLarge }
            return url.lastPathComponent
        }
        var accepted: [String] = []
        importer.start(directory.appendingPathComponent("large")) { accepted.append($0) }
        await importer.task?.value
        XCTAssertEqual(importer.phase, .failed(.tooLarge))
        XCTAssertTrue(accepted.isEmpty)
        importer.start(directory.appendingPathComponent("good")) { accepted.append($0) }
        await importer.task?.value
        XCTAssertEqual(importer.phase, .idle)
        XCTAssertEqual(accepted, ["good"])
    }

    func testBusyAndErrorStatesAreReadableAtEveryTextSizeAndAppearance() throws {
        let phases: [HubPairingQRImport.Phase] = [.reading] + HubPairingQRFailure.allCases.map { .failed($0) }
        // The pairing sheet's content width, plus 20 pt of padding on each side.
        let size = NSSize(width: 508, height: 220)
        for phase in phases {
            for scheme in [ColorScheme.light, .dark] {
                var heights: [CGFloat] = []
                for scale in [1.0, 1.3, 1.6] {
                    let label = "\(phase) \(scheme) \(scale)"
                    let content = HubPairingQRStatus(phase: phase)
                        .frame(width: size.width - 40, alignment: .leading)
                        .padding(20)
                        .modifier(SoftmaxTheme())
                        .environment(\.softmaxTextScale, scale)
                        .environment(\.colorScheme, scheme)
                    let measure = NSHostingView(rootView: content)
                    let height = measure.fittingSize.height
                    XCTAssertLessThanOrEqual(height, size.height, "\(label): clipped")
                    heights.append(height)

                    let host = NSHostingView(rootView: content.frame(width: size.width, height: size.height, alignment: .topLeading)
                        .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background))
                    host.sizingOptions = []
                    let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                    window.contentView = host
                    defer { window.contentView = nil; window.close() }
                    host.frame = NSRect(origin: .zero, size: size)
                    window.orderBack(nil)
                    host.layoutSubtreeIfNeeded()
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                    window.display()
                    // One pixel per point, so that Retina density cannot hide thin ink.
                    let bitmap = try XCTUnwrap(NSBitmapImageRep(
                        bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
                        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                    bitmap.size = host.bounds.size
                    host.cacheDisplay(in: host.bounds, to: bitmap)
                    let background = try luminance(bitmap, x: bitmap.pixelsWide - 4, y: bitmap.pixelsHigh - 4)
                    XCTAssertEqual(background < 0.5, scheme == .dark, label)
                    // Past the spinner of the busy state, so that only text counts.
                    var readable = 0
                    for y in 0..<bitmap.pixelsHigh {
                        for x in 48..<bitmap.pixelsWide {
                            let pixel = try luminance(bitmap, x: x, y: y)
                            if (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05) >= 4.5 { readable += 1 }
                        }
                    }
                    XCTAssertGreaterThan(readable, 40, label)
                }
                XCTAssertGreaterThan(heights[2], heights[0], "\(phase): must follow Text size")
            }
        }
    }

    private func assertFailure(_ expected: HubPairingQRFailure, _ url: URL,
                               file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try HubPairingQRDecoder.decode(url), file: file, line: line) {
            XCTAssertEqual($0 as? HubPairingQRFailure, expected, file: file, line: line)
        }
    }

    private func makeDirectory() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        addTeardownBlock { [directory] in try? FileManager.default.removeItem(at: directory) }
    }

    private func write(_ name: String, _ data: Data) throws -> URL {
        try makeDirectory()
        let url = directory.appendingPathComponent(name)
        try data.write(to: url)
        return url
    }

    /// A white grayscale image.
    private func png(width: Int, height: Int) throws -> Data {
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: 0, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return try encode(try XCTUnwrap(context.makeImage()))
    }

    private func encode(_ image: CGImage) throws -> Data {
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    /// Codes side by side on white, each with its quiet zone.
    private func qrFile(_ messages: [String]) throws -> URL {
        var canvas = CIImage.empty()
        var x: CGFloat = 40
        var height: CGFloat = 0
        for message in messages {
            let filter = try XCTUnwrap(CIFilter(name: "CIQRCodeGenerator"))
            filter.setValue(Data(message.utf8), forKey: "inputMessage")
            let code = try XCTUnwrap(filter.outputImage).transformed(by: CGAffineTransform(scaleX: 8, y: 8))
            canvas = code.transformed(by: CGAffineTransform(translationX: x, y: 40)).composited(over: canvas)
            x += code.extent.width + 80
            height = max(height, code.extent.height + 80)
        }
        let bounds = CGRect(x: 0, y: 0, width: x - 40, height: height)
        let page = canvas.composited(over: CIImage(color: .white).cropped(to: bounds))
        let image = try XCTUnwrap(CIContext().createCGImage(page, from: bounds))
        return try write("\(UUID().uuidString).png", try encode(image))
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}

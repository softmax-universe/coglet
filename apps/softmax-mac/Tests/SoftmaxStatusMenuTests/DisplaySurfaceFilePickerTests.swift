import AppKit
import PDFKit
import UniformTypeIdentifiers
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
final class DisplaySurfaceFilePickerTests: XCTestCase {
    func testPickerAllowsOnePDFAlongsideExistingFormatsOnly() {
        let panel = DisplaySurfacesSettings.filePanel()
        XCTAssertTrue(panel.canChooseFiles)
        XCTAssertFalse(panel.canChooseDirectories)
        XCTAssertFalse(panel.allowsMultipleSelection)
        XCTAssertFalse(panel.allowsOtherFileTypes)
        XCTAssertEqual(Set(panel.allowedContentTypes), Set([UTType.image, .movie, .audio, .html, .pdf]))
        for ext in ["pdf", "png", "mov", "mp3", "html"] {
            let type = UTType(filenameExtension: ext)!
            XCTAssertTrue(panel.allowedContentTypes.contains { type.conforms(to: $0) }, ext)
        }
        for type in [UTType.executable, .zip, .plainText, .directory] {
            XCTAssertFalse(panel.allowedContentTypes.contains { type.conforms(to: $0) }, type.identifier)
        }
    }

    func testConfirmedPDFSelectionUsesNativePreparedPDFWithoutGrantingSiblingAccess() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("chosen.pdf")
        let sibling = folder.appendingPathComponent("not-chosen.pdf")
        let document = PDFDocument()
        let page = PDFPage()
        page.setBounds(CGRect(x: 0, y: 0, width: 400, height: 500), for: .mediaBox)
        document.insert(page, at: 0)
        XCTAssertTrue(document.write(to: url))
        XCTAssertTrue(document.write(to: sibling))
        let host = AppKitDisplaySurfaceHost()
        let manager = DisplaySurfaceManager(host: host, policy: .init(allowedFolders: []))
        host.policyProvider = { manager.policy }
        defer { manager.closeAll() }
        do {
            _ = try await manager.openAsync(urlString: url.absoluteString)
            XCTFail("Unselected file admitted")
        } catch { XCTAssertEqual(error as? DisplaySurfaceError, .rejected(.fileOutsideAllowedFolders)) }

        let id = try await DisplaySurfacesSettings.openChosenFile(url, manager: manager)
        XCTAssertEqual(manager.list().first?.content, .pdf(url))
        let window = try XCTUnwrap(manager.windows[id] as? AppKitDisplaySurfaceWindow)
        let session = try XCTUnwrap(window.pdfSession)
        XCTAssertEqual(session.document?.pageCount, 1)
        XCTAssertNotNil(session.snapshot())
        XCTAssertNotNil(window.window)

        for rejected in [sibling.absoluteString, "javascript:alert(1)", "http://example.com/file.pdf"] {
            do {
                _ = try await manager.openAsync(urlString: rejected)
                XCTFail("Disallowed URL admitted: \(rejected)")
            } catch { XCTAssertNotNil(error as? DisplaySurfaceError) }
        }
        let malformed = folder.appendingPathComponent("malformed.pdf")
        try Data("not a PDF".utf8).write(to: malformed)
        do {
            _ = try await DisplaySurfacesSettings.openChosenFile(malformed, manager: manager)
            XCTFail("Invalid PDF admitted")
        } catch { XCTAssertEqual(error as? DisplaySurfaceError, .invalidPDF) }
        manager.setEnabled(false)
        do {
            _ = try await DisplaySurfacesSettings.openChosenFile(url, manager: manager)
            XCTFail("Disabled plugin admitted selection")
        } catch { XCTAssertEqual(error as? DisplaySurfaceError, .pluginDisabled) }
        XCTAssertTrue(manager.list().isEmpty)
    }

    func testURLPromptGuidanceFitsAndHasOneXContrast() throws {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let prompt = DisplaySurfacesSettings.urlPrompt()
            let window = prompt.alert.window
            window.appearance = NSAppearance(named: appearance)
            prompt.alert.layout()
            let content = try XCTUnwrap(window.contentView)
            defer { window.close() }
            func fields(_ view: NSView) -> [NSTextField] {
                (view as? NSTextField).map { [$0] } ?? view.subviews.flatMap { fields($0) }
            }
            let guidance = try XCTUnwrap(fields(content).first { $0.stringValue == prompt.alert.informativeText })
            XCTAssertTrue(guidance.stringValue.contains("local PDFs"))
            XCTAssertTrue(guidance.stringValue.contains("localhost"))
            let frame = guidance.convert(guidance.bounds, to: content)
            XCTAssertTrue(content.bounds.contains(frame))
            XCTAssertFalse(frame.intersects(prompt.field.convert(prompt.field.bounds, to: content)))
            let font = try XCTUnwrap(guidance.font)
            let needed = (guidance.stringValue as NSString).boundingRect(
                with: NSSize(width: guidance.bounds.width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
            XCTAssertGreaterThanOrEqual(guidance.bounds.height + 1, needed)
            window.orderBack(nil)
            content.layoutSubtreeIfNeeded()
            window.display()
            let bitmap = try XCTUnwrap(NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: Int(guidance.bounds.width), pixelsHigh: Int(guidance.bounds.height),
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
            bitmap.size = guidance.bounds.size
            guidance.cacheDisplay(in: guidance.bounds, to: bitmap)
            func luminance(_ color: NSColor) throws -> Double {
                let rgb = try XCTUnwrap(color.usingColorSpace(.sRGB))
                func linear(_ v: CGFloat) -> Double {
                    v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
                }
                return 0.2126 * linear(rgb.redComponent) + 0.7152 * linear(rgb.greenComponent)
                    + 0.0722 * linear(rgb.blueComponent)
            }
            var resolvedBackground: NSColor?
            window.effectiveAppearance.performAsCurrentDrawingAppearance {
                resolvedBackground = NSColor.windowBackgroundColor.usingColorSpace(.sRGB)
            }
            let backgroundColor = try XCTUnwrap(resolvedBackground)
            let background = try luminance(backgroundColor)
            var best = 1.0
            for y in 0..<bitmap.pixelsHigh {
                for x in 0..<bitmap.pixelsWide {
                    let pixel = try XCTUnwrap(bitmap.colorAt(x: x, y: y))
                    let ink = try luminance(pixel.blended(withFraction: 1 - pixel.alphaComponent,
                                                        of: .windowBackgroundColor) ?? pixel)
                    best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
                }
            }
            XCTAssertGreaterThanOrEqual(best, 4.5, appearance.rawValue)
        }
    }
}

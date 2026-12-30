import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class ImageEditorTests: XCTestCase {
    private func fixture() throws -> CGImage {
        let context = try XCTUnwrap(CGContext(data: nil, width: 100, height: 80, bitsPerComponent: 8,
            bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(NSColor.white.cgColor); context.fill(CGRect(x: 0, y: 0, width: 100, height: 80))
        return try XCTUnwrap(context.makeImage())
    }
    private func settled(_ session: ImageEditorSession) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while session.busy && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertFalse(session.busy)
    }
    func testFlattenedExportHasOnlyCropPixelsAndUndoRestoresRecipe() async throws {
        let original = try fixture()
        let session = ImageEditorSession(original: original)
        let recipe = DisplayImageEdit(crop: .init(x: 0.25, y: 0.25, width: 0.5, height: 0.5), outputWidth: 200,
            annotations: [.init(kind: .box, rect: .full)])
        session.replace(recipe)
        try await settled(session)
        XCTAssertTrue(session.canExport)
        let png = try XCTUnwrap(ImageEditorRenderer.png(XCTUnwrap(session.preview)))
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: png))
        XCTAssertEqual(bitmap.pixelsWide, 200); XCTAssertEqual(bitmap.pixelsHigh, 160)
        XCTAssertEqual(original.width, 100)
        session.undo(); XCTAssertEqual(session.recipe, .init())
        session.release(); session.release()
        XCTAssertNil(session.original); XCTAssertNil(session.preview)
    }
    func testSubnormalCropsFailBeforeAppKitAllocation() throws {
        let image = try fixture()
        for dimensions in [(1e-320, 1e-320), (Double.leastNonzeroMagnitude, 0.5), (0.5, 1e-320)] {
            for outputWidth in [nil, 4096] as [Int?] {
                let recipe = DisplayImageEdit(crop: .init(x: 0, y: 0,
                    width: dimensions.0, height: dimensions.1), outputWidth: outputWidth)
                // These are valid normalized rectangles, but cannot produce a
                // finite rendering scale or the final rounded-pixel transform.
                XCTAssertNoThrow(try recipe.validate())
                XCTAssertThrowsError(try ImageEditorRenderer.render(image, recipe: recipe)) { error in
                    guard case DisplaySurfaceError.invalidImageEdit = error else {
                        return XCTFail("Expected invalidImageEdit, got \(error)")
                    }
                }
            }
        }
    }
    func testAllAnnotationKindsRenderAndOutputIsBounded() throws {
        let image = try fixture()
        for kind in DisplayImageEdit.Annotation.Kind.allCases {
            let result = try ImageEditorRenderer.render(image, recipe: .init(outputWidth: 640,
                annotations: [.init(kind: kind, rect: .init(x: 0.1, y: 0.1, width: 0.5, height: 0.5), text: "Label")]))
            XCTAssertNotNil(ImageEditorRenderer.png(result))
        }
    }
    func testNativeEditorFitsMinimumWindowForEveryTextScaleAndAppearance() throws {
        let image = try fixture()
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            for scale in [1.0, 1.3, 1.6] {
                let session = ImageEditorSession(original: image)
                let host = NSHostingView(rootView: ImageEditorView(url: URL(string: "https://example.com/image.png")!,
                    policy: .standard(), session: session).environment(\.softmaxTextScale, scale))
                host.appearance = NSAppearance(named: appearance)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                    styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false; window.contentView = host
                host.layoutSubtreeIfNeeded()
                XCTAssertLessThanOrEqual(host.fittingSize.width, 320.5)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 240.5)
                XCTAssertGreaterThan(host.bounds.height, 0)
                XCTAssertLessThanOrEqual(host.bounds.width, 320.5, "Editor must not widen the actual viewport")
                // Resizing an already-mounted editor must not retain the tools
                // row's wide ideal size when returning to the minimum window.
                window.setContentSize(NSSize(width: 800, height: 600))
                host.layoutSubtreeIfNeeded()
                window.setContentSize(NSSize(width: 320, height: 240))
                host.layoutSubtreeIfNeeded()
                XCTAssertLessThanOrEqual(host.fittingSize.width, 320.5)
                XCTAssertLessThanOrEqual(host.bounds.width, 320.5)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 240.5)
                window.contentView = nil; window.close(); session.release()
            }
        }
    }
    func testEditorWindowRetiresUpdatesOnClose() throws {
        let surface = AppKitDisplaySurfaceWindow(id: UUID(),
            content: .imageEditor(URL(string: "https://example.com/image.png")!, .init()),
            title: "Editor", policy: .standard(), after: nil, onClosed: { _ in })
        XCTAssertTrue(surface.updateImageEdit(.init(outputWidth: 640)))
        let window = try XCTUnwrap(surface.window)
        surface.close()
        XCTAssertNil(window.contentView)
        XCTAssertFalse(surface.updateImageEdit(.init()))
    }
}

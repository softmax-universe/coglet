import AppKit
import QuartzCore
import XCTest
@testable import SoftmaxOverlay

final class OverlayLabelLayoutTests: XCTestCase {
    @MainActor
    func testPointerAndHighlightLabelsStayInsidePills() throws {
        let display = OverlayDisplayDescriptor(
            displayID: 1,
            frame: CGRect(x: 0, y: 0, width: 1440, height: 900),
            scaleMilli: 2_000
        )
        let labels = [
            "Save",
            "Save the current document",
            String(repeating: "A very long label ", count: 30),
            "保存現在編集中書類設定確認"
        ]
        for reduceMotion in [false, true] {
            let stage = OverlayPointerStage(reduceMotionProvider: { reduceMotion })
            let canvas = OverlayCanvasView(frame: display.frame)
            for label in labels {
                // Reuse the pointer ID to also exercise replacement of its badge.
                stage.showPointer(
                    id: "pointer", display: display,
                    point: try OverlayMilliPoint(xMilli: 5_000, yMilli: 5_000),
                    label: label, durationMS: 1_000, on: canvas
                )
                stage.showHighlight(
                    id: "highlight", display: display,
                    rect: try OverlayMilliRect(x: 1_000, y: 1_000, w: 3_000, h: 2_000),
                    style: .box, tone: .ink, label: label, anchorWindow: nil, on: canvas
                )
                let containers = try XCTUnwrap(canvas.layer?.sublayers)
                XCTAssertEqual(containers.count, 2)
                for (index, container) in containers.enumerated() {
                    let pill = try XCTUnwrap(container.sublayers?.first {
                        $0.sublayers?.contains { $0 is CATextLayer } == true
                    })
                    let textLayer = try XCTUnwrap(pill.sublayers?.first as? CATextLayer)
                    let renderedText = try XCTUnwrap(textLayer.string as? NSAttributedString)
                    XCTAssertEqual(renderedText.string, label)
                    XCTAssertTrue(pill.bounds.contains(textLayer.frame), label)
                    XCTAssertEqual(textLayer.frame.minX, 8)
                    XCTAssertEqual(pill.bounds.maxX - textLayer.frame.maxX, 8)
                    XCTAssertEqual(textLayer.truncationMode, .end)
                    XCTAssertFalse(textLayer.isWrapped)

                    let minimum: CGFloat = index == 0 ? 56 : 60
                    let maximum: CGFloat = index == 0 ? 240 : 280
                    let measured = renderedText.size()
                    XCTAssertEqual(pill.bounds.width, min(maximum, max(minimum, ceil(measured.width) + 16)))
                    XCTAssertGreaterThanOrEqual(textLayer.bounds.height, ceil(measured.height))
                    if label == "Save" {
                        // A full text run fits: end truncation must not elide this label.
                        XCTAssertGreaterThanOrEqual(textLayer.bounds.width, ceil(measured.width))
                        XCTAssertEqual(pill.bounds.width, minimum)
                    }
                    if label.count > 100 {
                        XCTAssertEqual(pill.bounds.width, maximum)
                        XCTAssertLessThan(textLayer.bounds.width, measured.width)
                    }
                }
            }
            stage.clearAll()
        }
    }
}

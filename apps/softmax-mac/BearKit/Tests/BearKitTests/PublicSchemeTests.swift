import XCTest
import BearKit

/// Use the same public module boundary as the app's palette swatches.
/// A testable import would hide accidental internal access here.
final class PublicSchemeTests: XCTestCase {
    func testSwatchColorsArePublicAndOriginalKeepsModelPalette() throws {
        let schemes = try BearSchemes(url: BearKitResources.folder.appendingPathComponent("schemes.json"))
        XCTAssertNil(try XCTUnwrap(schemes["original"]).colors)
        let panda = try XCTUnwrap(schemes["panda"])
        let colors = try XCTUnwrap(panda.colors)
        XCTAssertNotNil(colors["main"])
        XCTAssertNotNil(colors["light"])
        XCTAssertNotNil(colors["outfit"])
        XCTAssertTrue(colors.values.allSatisfy { $0.hasPrefix("#") && $0.count == 7 })
        XCTAssertNil(schemes["unknown"])
    }
}

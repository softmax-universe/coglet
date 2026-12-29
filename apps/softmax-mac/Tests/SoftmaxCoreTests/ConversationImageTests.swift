import Foundation
import XCTest
@testable import SoftmaxCore

final class ConversationImageTests: XCTestCase {
    func testExactLimitAndWireShape() throws {
        let header: [UInt8] = [137, 80, 78, 71, 13, 10, 26, 10]
        let bytes = Data(header + Array(repeating: 0, count: 122_880 - header.count))
        let image = try ConversationImage(type: "image/png", bytes: bytes)
        XCTAssertEqual(image.data.count, ConversationImage.maximumBase64Bytes)
        XCTAssertFalse(image.debugDescription.contains(image.data))
        let wire = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(image)) as? [String: String])
        XCTAssertEqual(Set(wire.keys), ["type", "data"])
        XCTAssertEqual(wire, image.wire)
        XCTAssertThrowsError(try ConversationImage(type: "image/png", bytes: bytes + Data([0])))
    }
    func testSupportedTypesAndMismatches() throws {
        for (type, bytes) in [
            ("image/png", Data([137, 80, 78, 71, 13, 10, 26, 10])),
            ("image/jpeg", Data([255, 216, 255])),
            ("image/gif", Data("GIF89a".utf8)),
            ("image/webp", Data("RIFF1234WEBP".utf8))
        ] {
            XCTAssertNoThrow(try ConversationImage(type: type, bytes: bytes))
            XCTAssertThrowsError(try ConversationImage(type: type, bytes: Data("not an image".utf8)))
        }
        XCTAssertThrowsError(try ConversationImage(type: "image/svg+xml", bytes: Data("<svg/>".utf8)))
        XCTAssertThrowsError(try ConversationImage(type: "image/png", bytes: Data()))
    }
}

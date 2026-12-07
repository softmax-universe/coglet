import XCTest
import Foundation
import CogletSurface
import CogletTypes
@testable import MCPHostCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Size-bound regression for the explicitly selected SDK acceptance artifact.
/// These are metadata-reader units, not Wasm/native-helper qualification.
final class AcceptanceInstalledContextTests: XCTestCase {
    private let own = "coglet:" + String(repeating: "a", count: 64)
    private let speech = "surface:" + String(repeating: "b", count: 64)
    private let mcp = "surface:" + String(repeating: "c", count: 64)
    private func put(_ value: Any, name: String, root: URL) throws {
        let url = root.appendingPathComponent(name)
        try JSONSerialization.data(withJSONObject: value).write(to: url)
        XCTAssertEqual(chmod(url.path, 0o600), 0)
    }
    private func install(marker: Bool, padding: Int, foreign: Bool = false) throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("acceptance-installed-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        try put(["surface": speech, "permitted_coglets": [own]], name: "binding.json", root: root)
        try put(["surface": mcp, "permitted_coglets": [own]], name: "mcp-binding.json", root: root)
        try put(["surface": "surface:" + String(repeating: "d", count: 64), "permitted_coglets": [own]], name: "router_binding.json", root: root)
        var files: [String: String] = ["/code/bin/step.wasm": String(repeating: "a", count: padding)]
        if marker {
            let plan: [String: Any] = ["profile": "adr0049-attended-v1", "coglet": own,
                "surface": foreign ? mcp : speech]
            files["/code/acceptance/config.json"] = try JSONSerialization.data(withJSONObject: plan).map { String(format: "%02x", $0) }.joined()
        }
        try put(["setup": ["contract_profile": "surface-0.2", "manifest": ["id": own], "initial_files": files]], name: "runtime.json", root: root)
        let ledger = try FileSurfaceLedger(directory: root.appendingPathComponent("mcp-surface"), newIdentity: true)
        try ledger.save(try CBORCodec.encodeProfile(.record([
            ("identity", .text(mcp)), ("contract_profile", .text("surface-0.2")),
            ("catalog_pin", .text(String(repeating: "e", count: 64))), ("epoch", .unsigned(0)),
            ("work_epoch", .unsigned(0)), ("sequence", .unsigned(0)),
            ("killed", .boolean(false)), ("running", .boolean(false)), ("records", .map([]))
        ])))
        return root
    }
    func testLargerAcceptancePublicationNeedsExactBoundProfileAndSource() throws {
        for variant in 0..<4 {
            let root = try install(marker: variant != 0, padding: variant == 3 ? 4_194_304 : 1_100_000, foreign: variant == 2)
            defer { try? FileManager.default.removeItem(at: root) }
            if variant == 1 {
                let context = try MCPInstalledContext.load(runtimeDirectory: root)
                XCTAssertEqual(context.coglet, own); XCTAssertEqual(context.surface, mcp)
            } else {
                XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
            }
        }
    }
}

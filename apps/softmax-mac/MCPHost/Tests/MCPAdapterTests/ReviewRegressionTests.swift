import Foundation
import XCTest
@testable import MCPHostCore

final class MCPBundleResourcesTests: MCPHostTestCase {
    func testOnlyContentsHelpersImageUsesAdjacentResources() throws {
        let url = URL(fileURLWithPath: "/Applications/Softmax.app/Contents/Helpers/SoftmaxMCPHost")
        XCTAssertEqual(try MCPBundleResources.directory(executable: url).path, "/Applications/Softmax.app/Contents/Resources")
        for bad in ["/Applications/Softmax.app/SoftmaxMCPHost", "/bin/SoftmaxMCPHost",
                    "/Applications/Softmax.app/Contents/MacOS/SoftmaxMCPHost",
                    "/Applications/Softmax.app/Contents/Helpers/impostor",
                    "/tmp/not-an-app/Contents/Helpers/SoftmaxMCPHost"] {
            XCTAssertThrowsError(try MCPBundleResources.directory(executable: URL(fileURLWithPath: bad)))
        }
    }

    func testSymlinkCannotMasqueradeAsBundledExecutable() throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let helper = root.appendingPathComponent("Softmax.app/Contents/Helpers/SoftmaxMCPHost")
        try FileManager.default.createDirectory(at: helper.deletingLastPathComponent(), withIntermediateDirectories: true)
        let external = root.appendingPathComponent("outside")
        try Data().write(to: external)
        try FileManager.default.createSymbolicLink(at: helper, withDestinationURL: external)
        XCTAssertThrowsError(try MCPBundleResources.directory(executable: helper))
    }
}

final class MCPRefreshCancellationTests: MCPHostTestCase {
    final class Server: MCPServerBackend, @unchecked Sendable {
        let id = "test", kind = "local_stdio"
        let failure: any Swift.Error
        init(_ failure: any Swift.Error) { self.failure = failure }
        func accounts() -> (MCPConnectionStatus, [MCPAccount]) { (.connected, []) }
        func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] {
            XCTAssertFalse(token.isRevoked, "this regression is cancellation of an old shared process under a LIVE generation")
            throw failure
        }
        func call(tool: String, schemaSHA256: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data { Data() }
        func stop() {}
    }

    func testLiveGenerationCancellationAbandonsRefreshWithoutWipingCatalog() throws {
        for failure in [LocalStdioError.stopped as any Swift.Error, MCPFailure("cancelled")] {
            try refresh(failure, expectedTools: 1)
        }
    }
    func testRealDiscoveryFailureStillInvalidatesCatalog() throws {
        try refresh(MCPFailure("unavailable"), expectedTools: 0)
    }
    private func refresh(_ failure: any Swift.Error, expectedTools: Int) throws {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        let adapter = try MCPAdapterBackend(policy: policy, servers: [Server(failure)]) { _, _, _ in true }
        adapter.stop(owner: nil)
        let done = DispatchSemaphore(value: 0)
        adapter.refresh { done.signal() }
        XCTAssertEqual(done.wait(timeout: .now() + 5), .success)
        let page = try policy.catalog(server: "test", cursor: nil, limit: 8, accounts: [:])
        XCTAssertEqual((page["tools"] as? [Any])?.count, expectedTools)
    }
}

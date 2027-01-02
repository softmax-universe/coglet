import XCTest
@testable import Softmax

@MainActor
final class HubCogoraReportTests: XCTestCase {
    func testTheBundledHubReportsCogoraBeforeAndAfterItsPairing() async throws {
        let directory = URL(fileURLWithPath: "/tmp/hub-\(UUID().uuidString.prefix(8))")
        let executable = directory.appendingPathComponent("fake-hub")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let hub = String(repeating: "a", count: 64)
        try Data("""
            #!/bin/sh
            echo '{"cogora":"connected"}'
            echo '{"appearance":"changed"}'
            echo '{"hub":"\(hub)","direct_addresses":["127.0.0.1:4242"],"invites":{}}'
            echo '{"appearance":"changed"}'
            echo '{"cogora":"disconnected"}'
            echo '{"cogora":"connected"}'
            exec sleep 30

            """.utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        let supervisor = CogentHubSupervisor(executable: executable, root: directory.appendingPathComponent("root"))
        defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
        var told: [String] = []
        var paired = false
        supervisor.appearanceChanged = { told.append("changed") }
        supervisor.cogoraConnected = { told.append($0 ? "connected" : "disconnected") }
        supervisor.paired = { if $0 != nil { paired = true } }
        supervisor.start(device: String(repeating: "b", count: 64), face: "coglet:" + String(repeating: "c", count: 64))
        // Every start begins with a stop, which says disconnected.
        let reported = ["disconnected", "connected", "changed", "changed", "disconnected", "connected"]
        for _ in 0..<500 where told.count < reported.count { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(told, reported)
        XCTAssertTrue(paired)

        // A hub that exits reports nothing any more.
        kill(try XCTUnwrap(supervisor.pid), SIGTERM)
        for _ in 0..<500 where told.count == reported.count { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(told.dropFirst(reported.count).first, "disconnected")

        told = []
        supervisor.stop()
        XCTAssertEqual(told, ["disconnected"])
    }
}

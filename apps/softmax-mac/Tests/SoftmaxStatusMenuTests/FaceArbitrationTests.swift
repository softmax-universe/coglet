import XCTest
import SoftmaxCore
@testable import SoftmaxApp

@MainActor
final class FaceArbitrationTests: XCTestCase {
    func testLosingTheLeaseQuietsTheFaceAndWinningItBackRestoresIt() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        XCTAssertEqual(face.panel.contentView?.isHidden, false)

        model.faceHost.setElsewhere(true)
        XCTAssertEqual(face.panel.contentView?.isHidden, true)
        XCTAssertTrue(face.panel.ignoresMouseEvents)
        XCTAssertTrue(model.ptt.suppressed)
        XCTAssertFalse(model.faceHost.hubConversation.speaks())

        model.faceHost.setElsewhere(false)
        XCTAssertEqual(face.panel.contentView?.isHidden, false)
        XCTAssertFalse(model.ptt.suppressed)
        XCTAssertFalse(face.panel.ignoresMouseEvents)
    }

    func testTheBundledHubReportsTheFaceBeforeAndAfterItsPairing() async throws {
        let directory = URL(fileURLWithPath: "/tmp/hub-\(UUID().uuidString.prefix(8))")
        let executable = directory.appendingPathComponent("fake-hub")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let hub = String(repeating: "a", count: 64)
        try Data("""
            #!/bin/sh
            echo '{"face":"quiet"}'
            echo '{"hub":"\(hub)","direct_addresses":["127.0.0.1:4242"],"invites":{}}'
            echo '{"face":"local"}'
            echo '{"face":"quiet"}'
            exec sleep 30

            """.utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        let supervisor = CogentHubSupervisor(executable: executable, root: directory.appendingPathComponent("root"))
        defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
        var told: [Bool] = []
        var paired = false
        supervisor.faceElsewhere = { told.append($0) }
        supervisor.paired = { if $0 != nil { paired = true } }
        supervisor.start(device: String(repeating: "b", count: 64), face: "coglet:" + String(repeating: "c", count: 64))
        // Every start begins with a stop, which gives the face back.
        for _ in 0..<500 where told.count < 4 { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(told, [false, true, false, true])
        XCTAssertTrue(paired)

        supervisor.stop()
        XCTAssertEqual(told.last, false, "a stopped hub holds nobody quiet")
    }
}

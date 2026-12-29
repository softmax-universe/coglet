import Foundation
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class CogentConnectionTests: XCTestCase {
    func testSignedOutButtonAndImmediateRecoveryWithoutConsole() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let tool = folder.appendingPathComponent("cloudflared")
        let script = """
        #!/bin/sh
        if [ "$2" = token ]; then
            [ -f '\(folder.path)/signed-in' ] || exit 1
            echo aa.bb.cc
        else
            touch '\(folder.path)/clicked'
            while [ ! -f '\(folder.path)/signed-in' ]; do sleep 0.1; done
        fi
        """
        try Data(script.utf8).write(to: tool)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        let reader = ConsoleCohortReader(toolPath: tool.path, signInIsMissing: { true }, listCoglets: { _ in ([], false) })
        let connection = CogentConnection(reader: reader)
        defer { connection.configure(enabled: false) }
        var recoveries = 0
        connection.recovered = { recoveries += 1 }
        connection.configure(enabled: true)
        try await until { connection.offersSignIn }
        XCTAssertTrue(connection.notice?.contains("signed out") == true)
        connection.signIn()
        try await until { FileManager.default.fileExists(atPath: folder.appendingPathComponent("clicked").path) }
        XCTAssertFalse(connection.offersSignIn)
        XCTAssertTrue(connection.notice?.contains("browser") == true)
        try Data().write(to: folder.appendingPathComponent("signed-in"))
        try await until { connection.state == .loaded }
        XCTAssertNil(connection.notice)
        XCTAssertEqual(recoveries, 1)
        connection.configure(enabled: false)
        XCTAssertFalse(connection.offersSignIn)
        XCTAssertNil(connection.notice)
    }

    private func until(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(15)
        while !condition() {
            if ContinuousClock.now > deadline { XCTFail("Connection did not change in time"); return }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}

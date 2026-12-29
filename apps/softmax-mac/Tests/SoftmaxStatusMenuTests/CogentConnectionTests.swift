import AppKit
import CogletTypes
import SoftmaxAppSurface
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
        connection.configure(enabled: true)
        try await until { connection.offersSignIn }
        XCTAssertTrue(connection.notice?.contains("signed out") == true)
        let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "connectedapps" }
        let row = CogentSharingRow(connection: connection, availability: .ready, registry: registry,
            failure: { XCTFail("Registration failed: \($0)") }, changed: {})
        let host = NSHostingView(rootView: row.padding(20).modifier(SoftmaxTheme()).frame(width: 420))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 500),
            styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        try await until { registry.registrationInventory().contains { $0.id == "settings.connections.cogent_sign_in" } }
        host.layoutSubtreeIfNeeded()
        XCTAssertLessThanOrEqual(host.fittingSize.width, 421)
        XCTAssertLessThan(host.fittingSize.height, 500)
        let press: CBORValue = .map([.init("control", .text("settings.connections.cogent_sign_in")),
            .init("verb", .text("press")), .init("window", .text("settings"))])
        XCTAssertThrowsError(try registry.perform(registry.prepare(press, sensitive: true), authorized: { true })) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
        }
        connection.signIn()
        try await until { FileManager.default.fileExists(atPath: folder.appendingPathComponent("clicked").path) }
        XCTAssertFalse(connection.offersSignIn)
        XCTAssertTrue(connection.notice?.contains("browser") == true)
        try Data().write(to: folder.appendingPathComponent("signed-in"))
        try await until { connection.state == .loaded }
        XCTAssertNil(connection.notice)
        connection.configure(enabled: false)
        XCTAssertFalse(connection.offersSignIn)
        XCTAssertNil(connection.notice)
    }

    func testNoticeThemeContrastAtOneX() throws {
        for dark in [false, true] {
            let ink = dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink
            let background = dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background
            let renderer = ImageRenderer(content: HStack(spacing: 0) {
                Rectangle().fill(ink).frame(width: 1, height: 1)
                Rectangle().fill(background).frame(width: 1, height: 1)
            })
            renderer.scale = 1
            let bitmap = NSBitmapImageRep(cgImage: try XCTUnwrap(renderer.cgImage))
            func luminance(_ x: Int) throws -> Double {
                let color = try XCTUnwrap(bitmap.colorAt(x: x, y: 0)?.usingColorSpace(.sRGB))
                let c = [color.redComponent, color.greenComponent, color.blueComponent].map {
                    $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4)
                }
                return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
            }
            let (a, b) = try (luminance(0), luminance(1))
            XCTAssertGreaterThanOrEqual((max(a, b) + 0.05) / (min(a, b) + 0.05), 4.5)
        }
    }

    private func until(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(15)
        while !condition() {
            if ContinuousClock.now > deadline { XCTFail("Connection did not change in time"); return }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}

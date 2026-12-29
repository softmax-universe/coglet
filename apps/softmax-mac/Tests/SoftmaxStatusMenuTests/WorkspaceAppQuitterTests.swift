import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

/// Drives the real controller against throwaway apps built here, so no other app is ever asked to quit.
@MainActor final class WorkspaceAppQuitterTests: XCTestCase {
    func testCooperativeAppQuits() async throws {
        let probe = try await launchProbe(holds: false)
        defer { probe.remove() }
        let result = try await AppQuitCore(controller: WorkspaceAppQuitter()).quit(["name": probe.name])
        XCTAssertEqual(result["quit"] as? String, probe.name, "\(result)")
        XCTAssertTrue(FileManager.default.fileExists(atPath: probe.asked.path), "The app was asked, not killed")
    }

    func testAppHoldingTheRequestIsStillRunningAndNotForced() async throws {
        let probe = try await launchProbe(holds: true)
        defer { probe.remove() }
        let quitter = WorkspaceAppQuitter()
        let result = try await AppQuitCore(controller: quitter).quit(["name": probe.name])
        XCTAssertEqual(result["error"] as? String, "StillRunning", "\(result)")
        XCTAssertTrue(FileManager.default.fileExists(atPath: probe.asked.path), "The request reached the app")
        XCTAssertTrue(quitter.isRunning(probe.target), "A pending answer is never escalated")
    }

    private struct Probe {
        let name: String
        let directory: URL
        let asked: URL
        let target: QuitApp
        /// Test cleanup only: the holding probe never exits by itself.
        func remove() {
            if let app = NSRunningApplication(processIdentifier: target.pid),
               app.bundleIdentifier == target.app.bundleID { _ = app.forceTerminate() }
            try? FileManager.default.removeItem(at: directory)
        }
    }

    /// `.terminateLater` with no reply is what AppKit does while a save sheet waits for the person.
    private static let source = """
    import AppKit
    final class Delegate: NSObject, NSApplicationDelegate {
        func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
            let marker = Bundle.main.object(forInfoDictionaryKey: "QuitProbeMarker") as! String
            FileManager.default.createFile(atPath: marker, contents: nil)
            return Bundle.main.object(forInfoDictionaryKey: "QuitProbeHolds") as! Bool ? .terminateLater : .terminateNow
        }
    }
    let delegate = Delegate()
    NSApplication.shared.delegate = delegate
    NSApplication.shared.setActivationPolicy(.regular)
    NSApplication.shared.run()
    """

    private static var compiled: URL?

    /// One compile serves both probes; each bundle's Info.plist picks the behavior.
    private static func binary() throws -> URL {
        if let compiled { return compiled }
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("QuitProbeBuild-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let main = directory.appendingPathComponent("main.swift"), output = directory.appendingPathComponent("probe")
        try source.write(to: main, atomically: true, encoding: .utf8)
        let compiler = Process()
        compiler.executableURL = URL(fileURLWithPath: "/usr/bin/xcrun")
        compiler.arguments = ["--sdk", "macosx", "swiftc", main.path, "-o", output.path]
        // XCTest injects DYLD variables into this process that the compiler must not inherit.
        compiler.environment = ProcessInfo.processInfo.environment.filter {
            ["PATH", "HOME", "TMPDIR", "DEVELOPER_DIR"].contains($0.key)
        }
        try compiler.run()
        compiler.waitUntilExit()
        guard compiler.terminationStatus == 0 else { throw ProbeDidNotCompile() }
        compiled = output
        return output
    }

    private func launchProbe(holds: Bool) async throws -> Probe {
        let id = UUID().uuidString.prefix(8).lowercased()
        let name = "QuitProbe\(id)", bundleID = "com.softmax.test.quit-probe.\(id)"
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        let bundle = directory.appendingPathComponent("\(name).app")
        let macOS = bundle.appendingPathComponent("Contents/MacOS")
        try FileManager.default.createDirectory(at: macOS, withIntermediateDirectories: true)
        let asked = directory.appendingPathComponent("asked")
        try FileManager.default.copyItem(at: try Self.binary(), to: macOS.appendingPathComponent(name))
        let info: [String: Any] = ["CFBundleIdentifier": bundleID, "CFBundleName": name,
            "CFBundleExecutable": name, "CFBundlePackageType": "APPL",
            "QuitProbeMarker": asked.path, "QuitProbeHolds": holds]
        try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            .write(to: bundle.appendingPathComponent("Contents/Info.plist"))

        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = false
        _ = try await NSWorkspace.shared.openApplication(at: bundle, configuration: configuration)
        let quitter = WorkspaceAppQuitter()
        for _ in 0..<200 {
            if let target = quitter.runningApps().first(where: { $0.app.bundleID == bundleID && $0.regular }),
               NSRunningApplication(processIdentifier: target.pid)?.isFinishedLaunching == true {
                return Probe(name: name, directory: directory, asked: asked, target: target)
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ProbeDidNotLaunch(name: name)
    }

    private struct ProbeDidNotCompile: Error {}
    private struct ProbeDidNotLaunch: Error { let name: String }
}

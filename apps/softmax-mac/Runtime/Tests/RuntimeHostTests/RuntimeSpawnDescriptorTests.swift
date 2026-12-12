import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime

final class RuntimeSpawnDescriptorTests: XCTestCase {
    func testInstalledBrowserLaunchDefaultsLocalAndRequiresExplicitReceiver() {
        let original = URL(fileURLWithPath: "/private/original.json")
        let receiver = URL(fileURLWithPath: "/private/receiver.json")
        let local = RuntimeBrowserLaunch(original: original, receiver: nil)
        XCTAssertEqual(local.helper, "coglet-browser-host")
        XCTAssertEqual(local.arguments, ["--config", original.path])
        let remote = RuntimeBrowserLaunch(original: original, receiver: receiver)
        XCTAssertEqual(remote.helper, "coglet-router-receiver")
        XCTAssertEqual(remote.arguments, ["--remote-receiver", receiver.path, original.path])
    }

    func testInstalledBrowserReceiverStatusThenClock() throws {
        var pending = true
        let status = Data(#"{"device":"receiver","hub":"router"}"#.utf8)
        XCTAssertNil(try RuntimeInstalledBrowserClock.startupClock(status, receiverPending: &pending))
        XCTAssertThrowsError(try RuntimeInstalledBrowserClock.startupClock(status, receiverPending: &pending))
        let clock = Data(#"{"stage":"clock","origin":"face","executor":"browser","speech_source":"speech","browser_source":"adapter","anchor":"a","instance":"b","runtime_us":42,"continuous_us":43}"#.utf8)
        XCTAssertEqual(try RuntimeInstalledBrowserClock.startupClock(clock, receiverPending: &pending)?.runtime_us, 42)
        pending = true
        XCTAssertEqual(try RuntimeInstalledBrowserClock.startupClock(clock, receiverPending: &pending)?.continuous_us, 43)
    }

    func testRetainedIdentityRejectsDifferentSignedExecutable() {
        XCTAssertThrowsError(try RuntimeRetainedIdentity(URL(fileURLWithPath: "/bin/cat")))
    }

    func testCloseOnExecLockAtLowDescriptorsSurvivesSpawn() throws {
        let fixtureVariable = "COGLET_TEST_LOW_SPAWN_DESCRIPTOR_ROOT"
        if let path = ProcessInfo.processInfo.environment[fixtureVariable] {
            try checkLowDescriptors(root: URL(fileURLWithPath: path))
            return
        }

        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-spawn-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        let lock = root.appendingPathComponent("host.lock")
        XCTAssertTrue(FileManager.default.createFile(atPath: lock.path, contents: nil, attributes: [.posixPermissions: 0o600]))

        // Reserve the low descriptors before loading XCTest in the re-exec.
        // The original runner's descriptors are untouched.
        let fixture = Process()
        fixture.executableURL = URL(fileURLWithPath: "/bin/sh")
        fixture.arguments = [
            "-c", "exec 3<>\"$1\"; exec 0<&3; shift; exec \"$@\"", "spawn-descriptor-fixture",
            lock.path, CommandLine.arguments[0],
            "-XCTest", "RuntimeHostTests.RuntimeSpawnDescriptorTests/testCloseOnExecLockAtLowDescriptorsSurvivesSpawn",
            Bundle(for: Self.self).bundlePath,
        ]
        var environment = ProcessInfo.processInfo.environment
        environment[fixtureVariable] = root.path
        fixture.environment = environment
        try fixture.run()
        fixture.waitUntilExit()
        XCTAssertEqual(fixture.terminationStatus, 0)
        XCTAssertEqual(try String(contentsOf: lock, encoding: .utf8), "3\n0\n")
    }

    private func checkLowDescriptors(root: URL) throws {
        let lockURL = root.appendingPathComponent("host.lock")
        var expected = stat()
        XCTAssertEqual(stat(lockURL.path, &expected), 0)

        for fd in [Int32(3), STDIN_FILENO] {
            var actual = stat()
            guard fstat(fd, &actual) == 0, actual.st_dev == expected.st_dev, actual.st_ino == expected.st_ino else {
                XCTFail("Fixture did not inherit host.lock at fd \(fd)")
                return
            }
            XCTAssertEqual(fcntl(fd, F_SETFD, FD_CLOEXEC), 0)
            XCTAssertEqual(flock(fd, LOCK_EX | LOCK_NB), 0)
            let control = try RuntimeControlPair()
            let browser = try RuntimeControlPair()
            let surface = try RuntimeControlPair()
            let administrator = try RuntimeControlPair()
            let identity = Pipe()
            try identity.fileHandleForWriting.write(contentsOf: Data("identity\n".utf8))
            try identity.fileHandleForWriting.close()
            let bootstrap = try RuntimeControlPair()
            let record = Array("provider\n".utf8)
            XCTAssertEqual(record.withUnsafeBytes { Darwin.write(bootstrap.parent, $0.baseAddress, $0.count) }, record.count)
            let exited = DispatchSemaphore(value: 0)
            let child = try RuntimeHelperProcess.spawn(
                executable: URL(fileURLWithPath: "/bin/sh"),
                arguments: ["-c", "printf '%s\\n' \"$1\" >&3 && printf C >&4 && printf B >&5 && printf S >&6 && printf A >&7 && read -r key && read -r provider <&8 && test \"$key\" = identity && test \"$provider\" = provider", "descriptor-probe", String(fd)],
                root: root, log: root.appendingPathComponent("probe.log"), lockFD: fd,
                stdinFD: identity.fileHandleForReading.fileDescriptor,
                control: control, browserControl: browser, browserSurface: surface,
                browserAdministrator: administrator, browserBootstrapFD: bootstrap.child, onExit: { _ in exited.signal() }
            )
            defer { child.terminate(grace: 0) }
            guard exited.wait(timeout: .now() + 5) == .success else {
                XCTFail("Descriptor probe timed out")
                return
            }
            var status: Int32 = 0
            XCTAssertEqual(waitpid(child.pid, &status, 0), child.pid)
            XCTAssertEqual(status, 0)
            var byte: UInt8 = 0
            XCTAssertEqual(Darwin.read(control.parent, &byte, 1), 1)
            XCTAssertEqual(byte, 67)
            XCTAssertEqual(Darwin.read(browser.parent, &byte, 1), 1)
            XCTAssertEqual(byte, 66)
            XCTAssertEqual(Darwin.read(surface.parent, &byte, 1), 1)
            XCTAssertEqual(byte, 83)
            XCTAssertEqual(Darwin.read(administrator.parent, &byte, 1), 1)
            XCTAssertEqual(byte, 65)
            XCTAssertEqual(fcntl(fd, F_GETFD), FD_CLOEXEC)
        }
    }
}

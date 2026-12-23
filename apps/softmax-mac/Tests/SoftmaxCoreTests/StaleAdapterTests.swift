#if canImport(Darwin)
import Darwin
import XCTest
@testable import SoftmaxCore

final class StaleAdapterTests: XCTestCase {
    /// A single-instance adapter that ignores stdin. With an argument it also starts
    /// a helper that inherits the lock, as a real adapter's panel host can.
    private let source = """
    #include <fcntl.h>
    #include <stdio.h>
    #include <sys/file.h>
    #include <unistd.h>
    int main(int argc, char **argv) {
        int lock = open("lock", O_CREAT | O_RDWR, 0600);
        if (lock < 0 || flock(lock, LOCK_EX | LOCK_NB) != 0) return 1;
        if (argc > 1 && fork() == 0) { execl("/bin/sleep", "sleep", "60", (char *)0); _exit(1); }
        FILE *file = fopen("pid.tmp", "w");
        if (!file) return 1;
        fprintf(file, "%d", getpid());
        fclose(file);
        rename("pid.tmp", "pid");
        for (;;) pause();
    }
    """

    private func install() throws -> (root: URL, dir: URL, executable: URL) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let dir = root.appendingPathComponent("test-adapter")
        let current = dir.appendingPathComponent("current")
        try FileManager.default.createDirectory(at: current, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        for url in [root, dir, current] { try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path) }
        let manifest = dir.appendingPathComponent("manifest.json")
        try JSONSerialization.data(withJSONObject: ["id": "test-adapter", "name": "Test adapter",
            "executable": "current/adapter", "signing_identifier": "com.example.adapter",
            "enabled_by_default": true] as [String: Any]).write(to: manifest)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: manifest.path)
        // A compiled binary: a script's process image would be the interpreter's.
        let code = root.deletingLastPathComponent().appendingPathComponent("\(root.lastPathComponent).c")
        try Data(source.utf8).write(to: code)
        defer { try? FileManager.default.removeItem(at: code) }
        let executable = current.appendingPathComponent("adapter")
        let compiler = try Process.run(URL(fileURLWithPath: "/usr/bin/cc"), arguments: [code.path, "-o", executable.path])
        compiler.waitUntilExit()
        XCTAssertEqual(compiler.terminationStatus, 0)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        return (root, dir, executable)
    }

    @MainActor private func readPID(_ url: URL) async throws -> pid_t {
        for _ in 0..<500 {
            if let text = try? String(contentsOf: url, encoding: .utf8), let pid = pid_t(text) { return pid }
            try await Task.sleep(for: .milliseconds(20))
        }
        return try XCTUnwrap(nil as pid_t?, "adapter never acquired its lock")
    }

    @MainActor func testNextHostReplacesAdapterOrphanedByDeadHost() async throws {
        let (root, dir, executable) = try install()
        defer { try? FileManager.default.removeItem(at: root) }
        let pidFile = dir.appendingPathComponent("pid")
        // The shell stands in for a host that dies without stopping its child:
        // it exits at once and launchd adopts the adapter.
        let host = Process()
        host.executableURL = URL(fileURLWithPath: "/bin/sh")
        host.arguments = ["-c", "\"$0\" helper </dev/null >/dev/null 2>&1 &", executable.path]
        host.currentDirectoryURL = dir
        try host.run()
        host.waitUntilExit()
        let orphan = try await readPID(pidFile)
        defer { _ = kill(orphan, SIGKILL) }
        XCTAssertEqual(kill(orphan, 0), 0)
        try FileManager.default.removeItem(at: pidFile)

        let suite = "StaleAdapterTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let next = AdapterHostSupervisor(root: root, defaults: defaults, verify: { _, _ in })
        defer { next.stopAll() }
        next.refresh()
        // Written only after taking the lock the orphan and its helper both held.
        let replacement = try await readPID(pidFile)
        XCTAssertNotEqual(replacement, orphan)
        XCTAssertEqual(kill(orphan, 0), -1)
        XCTAssertTrue(next.adapters.first?.running == true)
    }

    @MainActor func testAdapterWithLiveParentIsNotReaped() async throws {
        let (root, dir, executable) = try install()
        defer { try? FileManager.default.removeItem(at: root) }
        let child = Process()
        child.executableURL = executable
        child.currentDirectoryURL = dir
        try child.run()
        defer { _ = kill(child.processIdentifier, SIGKILL) }
        _ = try await readPID(dir.appendingPathComponent("pid"))
        StaleAdapterReaper.reap(directory: dir, executableName: "adapter")
        XCTAssertTrue(child.isRunning)
    }
}
#endif

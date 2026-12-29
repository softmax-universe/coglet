import AppKit
import SoftmaxCore

/// Holds no PID-only kill path: every operation rechecks the process and its bundle.
@MainActor final class WorkspaceAppQuitter: AppQuitting {
    private func excluded(_ app: NSRunningApplication) -> Bool {
        app.processIdentifier == ProcessInfo.processInfo.processIdentifier
            || app.bundleIdentifier == Bundle.main.bundleIdentifier
            || ["com.apple.finder", "com.softmax.app", "com.softmax.app.proof"].contains(app.bundleIdentifier ?? "")
            || app.activationPolicy != .regular
            || app.bundleURL == nil
    }

    func runningApps() -> [QuitApp] {
        NSWorkspace.shared.runningApplications.compactMap { app in
            guard let id = app.bundleIdentifier, let url = app.bundleURL else { return nil }
            return QuitApp(app: InstalledApp(name: app.localizedName ?? url.deletingPathExtension().lastPathComponent,
                                            bundleID: id, path: url.path),
                           pid: app.processIdentifier, regular: app.activationPolicy == .regular,
                           protected: excluded(app))
        }
    }

    private func process(_ target: QuitApp) -> NSRunningApplication? {
        guard let app = NSRunningApplication(processIdentifier: target.pid),
              app.bundleIdentifier == target.app.bundleID, app.bundleURL?.path == target.app.path,
              !app.isTerminated else { return nil }
        return app
    }

    func terminate(_ target: QuitApp) -> Bool {
        guard !Task.isCancelled, let app = process(target), !excluded(app) else { return false }
        return app.terminate()
    }

    func isRunning(_ target: QuitApp) -> Bool { process(target) != nil }

    func waitForExit(_ target: QuitApp) async {
        // Bounded even if the app keeps a save dialog open. Never escalate.
        for _ in 0..<10 {
            guard !Task.isCancelled, isRunning(target) else { return }
            do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
        }
    }
}

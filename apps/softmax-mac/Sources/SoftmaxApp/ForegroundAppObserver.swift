import AppKit
import Darwin
import SoftmaxCore

/// Workspace notifications need no Accessibility or Screen Recording permission.
@MainActor final class ForegroundAppObserver {
    private var observer: NSObjectProtocol?
    private(set) var snapshot: ForegroundSnapshot?
    var changed: ((ForegroundSnapshot) -> Void)?
    func start() {
        guard observer == nil else { return }
        observer = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
            object: nil, queue: .main) { [weak self] note in
                let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                Task { @MainActor in if let app { self?.observe(app) } }
            }
        if let app = NSWorkspace.shared.frontmostApplication { observe(app) }
    }
    func stop() {
        if let observer { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
        observer = nil
    }
    private func observe(_ app: NSRunningApplication) {
        let executable = app.executableURL?.lastPathComponent ?? "unknown"
        let scan = ["java", "javaw", "minecraft"].contains(executable.lowercased())
            && Self.minecraftArguments(pid: app.processIdentifier)
        guard let bundle = MinecraftProcessArguments.normalizedBundleID(app.bundleIdentifier,
            executable: executable, minecraftArguments: scan) else { return }
        let next = ForegroundSnapshot(seq: (snapshot?.seq ?? 0) + 1, appBundleID: String(bundle.prefix(256)),
            appName: String((app.localizedName ?? executable).prefix(256)), executableName: String(executable.prefix(256)))
        snapshot = next; changed?(next)
    }
    private static func minecraftArguments(pid: pid_t) -> Bool {
        var info = kinfo_proc(), infoSize = MemoryLayout<kinfo_proc>.size
        var identity: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
        guard sysctl(&identity, UInt32(identity.count), &info, &infoSize, nil, 0) == 0,
              infoSize == MemoryLayout<kinfo_proc>.size, info.kp_eproc.e_ucred.cr_uid == geteuid() else { return false }
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &size, nil, 0) == 0, size > 0, size <= 1_048_576 else { return false }
        var data = Data(count: size)
        let status = data.withUnsafeMutableBytes { sysctl(&mib, UInt32(mib.count), $0.baseAddress, &size, nil, 0) }
        guard status == 0, size <= data.count else { return false }
        data.count = size
        return MinecraftProcessArguments.matches(data)
    }
}

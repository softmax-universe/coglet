import AppKit
import Darwin
import SoftmaxCore

/// Workspace notifications need no Accessibility or Screen Recording permission.
@MainActor final class ForegroundAppObserver {
    private var observers: [NSObjectProtocol] = []
    private(set) var snapshot: ForegroundSnapshot?
    private(set) var observedAt: ContinuousClock.Instant?
    var changed: ((ForegroundSnapshot) -> Void)?
    /// Local display state only; the list of running apps is never sent to the router.
    private(set) var context = CompanionAppContext()
    var contextChanged: ((CompanionAppContext) -> Void)?
    /// Isolated shell fixtures only; never installed by production observation.
    func installTestSnapshot(_ value: ForegroundSnapshot) {
        snapshot = value; observedAt = .now
    }
    func start() {
        guard observers.isEmpty else { return }
        let center = NSWorkspace.shared.notificationCenter
        observers = [center.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
            object: nil, queue: .main) { [weak self] note in
                let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                Task { @MainActor in if let app { self?.observe(app); self?.refreshContext(activated: app) } }
            }]
        for name in [NSWorkspace.didLaunchApplicationNotification, NSWorkspace.didTerminateApplicationNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.refreshContext() }
            })
        }
        let app = NSWorkspace.shared.frontmostApplication
        if let app { observe(app) }
        refreshContext(activated: app)
    }
    func stop() {
        observers.forEach { NSWorkspace.shared.notificationCenter.removeObserver($0) }
        observers = []
    }
    /// Softmax and faceless system agents taking focus keep the previous app in front;
    /// an app that quit stops being the foreground app.
    private func refreshContext(activated: NSRunningApplication? = nil) {
        let running = NSWorkspace.shared.runningApplications.compactMap(Self.companion)
        let candidate = activated.flatMap(Self.companion) ?? context.foreground
        var next = context
        next.foreground = running.first { $0.pid == candidate?.pid }; next.running = running
        if let snapshot { next.routerTold(bundleID: snapshot.appBundleID) }
        guard next != context else { return }
        context = next; contextChanged?(next)
    }
    private static func companion(_ app: NSRunningApplication) -> RunningCompanionApp? {
        guard app.activationPolicy == .regular, !app.isTerminated, let bundle = normalizedBundleID(app) else { return nil }
        return .init(bundleID: bundle, name: app.localizedName ?? app.executableURL?.lastPathComponent ?? "App",
                     pid: app.processIdentifier)
    }
    private static func normalizedBundleID(_ app: NSRunningApplication) -> String? {
        let executable = app.executableURL?.lastPathComponent ?? "unknown"
        let arguments = ["java", "javaw", "minecraft"].contains(executable.lowercased())
            ? processArguments(pid: app.processIdentifier) : nil
        if let arguments, MindustryProcessArguments.matches(arguments),
           ["java", "javaw"].contains(executable.lowercased()) {
            return MindustryProcessArguments.normalizedBundleID(app.bundleIdentifier,
                executable: executable, mindustryArguments: true)
        }
        return MinecraftProcessArguments.normalizedBundleID(app.bundleIdentifier,
            executable: executable, minecraftArguments: arguments.map(MinecraftProcessArguments.matches) ?? false)
    }

    private func observe(_ app: NSRunningApplication) {
        let executable = app.executableURL?.lastPathComponent ?? "unknown"
        guard let bundle = Self.normalizedBundleID(app) else { return }
        let next = ForegroundSnapshot(seq: (snapshot?.seq ?? 0) + 1, appBundleID: String(bundle.prefix(256)),
            appName: String((app.localizedName ?? executable).prefix(256)), executableName: String(executable.prefix(256)))
        observedAt = .now
        snapshot = next; changed?(next)
    }
    private static func processArguments(pid: pid_t) -> Data? {
        var info = kinfo_proc(), infoSize = MemoryLayout<kinfo_proc>.size
        var identity: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
        guard sysctl(&identity, UInt32(identity.count), &info, &infoSize, nil, 0) == 0,
              infoSize == MemoryLayout<kinfo_proc>.size, info.kp_eproc.e_ucred.cr_uid == geteuid() else { return nil }
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &size, nil, 0) == 0, size > 0, size <= 1_048_576 else { return nil }
        var data = Data(count: size)
        let status = data.withUnsafeMutableBytes { sysctl(&mib, UInt32(mib.count), $0.baseAddress, &size, nil, 0) }
        guard status == 0, size <= data.count else { return nil }
        data.count = size
        return data
    }
}

import AppKit
import Darwin
import SoftmaxCore

/// Workspace activation needs no Accessibility or Screen Recording permission.
@MainActor final class ForegroundAppObserver {
    private var token: NSObjectProtocol?
    private(set) var snapshot: HubForegroundSnapshot?
    var changed: ((HubForegroundSnapshot) -> Void)?
    func start() {
        guard token == nil else { return }
        token = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
            object: nil, queue: .main) { [weak self] _ in Task { @MainActor in self?.refresh() } }
        refresh()
    }
    func stop() {
        if let token { NSWorkspace.shared.notificationCenter.removeObserver(token) }
        token = nil
    }
    func refresh() {
        guard let app = NSWorkspace.shared.frontmostApplication else { return }
        let bundle = app.bundleIdentifier ?? ""
        guard !["com.softmax.app", "com.softmax.app.proof"].contains(bundle) else { return }
        let executable = app.executableURL?.lastPathComponent ?? ""
        var identity = bundle.isEmpty ? "process:" + executable : bundle
        if bundle.hasPrefix("com.mojang.minecraft"), bundle != "com.mojang.minecraftlauncher" {
            identity = "com.mojang.minecraft"
        } else if bundle == "pomme-client" || executable == "pomme-client" { identity = "pomme-client" }
        else if ["java", "javaw", "minecraft"].contains(executable.lowercased()), Self.isMinecraft(pid: app.processIdentifier) {
            identity = "java:minecraft-client"
        }
        let name = app.localizedName ?? executable
        if snapshot?.appBundleID == identity, snapshot?.appName == name, snapshot?.executableName == executable { return }
        let value = HubForegroundSnapshot(seq: (snapshot?.seq ?? 0) + 1,
            appBundleID: String(identity.prefix(256)), appName: String(name.prefix(256)), executableName: String(executable.prefix(256)))
        snapshot = value; changed?(value)
    }
    private static func isMinecraft(pid: pid_t) -> Bool {
        var info = proc_bsdinfo()
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, Int32(MemoryLayout.size(ofValue: info))) == MemoryLayout.size(ofValue: info),
              info.pbi_uid == geteuid() else { return false }
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid], length = 0
        guard sysctl(&mib, 3, nil, &length, nil, 0) == 0, length > 4, length <= 1_048_576 else { return false }
        var bytes = [UInt8](repeating: 0, count: length)
        let result = bytes.withUnsafeMutableBytes { sysctl(&mib, 3, $0.baseAddress, &length, nil, 0) }
        guard result == 0, length <= bytes.count else { return false }
        return minecraftArguments(Array(bytes.prefix(length)))
    }
    /// argc, exec_path NUL, alignment NULs, exactly argc argv strings, then envp.
    static func minecraftArguments(_ bytes: [UInt8]) -> Bool {
        guard bytes.count > 4 else { return false }
        let argc = bytes.withUnsafeBytes { $0.loadUnaligned(as: Int32.self) }
        guard argc > 0, argc <= 65_536 else { return false }
        var cursor = 4
        while cursor < bytes.count && bytes[cursor] != 0 { cursor += 1 }
        guard cursor < bytes.count else { return false }
        cursor += 1
        var padding = 0
        while cursor < bytes.count && bytes[cursor] == 0 {
            padding += 1; cursor += 1
            guard padding <= 8 else { return false }
        }
        var matched = false
        for _ in 0..<argc {
            let begin = cursor
            while cursor < bytes.count && bytes[cursor] != 0 { cursor += 1 }
            guard cursor < bytes.count, let arg = String(bytes: bytes[begin..<cursor], encoding: .utf8) else { return false }
            if ["net.minecraft.client.main.Main", "KnotClient", "org.prismlauncher.EntryPoint", "org.multimc.EntryPoint"].contains(arg)
                || arg.hasPrefix("-Dminecraft.client.jar=") || arg.hasPrefix("-Dfabric.gameJarPath=") { matched = true }
            cursor += 1
        }
        return matched
    }
}

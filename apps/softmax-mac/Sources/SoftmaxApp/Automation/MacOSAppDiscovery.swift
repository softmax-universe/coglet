import AppKit
import CogletTypes
import SoftmaxCore

@MainActor
final class MacOSAppDiscovery {
    private let workspace: NSWorkspace
    private let hasAdapter: (String) -> Bool
    private var nextScan: ContinuousClock.Instant?
    private var installed: [String: URL] = [:]
    private let scanSteam: @Sendable () -> [InstalledApp]
    private var steamApps: [InstalledApp] = []
    private var nextSteamScan: ContinuousClock.Instant?
    private(set) var isScanningSteam = false

    init(workspace: NSWorkspace = .shared, hasAdapter: @escaping (String) -> Bool = { _ in false },
         scanSteam: @escaping @Sendable () -> [InstalledApp] = { SteamAppInventory.scan() }) {
        self.workspace = workspace
        self.hasAdapter = hasAdapter
        self.scanSteam = scanSteam
    }

    private func refreshSteamIfNeeded() {
        let now = ContinuousClock.now
        guard !isScanningSteam, nextSteamScan.map({ now >= $0 }) ?? true else { return }
        isScanningSteam = true
        let scan = scanSteam
        Task { [weak self] in
            let apps = await Task.detached(priority: .utility) { scan() }.value
            guard let self else { return }
            self.steamApps = apps
            self.nextSteamScan = ContinuousClock.now.advanced(by: .seconds(30))
            self.isScanningSteam = false
        }
    }

    func snapshot() -> CBORValue {
        // Return cached Steam entries while slow/unavailable library disks refresh off-main.
        refreshSteamIfNeeded()
        let now = ContinuousClock.now
        if nextScan.map({ now >= $0 }) ?? true {
            let roots = [URL(fileURLWithPath: "/Applications"), URL(fileURLWithPath: "/System/Applications"),
                         URL(fileURLWithPath: "/System/Library/CoreServices"),
                         FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications")]
            var found: [String: URL] = [:]
            for root in roots {
                guard let contents = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [.isPackageKey],
                    options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { continue }
                for case let url as URL in contents.prefix(4096) where url.pathExtension.lowercased() == "app" {
                    if let id = Bundle(url: url)?.bundleIdentifier, !id.isEmpty, id.utf8.count <= 256 {
                        found[id] = workspace.urlForApplication(withBundleIdentifier: id) ?? url
                    }
                }
            }
            installed = found
            nextScan = now.advanced(by: .seconds(30))
        }
        var apps = installed
        var steamNames: [String: String] = [:]
        for app in steamApps {
            apps[app.bundleID] = URL(fileURLWithPath: app.path)
            steamNames[app.bundleID] = app.name
        }
        var running: [String: String] = [:]
        for app in workspace.runningApplications where !app.isTerminated {
            guard let id = app.bundleIdentifier, !id.isEmpty, id.utf8.count <= 256, let url = app.bundleURL else { continue }
            running[id] = app.localizedName ?? url.deletingPathExtension().lastPathComponent
            apps[id] = url
        }
        let ids = apps.keys.filter { !MacOSTargetValidator.isSoftmaxIdentifier($0) }.sorted {
            let leftRunning = running[$0] != nil
            return leftRunning == (running[$1] != nil) ? $0 < $1 : leftRunning
        }
        return .map([.init("apps", .array(ids.prefix(512).compactMap { id -> CBORValue? in
            guard let url = apps[id] else { return nil }
            // A Steam bundle may sit on a slow disk: unless it runs, do not read it here.
            let bundle = steamNames[id] == nil || running[id] != nil ? Bundle(url: url) : nil
            let name = running[id] ?? steamNames[id] ?? bundle?.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
                ?? bundle?.object(forInfoDictionaryKey: "CFBundleName") as? String
                ?? url.deletingPathExtension().lastPathComponent
            let scriptable = bundle?.object(forInfoDictionaryKey: "NSAppleScriptEnabled") as? Bool == true
                || bundle?.url(forResource: "sdef", withExtension: nil) != nil
                || !(bundle?.urls(forResourcesWithExtension: "sdef", subdirectory: nil) ?? []).isEmpty
                || bundle?.object(forInfoDictionaryKey: "OSAScriptingDefinition") != nil
            return .map([
                .init("bundle_id", .text(id)),
                .init("name", .text(Self.bounded(name))),
                .init("running", .boolean(running[id] != nil)),
                .init("has_adapter", .boolean(hasAdapter(id))),
                .init("supports_scripting", .boolean(scriptable))
            ])
        }))])
    }

    private static func bounded(_ value: String) -> String {
        String(decoding: value.utf8.prefix(256), as: UTF8.self).utf8.count <= 256
            ? String(decoding: value.utf8.prefix(256), as: UTF8.self)
            : String(decoding: value.utf8.prefix(253), as: UTF8.self)
    }
}

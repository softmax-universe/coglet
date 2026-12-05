import AppKit
import CogletTypes

@MainActor
final class MacOSAppDiscovery {
    private let workspace: NSWorkspace
    private let hasAdapter: (String) -> Bool
    private var nextScan: ContinuousClock.Instant?
    private var installed: [String: URL] = [:]

    init(workspace: NSWorkspace = .shared, hasAdapter: @escaping (String) -> Bool = { _ in false }) {
        self.workspace = workspace
        self.hasAdapter = hasAdapter
    }

    func snapshot() -> CBORValue {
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
        return .map([.init(key: "apps", value: .array(ids.prefix(512).compactMap { id in
            guard let url = apps[id] else { return nil }
            let bundle = Bundle(url: url)
            let name = running[id] ?? bundle?.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
                ?? bundle?.object(forInfoDictionaryKey: "CFBundleName") as? String
                ?? url.deletingPathExtension().lastPathComponent
            let scriptable = bundle?.object(forInfoDictionaryKey: "NSAppleScriptEnabled") as? Bool == true
                || bundle?.url(forResource: "sdef", withExtension: nil) != nil
                || !(bundle?.urls(forResourcesWithExtension: "sdef", subdirectory: nil) ?? []).isEmpty
                || bundle?.object(forInfoDictionaryKey: "OSAScriptingDefinition") != nil
            return .map([
                .init(key: "bundle_id", value: .text(id)),
                .init(key: "name", value: .text(Self.bounded(name))),
                .init(key: "running", value: .boolean(running[id] != nil)),
                .init(key: "has_adapter", value: .boolean(hasAdapter(id))),
                .init(key: "supports_scripting", value: .boolean(scriptable))
            ])
        }))])
    }

    private static func bounded(_ value: String) -> String {
        String(decoding: value.utf8.prefix(256), as: UTF8.self).utf8.count <= 256
            ? String(decoding: value.utf8.prefix(256), as: UTF8.self)
            : String(decoding: value.utf8.prefix(253), as: UTF8.self)
    }
}

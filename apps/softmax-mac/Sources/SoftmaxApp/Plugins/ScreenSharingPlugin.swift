import AppKit
import Network
import SoftmaxCore

/// NSWorkspace-backed opener. Hands a validated `vnc://<host>` URL to macOS, whose Screen
/// Sharing.app handles authentication, Keychain credentials and High Performance mode.
@MainActor final class WorkspaceScreenSharingOpener: ScreenSharingOpening {
    private let workspace: NSWorkspace
    init(workspace: NSWorkspace = .shared) { self.workspace = workspace }

    func open(_ url: URL) async -> Bool {
        guard url.scheme == "vnc" else { return false }
        return workspace.open(url)
    }
}

/// Best-effort discovery for Settings -> Plugins -> Screen Sharing. Everything here is
/// optional and produces suggestions only; nothing runs in the background.
@MainActor final class RemoteComputerDiscoverer: ObservableObject {
    @Published private(set) var discovered: [DiscoveredComputer] = []
    @Published private(set) var tailscaleAvailable = false
    private var browser: NWBrowser?

    init() { tailscaleAvailable = Self.tailscaleCLI() != nil }

    /// Starts a Bonjour browse for `_rfb._tcp` (needs the Local Network entitlement strings in
    /// Info.plist). Call `stopBrowsing` when the settings pane disappears.
    func startBrowsing() {
        guard browser == nil else { return }
        let browser = NWBrowser(for: .bonjour(type: "_rfb._tcp", domain: nil), using: .tcp)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            var found: [DiscoveredComputer] = []
            for result in results {
                guard case let .service(name, _, _, _) = result.endpoint,
                      let host = RemoteComputerDiscovery.bonjourHost(serviceName: name) else { continue }
                found.append(DiscoveredComputer(name: String(name.prefix(128)), host: host, origin: .bonjour))
            }
            Task { @MainActor [weak self] in self?.mergeBonjour(found) }
        }
        browser.start(queue: .main)
        self.browser = browser
    }

    func stopBrowsing() { browser?.cancel(); browser = nil }

    private func mergeBonjour(_ found: [DiscoveredComputer]) {
        let kept = discovered.filter { $0.origin != .bonjour }
        discovered = (kept + found).sorted { ($0.name.lowercased(), $0.host) < ($1.name.lowercased(), $1.host) }
    }

    private static func tailscaleCLI() -> String? {
        RemoteComputerDiscovery.tailscaleCLIPaths.first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    @Published private(set) var importingTailscale = false
    @Published private(set) var tailscaleImportFailure: String?

    /// One-shot import only. Concurrent clicks cannot create additional workers, and a
    /// failed command preserves the last inventory (and never touches saved computers).
    func importTailscalePeers(pathOverride: String? = nil, timeout: TimeInterval = 5) async {
        guard !importingTailscale else { return }
        guard let path = pathOverride ?? Self.tailscaleCLI() else { return }
        importingTailscale = true
        tailscaleImportFailure = nil
        defer { importingTailscale = false }
        do {
            let data = try await Task.detached(priority: .utility) {
                try TailscaleStatusCommand.run(path: path, timeout: timeout)
            }.value
            let peers = RemoteComputerDiscovery.parseTailscaleStatus(data)
            let kept = discovered.filter { $0.origin != .tailscale }
            discovered = (kept + peers).sorted { ($0.name.lowercased(), $0.host) < ($1.name.lowercased(), $1.host) }
        } catch {
            tailscaleImportFailure = error.localizedDescription
        }
    }
}

extension ShellModel {
    /// Registers the screen-sharing voice command with the shared router. Test seam: set
    /// `screenSharingOpener` before first use of `voiceCommands`.
    func registerScreenSharing(on router: VoiceCommandRouter) {
        router.register(ScreenSharingCore(opener: screenSharingOpener ?? WorkspaceScreenSharingOpener()))
    }
}

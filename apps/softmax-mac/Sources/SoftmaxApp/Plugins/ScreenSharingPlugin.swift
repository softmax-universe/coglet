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

    /// Runs the CLI synchronously with a 5 s kill timer. Called only off the main actor.
    nonisolated private static func runTailscaleStatus(path: String) -> [DiscoveredComputer] {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = ["status", "--json"]
        let pipe = Pipe()
        process.standardOutput = pipe; process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return [] }
        let deadline = DispatchSource.makeTimerSource(queue: .global())
        deadline.schedule(deadline: .now() + 5)
        deadline.setEventHandler { if process.isRunning { process.terminate() } }
        deadline.resume()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit(); deadline.cancel()
        return process.terminationStatus == 0 ? RemoteComputerDiscovery.parseTailscaleStatus(data) : []
    }

    /// One-shot `tailscale status --json` (no polling); run off the main actor with a timeout.
    func importTailscalePeers() async {
        guard let path = Self.tailscaleCLI() else { return }
        let peers = await Task.detached(priority: .utility) { Self.runTailscaleStatus(path: path) }.value
        let kept = discovered.filter { $0.origin != .tailscale }
        discovered = (kept + peers).sorted { ($0.name.lowercased(), $0.host) < ($1.name.lowercased(), $1.host) }
    }
}

extension ShellModel {
    /// Registers the screen-sharing voice command with the shared router. Test seam: set
    /// `screenSharingOpener` before first use of `voiceCommands`.
    func registerScreenSharing(on router: VoiceCommandRouter) {
        router.register(ScreenSharingCore(opener: screenSharingOpener ?? WorkspaceScreenSharingOpener()))
    }
}

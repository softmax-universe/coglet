import XCTest
@testable import SoftmaxCore

@MainActor final class AgentToolsTests: XCTestCase {
    private final class FakeWindow: DisplaySurfaceWindow { func close() {} }
    private final class FakeHost: DisplaySurfaceHost {
        private(set) var opened: [(content: DisplayContent, title: String)] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            opened.append((content, title)); return FakeWindow()
        }
    }
    private final class FakeLauncher: AppLaunching {
        var apps: [InstalledApp]
        private(set) var launched: [String] = []
        init(_ apps: [InstalledApp]) { self.apps = apps }
        func installedApps() -> [InstalledApp] { apps }
        func isRunning(bundleID: String) -> Bool { false }
        func activate(bundleID: String) -> Bool { false }
        func launch(_ app: InstalledApp) async -> Bool { launched.append(app.bundleID); return true }
    }
    private final class FakeOpener: ScreenSharingOpening {
        private(set) var opened: [URL] = []
        func open(_ url: URL) async -> Bool { opened.append(url); return true }
    }

    private final class FakeClipboard: ClipboardWriting {
        private(set) var written: [String] = []
        func write(_ text: String) -> Bool { written.append(text); return true }
    }

    private struct Rig {
        let tools: AgentToolDispatcher
        let host: FakeHost
        let manager: DisplaySurfaceManager
        let launcher: FakeLauncher
        let opener: FakeOpener
        let music: FakeMusicPlayers
        let volume: FakeVolume
        let clipboard: FakeClipboard
        let registry: PluginRegistry
        let cleanup: () -> Void
    }

    private func make(apps: [InstalledApp] = []) throws -> Rig {
        let suite = "AgentToolsTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let store = RemoteComputerStore(defaults: defaults)
        store.save([RemoteComputer(id: "m1", name: "Mac Mini 1", host: "daveey-mini-1"),
                    RemoteComputer(id: "m2", name: "Studio", host: "studio.local")])
        let host = FakeHost()
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []))
        let launcher = FakeLauncher(apps), opener = FakeOpener(), music = FakeMusicPlayers(), volume = FakeVolume()
        let clipboard = FakeClipboard()
        let registry = PluginRegistry(defaults: defaults)
        for descriptor in [DisplaySurfacesPlugin.descriptor, AppLauncherCore.descriptor, ScreenSharingCore.descriptor,
                           MusicControlCore.descriptor, SystemVolumeCore.descriptor, RemindersCore.descriptor,
                           CalendarCore.descriptor, AppleScriptTools.descriptor,
                           ClipboardCore.descriptor, FileFindCore.descriptor] + AccountService.allCases.map(\.descriptor) {
            registry.register(descriptor)
        }
        let tools = AgentToolDispatcher(surfaces: manager, launcher: { launcher }, opener: { opener }, music: music, spotify: FakeSpotify(),
                                        reminders: RemindersCore(defaults: defaults, isEnabled: { registry.isEnabled(RemindersCore.pluginID) }),
                        ClipboardCore.pluginID, FileFindCore.pluginID]
        XCTAssertEqual(Set(names(rig)), Set(AgentToolName.all).subtracting(["system.volume", "system.battery_disk", "apps.quit", "calendar.events", "slack.search", "github.notifications", "gmail.search", "clipboard.write", "files.find"] + AppleScriptTools.toolNames),
                       "volume, calendar, accounts, AppleScript, the clipboard and file search are off until the person turns them on")

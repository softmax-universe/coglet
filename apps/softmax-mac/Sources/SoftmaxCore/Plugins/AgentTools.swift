import Foundation

/// Every built-in plugin tool name, as its plugin declares it. The Computer bridge admits no other.
/// These tools are deliberately *not* in the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.*`).
/// See docs/design/softmax-mac-plugins.md ("Agent tools").
public enum AgentToolName {
    public static let all: [String] = DisplayTools.toolNames + [AppLauncherCore.launchTool, ScreenSharingCore.connectTool]
        + MusicControlCore.toolNames + [SystemVolumeCore.volumeTool, SystemVolumeCore.batteryDiskTool, AppQuitCore.quitTool] + RemindersCore.toolNames + [CalendarCore.eventsTool] + ImageGenerationCore.toolNames + AccountService.allCases.map(\.tool)
        + [ClipboardCore.writeTool, FileFindCore.findTool]
        + AppleScriptTools.toolNames + [WindowArrangeCore.arrangeTool] + MediaGenerationCore.toolNames + WebTools.names
        + [ScreenCaptureCore.toolName] + ComputerTools.names
    public static func handles(_ name: String) -> Bool { all.contains(name) }
}

/// Routes each tool call to the plugin that owns it. Errors are data:
/// `{"error": "Denied" | "Unsupported" | "Unavailable" | "Ambiguous" | "Unknown"}`.
@MainActor public final class AgentToolDispatcher {
    /// Carries one call's plain JSON values into and out of its task.
    private struct Values: @unchecked Sendable { let value: [String: Any] }

    private let plugins: PluginRegistry
    private var sets: [PluginToolSet] = []
    private var owners: [String: (pluginID: String, tool: PluginTool)] = [:]
    /// Calls that are under way, by the plugin that owns them.
    private var running: [String: [UUID: Task<Values, Never>]] = [:]

    public init(surfaces: DisplaySurfaceManager, launcher: @escaping () -> AppLaunching,
                opener: @escaping () -> ScreenSharingOpening, music: MusicControlling, spotify: SpotifyFinding, reminders: RemindersCore,
                calendar: CalendarCore, volume: VolumeControlling, batteryDisk: BatteryDiskReading, clipboard: ClipboardWriting, files: FileSearching, appleScript: AppleScriptControlling? = nil,
                windows: WindowArranging? = nil, media: MediaGenerationCore? = nil, web: (any WebReading)? = nil,
                screen: (any ScreenShooting)? = nil,
                shell: (any ComputerExecuting)? = nil, fileSystem: (any ComputerExecuting)? = nil,
                script: (any ComputerExecuting)? = nil,
                computers: RemoteComputerStore = RemoteComputerStore(),
                resolver: AppNameResolver = AppNameResolver(), quitter: AppQuitting? = nil, plugins: PluginRegistry) {
        self.plugins = plugins
        // The order here is the order of the offered catalog.
        var builtIn: [PluginToolSet] = [
            DisplayTools(surfaces: surfaces).toolSet,
            AppLauncherCore.toolSet(launcher: launcher, resolver: resolver),
            ScreenSharingCore.toolSet(opener: opener, computers: computers),
            MusicControlCore(controller: music, spotify: spotify).toolSet,
            SystemVolumeCore(controller: volume, batteryDisk: batteryDisk).toolSet,
            reminders.toolSet,
            calendar.toolSet,
            ImageGenerationCore.toolSet
        ] + AccountService.allCases.map { $0.toolSet } + [ClipboardCore(controller: clipboard).toolSet, FileFindCore(searcher: files).toolSet]
        if let quitter { builtIn.insert(AppQuitCore(controller: quitter, resolver: resolver).toolSet, at: 5) }
        for set in builtIn {
            do { try register(set) } catch { assertionFailure("\(error)") }
        }
        if let appleScript {
            do { try register(AppleScriptTools(controller: appleScript).toolSet) } catch { assertionFailure("\(error)") }
        }
        if let windows {
            do { try register(WindowArrangeCore(controller: windows).toolSet) } catch { assertionFailure("\(error)") }
        }
        if let media {
            do { try register(media.toolSet) } catch { assertionFailure("\(error)") }
        }
        if let web {
            do { try register(WebTools.toolSet(reader: web)) } catch { assertionFailure("\(error)") }
        }
        if let screen {
            do { try register(ScreenCaptureCore.toolSet(shooter: screen)) } catch { assertionFailure("\(error)") }
        }
        var computer: [PluginToolSet] = []
        if let shell { computer.append(ComputerTools.shell(shell)) }
        if let fileSystem { computer.append(ComputerTools.files(fileSystem)) }
        if let script { computer.append(ComputerTools.script(script)) }
        for set in computer {
            do { try register(set) } catch { assertionFailure("\(error)") }
        }
        plugins.onSwitchOff { [weak self] in self?.cancel(pluginID: $0) }
    }

    /// Adds a plugin's tools, or none of them when a name is already taken.
    public func register(_ set: PluginToolSet) throws {
        var added = owners
        for tool in set.tools {
            guard added.updateValue((set.pluginID, tool), forKey: tool.name) == nil else {
                throw PluginToolError.duplicateName(tool.name)
            }
        }
        owners = added
        sets.append(set)
    }

    /// The catalog to offer: only tools whose plugin is currently enabled.
    public func catalog() -> [[String: Any]] {
        sets.filter { plugins.isEnabled($0.pluginID) }.flatMap {
            $0.tools.filter { isAllowed($0.name) }.map { $0.entry }
        }
    }

    /// Runs a call for an enabled owner. Switching that plugin off cancels it, and so does cancelling the caller.
    public func perform(_ name: String, _ args: [String: Any]) async -> [String: Any] {
        guard let owner = owners[name] else { return ["error": "Unsupported"] }
        guard plugins.isEnabled(owner.pluginID), isAllowed(name) else { return ["error": "Unavailable"] }
        let tool = owner.tool, input = Values(value: args), id = UUID()
        let call = Task { @MainActor () -> Values in
            // Switched off before the call could start: it must have no effect.
            guard !Task.isCancelled, self.isAllowed(name), self.plugins.isEnabled(owner.pluginID) else {
                return Values(value: ["error": "Unavailable"])
            }
            do { return Values(value: try await tool.perform(input.value)) }
            catch { return Values(value: ["error": "Denied"]) }
        }
        running[owner.pluginID, default: [:]][id] = call
        let result = await withTaskCancellationHandler { await call.value } onCancel: { call.cancel() }
        // Gone from the list means that the plugin was switched off meanwhile.
        guard running[owner.pluginID]?.removeValue(forKey: id) != nil else { return ["error": "Unavailable"] }
        return result.value
    }

    private func isAllowed(_ name: String) -> Bool {
        name != AppQuitCore.quitTool || plugins.isAppQuittingEnabled
    }

    private func cancel(pluginID: String) {
        running.removeValue(forKey: pluginID)?.values.forEach { $0.cancel() }
    }
}

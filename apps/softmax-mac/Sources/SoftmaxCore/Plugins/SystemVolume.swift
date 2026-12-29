import Foundation

/// What one call wants changed. Nil leaves that setting as it is, so both nil only reads.
public struct VolumeChange: Equatable, Sendable {
    public let level: Int?
    public let muted: Bool?
    public init(level: Int? = nil, muted: Bool? = nil) { self.level = level; self.muted = muted }
}

/// The Mac's output as it is after the call. Nil is a setting the output device does not offer.
public struct VolumeSettings: Equatable, Sendable {
    public let level: Int?
    public let muted: Bool?
    public init(level: Int?, muted: Bool?) { self.level = level; self.muted = muted }
}

public enum VolumeOutcome: Equatable, Sendable {
    case settings(VolumeSettings)
    case noVolumeControl
    case noAnswer
    case failed
}

/// Seam over the system. The CoreAudio binding lives only in the app target.
@MainActor public protocol VolumeControlling: AnyObject {
    func run(_ change: VolumeChange, within limit: Duration) async -> VolumeOutcome
}

/// The `system.volume` agent tool: the Mac's own output volume and mute, whatever makes the sound.
@MainActor public final class SystemVolumeCore {
    public nonisolated static let pluginID = "system"
    public nonisolated static let volumeTool = "system.volume"
    public nonisolated static let descriptor = PluginDescriptor(
        id: SystemVolumeCore.pluginID, name: "System",
        summary: "Control this Mac's volume and mute, read its battery, charger and startup disk space, or ask a running app to quit normally.",
        kinds: [.adapter], enabledByDefault: false)
    public nonisolated static let batteryDiskTool = "system.battery_disk"
    /// Kept in the controller contract for bounded implementations.
    static let wait: Duration = .seconds(5)
    private let controller: VolumeControlling
    private let batteryDisk: BatteryDiskReading?
    public init(controller: VolumeControlling, batteryDisk: BatteryDiskReading? = nil) {
        self.controller = controller
        self.batteryDisk = batteryDisk
    }

    public nonisolated static func request(_ args: [String: Any]) throws -> VolumeChange {
        guard Set(args.keys).isSubset(of: ["level", "muted"]) else { throw AgentToolArguments.Failure.invalid }
        return VolumeChange(level: try args["level"].map { try AgentToolArguments.integer($0, in: 0...100) },
                            muted: try args["muted"].map { try AgentToolArguments.boolean($0) })
    }

    public func volume(_ args: [String: Any]) async throws -> [String: Any] {
        let change = try Self.request(args)
        return Self.answer(await controller.run(change, within: Self.wait), to: change)
    }

    nonisolated static func answer(_ outcome: VolumeOutcome, to change: VolumeChange) -> [String: Any] {
        let changing = change != VolumeChange()
        switch outcome {
        case .settings(let now):
            var result: [String: Any] = [:]
            if let level = now.level { result["level"] = level }
            if let muted = now.muted { result["muted"] = muted }
            // A read is about the level. A change needs only the settings it asked for.
            let noLevel = now.level == nil && (change.level != nil || !changing)
            if noLevel || (change.muted != nil && now.muted == nil) {
                result["error"] = "NoVolumeControl"
                result["note"] = "The current sound output does not let macOS \(noLevel ? "read or set its volume" : "mute it"), as with many HDMI and display speakers. \(changing ? "Nothing was changed. " : "")The person can use the buttons on the device or pick another output."
            } else if let muted = change.muted, muted != now.muted {
                result["error"] = "NotChanged"
                result["note"] = "The Mac is still \(muted ? "not muted" : "muted")."
            }
            return result
        case .noVolumeControl:
            return ["error": "NoVolumeControl", "note": "The current sound output does not offer the requested software volume or mute control. Nothing was changed. Pick another output or use the device controls."]
        case .noAnswer:
            return ["error": "NoAnswer", "note": "macOS did not answer in time, so \(changing ? "it is unknown whether this worked" : "the volume is unknown")."]
        case .failed: return ["error": "Unavailable"]
        }
    }

    var toolSet: PluginToolSet {
        var tools = [
            PluginTool(
                name: Self.volumeTool,
                description: "This Mac's own output volume (0-100) and mute, for all its sound. With no arguments it only reads them. Set level, muted or both; the result is the state afterwards. Read first to turn it up or down by a step. To make a muted Mac audible, also set muted to false. For the volume inside Spotify or Apple Music only, use music_control.",
                properties: ["level": ["type": "integer", "minimum": 0, "maximum": 100] as [String: Any],
                             "muted": ["type": "boolean"] as [String: Any]],
                perform: { try await self.volume($0) })
        ]
        if let batteryDisk {
            tools.append(PluginTool(
                name: Self.batteryDiskTool,
                description: "Read this Mac's battery and startup disk: battery_percent, charging, on_mains, minutes_left on battery or minutes_to_full while charging (only when macOS has an estimate), and disk_free_bytes of disk_total_bytes (1 GB is 1,000,000,000 bytes). A Mac without a battery has no battery fields. unreadable names what macOS did not say. It changes nothing.",
                perform: {
                    guard $0.isEmpty else { throw AgentToolArguments.Failure.invalid }
                    return BatteryDiskAnswer.answer(await batteryDisk.read())
                }))
        }
        return PluginToolSet(pluginID: Self.pluginID, tools: tools)
    }
}

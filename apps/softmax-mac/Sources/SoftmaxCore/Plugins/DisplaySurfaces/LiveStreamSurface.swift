import Foundation

/// Registered by a native companion plugin, never supplied as authority by tool arguments.
/// Frame endpoints return a single JPEG/PNG snapshot; the host refreshes while the window is open.
public struct LiveStreamSurface: Equatable, Sendable {
    public struct Control: Equatable, Sendable, Identifiable {
        public let id: String
        public let label: String
        public init(id: String, label: String) { self.id = id; self.label = label }
    }
    public let id: String
    public let title: String
    public let frameURL: URL
    public let controls: [Control]
    public let twoWayAudio: Bool
    public init(id: String, title: String, frameURL: URL, controls: [Control] = [], twoWayAudio: Bool = false) {
        self.id = id; self.title = title; self.frameURL = frameURL
        self.controls = controls; self.twoWayAudio = twoWayAudio
    }
    public func validate(policy: DisplayURLPolicy) throws {
        guard !id.isEmpty, id.utf8.count <= 128, !title.isEmpty, title.utf8.count <= 256,
              controls.count <= 12, Set(controls.map(\.id)).count == controls.count,
              controls.allSatisfy({ !$0.id.isEmpty && $0.id.utf8.count <= 128 &&
                  !$0.label.isEmpty && $0.label.utf8.count <= 80 }),
              ["http", "https"].contains(frameURL.scheme?.lowercased() ?? ""),
              policy.allowsNavigation(to: frameURL) else { throw LiveStreamError.denied }
    }
}

public enum LiveStreamError: Error { case denied, unavailable }

/// Bounded mono Float32 PCM, native sample rate. No recording or persistence by this host.
public struct LiveStreamAudio: Sendable {
    public let samples: [Float]
    public let sampleRate: Double
    public init(samples: [Float], sampleRate: Double) { self.samples = samples; self.sampleRate = sampleRate }
    public var isValid: Bool {
        (8000...96000).contains(sampleRate) && !samples.isEmpty && samples.count <= 9600 &&
            samples.allSatisfy { $0.isFinite && abs($0) <= 1 }
    }
}

/// Native companion owns the authenticated room transport, not the renderer or a coglet.
/// All methods must be nonblocking; a companion must bound its own queues. Instances are per window.
/// `end` must synchronously retire that instance, discard queued PCM and cancel its transport.
@MainActor public protocol LiveStreamCompanion: AnyObject {
    func sendAudio(_ packet: LiveStreamAudio)
    func receiveAudio() -> LiveStreamAudio?
    func control(_ id: String) throws
    func end()
}

/// Adapter registration is local/native only. Tools can select an admitted id, never register a URL,
/// add controls, enable capture, or redirect commands to another companion.
@MainActor public final class LiveStreamRegistration {
    public let surface: LiveStreamSurface
    public let makeCompanion: () -> (any LiveStreamCompanion)?
    public init(surface: LiveStreamSurface, makeCompanion: @escaping () -> (any LiveStreamCompanion)? = { nil }) {
        self.surface = surface; self.makeCompanion = makeCompanion
    }
}

extension DisplayTools {
    nonisolated static let liveToolNames = ["display.open_live_stream"]
    var liveTools: [PluginTool] {
        [PluginTool(name: Self.liveToolNames[0],
            description: "Open a live video / room drop-in registered by a native companion plugin. Supply its admitted source id, not a URL. Audio starts muted and microphone off; only local window controls can enable them. End with display.close or End Drop-In.",
            properties: ["source_id": PluginTool.string(128)], required: ["source_id"], perform: { args in
                let values = try AgentToolArguments.strings(args, required: ["source_id": 128])
                guard let source = self.surfaces.liveStreams[values["source_id"]!] else { return ["error": "Denied"] }
                do {
                    let id = try self.surfaces.open(.liveStream(source.surface), title: Self.titlePrefix + source.surface.title)
                    self.prune(); self.opened.append(id)
                    return ["id": id.uuidString, "kind": "live_stream"]
                } catch { return ["error": "Unavailable"] }
            })]
    }
}

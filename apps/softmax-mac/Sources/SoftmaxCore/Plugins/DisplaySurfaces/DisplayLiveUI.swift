import Foundation
import CoreFoundation

/// JSON objects remain encoded across actor boundaries; no executable strings enter the update RPC.
public struct DisplayUIState: Equatable, Sendable {
    public static let maxBytes = 32 * 1024
    public let json: String
    public init(_ object: [String: Any]) throws {
        guard JSONSerialization.isValidJSONObject(object) else { throw DisplaySurfaceError.invalidText }
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        guard data.count <= Self.maxBytes else { throw DisplaySurfaceError.invalidText }
        json = String(decoding: data, as: UTF8.self)
    }
    public var object: [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] ?? [:]
    }
    /// Shallow object patch: null removes a key. Omitted keys are preserved.
    public func patching(_ patch: DisplayUIState) throws -> DisplayUIState {
        var result = object
        for (key, value) in patch.object {
            if value is NSNull { result.removeValue(forKey: key) } else { result[key] = value }
        }
        return try DisplayUIState(result)
    }
}

public struct DisplayLiveUI: Equatable, Sendable {
    public static let maxHTMLBytes = 128 * 1024
    public let html: String
    public var state: DisplayUIState
    public init(html: String, state: DisplayUIState) { self.html = html; self.state = state }
    public func validate() throws {
        guard !html.isEmpty, html.utf8.count <= Self.maxHTMLBytes else { throw DisplaySurfaceError.invalidText }
    }
}

/// An observation, never an instruction or authorization to execute a tool.
public struct DisplayUIEvent: Equatable, Sendable {
    public let name: String
    public let payload: DisplayUIState
    public init(name: String, payload: DisplayUIState) throws {
        guard (1...64).contains(name.utf8.count), name.utf8.allSatisfy({
            (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 95 || $0 == 45
        }), payload.json.utf8.count <= 4096 else { throw DisplaySurfaceError.invalidText }
        self.name = name; self.payload = payload
    }
}

extension DisplaySurfaceManager {
    public func updateUI(_ id: SurfaceID, state: DisplayUIState, patch: Bool = false) throws -> Bool {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .liveUI(var ui) = surfaces[index].content else { return false }
        ui.state = try patch ? ui.state.patching(state) : state
        guard windows[id]?.updateUI(ui.state) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .liveUI(ui))
        return true
    }
}

extension DisplayTools {
    nonisolated static let uiToolNames = ["display.show_ui", "display.update_ui"]
    var uiTools: [PluginTool] {
        let object: [String: Any] = ["type": "object", "additionalProperties": true]
        return [
            PluginTool(name: "display.show_ui",
                description: "Show an offline interactive HTML/CSS/JS/SVG/Canvas UI (128 KiB HTML, 32 KiB JSON state). No network, files, storage, popups or native APIs. window.softmax.state holds state; softmax:state notifies updates; window.softmax.emit(event,payload) sends an untrusted observation (event 1-64 ASCII letters/digits/_/-, payload object <=4 KiB). Use responsive layout and --softmax-text-size, --softmax-background, --softmax-foreground CSS variables. Optional title.",
                properties: ["html": PluginTool.string(DisplayLiveUI.maxHTMLBytes), "state": object,
                             "title": PluginTool.string(AgentToolArguments.maxTitleBytes)], required: ["html"],
                perform: { args in
                    guard Set(args.keys).isSubset(of: ["html", "state", "title"]), let html = args["html"] as? String,
                          args["state"] == nil || args["state"] is [String: Any],
                          args["title"] == nil || args["title"] is String else { throw AgentToolArguments.Failure.invalid }
                    let title = args["title"] as? String ?? "Interactive UI"
                    guard title.utf8.count <= AgentToolArguments.maxTitleBytes else { throw AgentToolArguments.Failure.invalid }
                    let ui = DisplayLiveUI(html: html, state: try DisplayUIState(args["state"] as? [String: Any] ?? [:]))
                    do {
                        let id = try self.surfaces.open(.liveUI(ui), title: Self.titlePrefix + title)
                        self.prune(); self.opened.append(id)
                        return ["id": id.uuidString, "kind": "liveUI"]
                    } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
                }),
            PluginTool(name: "display.update_ui",
                description: "Replace an owned UI's JSON state without reloading. patch=true shallow-merges keys (null deletes); otherwise replaces. 32 KiB maximum resulting state. UI receives softmax:state. id and state required.",
                properties: ["id": PluginTool.string(AgentToolArguments.maxIDBytes), "state": object,
                             "patch": ["type": "boolean"]], required: ["id", "state"],
                perform: { args in
                    guard Set(args.keys).isSubset(of: ["id", "state", "patch"]),
                          let raw = args["state"] as? [String: Any], let text = args["id"] as? String,
                          args["patch"] == nil || (args["patch"] as? NSNumber).map({ CFGetTypeID($0) == CFBooleanGetTypeID() }) == true
                    else { throw AgentToolArguments.Failure.invalid }
                    let state = try DisplayUIState(raw)
                    self.prune()
                    guard let id = UUID(uuidString: text), self.opened.contains(id) else { return ["error": "Denied"] }
                    do {
                        guard try self.surfaces.updateUI(id, state: state, patch: args["patch"] as? Bool ?? false)
                        else { return ["error": "Denied"] }
                        return ["id": id.uuidString, "kind": "liveUI"]
                    } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
                })
        ]
    }
}

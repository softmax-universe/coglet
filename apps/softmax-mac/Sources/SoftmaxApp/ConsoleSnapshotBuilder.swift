import Foundation
import SoftmaxCore
import SoftmaxRuntime

/// Projects live read-only `ShellModel` + `RuntimeHost` state into a valid
/// `@coglet/observability-ui` `ObservabilitySnapshot` JSON payload.
/// Never fabricates metrics or triggers lazy subsystem initialization.
@MainActor
enum ConsoleSnapshotBuilder {
    /// Live snapshot scope. It stays the same across runtime generations: the page drops the selection,
    /// camera, folds and rates on a new one, and a runtime start, stop or fault must not do that.
    static let scope = "softmax-mac"
    /// What a memory query has to echo: it changes with the runtime generation.
    static func queryBinding(model: ShellModel) -> String { "softmax-mac/\(model.runtime.generation)" }

    static func build(model: ShellModel, authority: ConsoleOperatorAuthority = .none,
                      inspection: ConsoleInspectionAuthority = .none,
                      patches: [String: [ConsolePatchRecord]] = [:],
                      cohort: ConsoleCohort? = nil) -> [String: Any] {
        let runtime = model.runtime
        let runtimeStatus = mapRuntimeState(runtime.state)

        let runtimeChildren = buildRuntimeChildren(coglets: runtime.coglets, actions: runtime.actions,
                                                   state: runtime.state, errorMessage: runtime.errorMessage,
                                                   now: Date())
        // Read only: the supervisor exists once the app has configured external adapters.
        let surfaces = surfaceGroup(builtIn: buildSurfaceChildren(model: model),
                                    adapters: model.adapterHostSupervisor?.adapters ?? [],
                                    discoveryFailed: model.adapterHostSupervisor?.discoveryFailed == true)

        // First, because they are what a person opens the Console for.
        // Without a connection object nothing says where the hub is.
        let remoteHub = model.hubConnection?.isLocalManaged == false
        let elsewhere = cohort?.projection(remoteHub: remoteHub)
        func measured(_ node: [String: Any]) -> [String: Any] { cohort?.measured(node, remoteHub: remoteHub) ?? node }
        var root: [String: Any] = [
            "id": "softmax",
            "segment": "Softmax",
            "label": "Softmax",
            "kind": "cogent",
            "status": model.attentionMessage != nil ? "attention" : runtimeStatus,
            "subtitle": elsewhere?.summary
                ?? "runtime \(runtime.state.rawValue) · gen \(runtime.generation) · \(runtime.coglets.count) coglets",
            "description": "Local Softmax macOS companion Cogent runtime and surface adapters.",
            "children": (elsewhere?.groups ?? []) + [
                measured([
                    "id": "softmax.runtime",
                    "segment": "Runtime",
                    "label": "Runtime",
                    "kind": "group",
                    "status": runtimeStatus,
                    "subtitle": oneLine(runtime.errorMessage) ?? "cogletd · \(runtime.state.rawValue)",
                    "children": runtimeChildren,
                ]),
                surfaces,
            ],
        ]

        // The status alone says only that something is wrong: ROLE column and details panel say what.
        if let reason = oneLine(model.attentionMessage) {
            root["note"] = reason
            root["description"] = [reason, root["description"] as? String].compactMap { $0 }.joined(separator: " · ")
        }

        let externals: [[String: Any]] = [
            [
                "id": "ext.operator",
                "segment": "Operator",
                "label": "Operator & Menu Bar",
                "kind": "external",
                "status": "healthy",
                "subtitle": "voice · hotkey · commands",
                "description": "Human operator interacting via Menu Bar, Push-to-Talk, and Command Palette.",
            ]
        ]

        // The connection object outlives its link, so its state decides, not its existence.
        // Both reasons are fixed texts of their owners (at most with a startup stage name), so no
        // token, key or path can reach the page. An owner that starts to quote an error must not be shown.
        // A supervisor can outlive a switch to a remote hub, which its failures say nothing about.
        let startFailure = model.hubConnection?.isLocalManaged == true ? model.localHubSupervisor?.startFailure : nil
        let hub = hubNode(model.hubConnection?.state, errorMessage: model.hubConnection?.errorMessage,
                          startFailure: startFailure)
        var hubEntry: [String: Any] = [
            "id": "sub.hub",
            "segment": "CogletHub",
            "label": "Coglet Hub",
            "kind": "substrate",
            "status": hub.status,
            "subtitle": hub.subtitle,
            "description": hub.description,
        ]
        if let note = hub.note { hubEntry["note"] = note }
        let substrates: [[String: Any]] = [
            hubEntry,
            hostNode(permissions: model.permissions, accessibility: model.settingsConsent.accessibility,
                     screenRecording: model.settingsConsent.screenRecording),
        ]

        let isRunning = runtime.state == .running
        var edges = Self.edges(runtimeState: runtime.state, talkState: model.talkState,
                               overlayVisible: model.overlayVisible,
                               needsAttention: model.attentionMessage != nil)

        edges += elsewhere?.edges ?? []

        var annotatedRoot = root
        if !inspection.nodes.isEmpty {
            annotatedRoot = ConsoleInspectionBridge.annotate(root: annotatedRoot, authority: inspection, patches: patches)
        }
        if !authority.nodes.isEmpty {
            annotatedRoot = ConsoleOperatorBridge.annotate(root: annotatedRoot, authority: authority)
        }

        return [
            "scope": Self.scope,
            "queryBinding": Self.queryBinding(model: model),
            "brand": "Softmax",
            "live": isRunning,
            "cloudSignIn": cohort?.cloud == .signedOut,
            "root": annotatedRoot,
            "externals": externals,
            "substrates": substrates.map { measured($0) },
            "edges": edges,
        ]
    }

    static let attentionTextLimit = 240

    /// One line of at most `attentionTextLimit` characters; nil when there is nothing to say.
    private static func oneLine(_ message: String?) -> String? {
        let line = (message ?? "").split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if line.isEmpty { return nil }
        return line.count > attentionTextLimit ? String(line.prefix(attentionTextLimit - 1)) + "…" : line
    }

    /// The app's own wires. `active` animates the wire as a flow, so it is true only where current app
    /// state shows something passing: a running runtime, a connection or an enabled surface is not traffic.
    static func edges(runtimeState: RuntimeState, talkState: AppState, overlayVisible: Bool,
                      needsAttention: Bool) -> [[String: Any]] {
        var edges: [[String: Any]] = [
            edge("e.op.face", "ext.operator", "surface.face", "data", "voice.utterance", active: talkState == .listening, tier: 0),
            edge("e.face.rt", "surface.face", "softmax.runtime", "data", "surface.event", active: false, tier: 0),
            edge("e.rt.face", "softmax.runtime", "surface.face", "data", "speech.speak", active: talkState == .speaking, tier: 1),
            edge("e.rt.browser", "softmax.runtime", "surface.browser", "data", "browser.action", active: false, tier: 1),
            edge("e.rt.screen", "softmax.runtime", "surface.screen", "data", "screen.read", active: false, tier: 1),
            edge("e.rt.overlay", "softmax.runtime", "surface.overlay", "data", "overlay.render", active: overlayVisible, tier: 1),
            edge("e.rt.mcp", "softmax.runtime", "surface.mcp", "data", "mcp.call", active: false, tier: 1),
            edge("e.rt.hub", "softmax.runtime", "sub.hub", "data", "hub.events", active: false, tier: 0),
            edge("e.hub.policy", "sub.hub", "softmax.runtime", "policy", "hub.grants", active: false, tier: 0),
            edge("e.surf.mac", "softmax.surfaces", "sub.macos", "data", "os.ipc", active: false, tier: 0),
        ]
        if runtimeState == .error || needsAttention {
            edges.append(edge("e.rt.exc", "softmax.runtime", "ext.operator", "exceptions", "exception.runtime_attention", active: true, tier: 0))
        }
        return edges
    }

    static func jsonString(model: ShellModel, authority: ConsoleOperatorAuthority = .none,
                           inspection: ConsoleInspectionAuthority = .none,
                           patches: [String: [ConsolePatchRecord]] = [:],
                           cohort: ConsoleCohort? = nil) -> String? {
        let payload = build(model: model, authority: authority, inspection: inspection, patches: patches, cohort: cohort)
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]),
              let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        return text
    }

    static func buildRuntimeChildren(coglets: [InstalledCoglet], actions: [RuntimeAction],
                                     state: RuntimeState, errorMessage: String?, now: Date,
                                     calendar: Calendar = .autoupdatingCurrent) -> [[String: Any]] {
        let reason = oneLine(errorMessage)
        if coglets.isEmpty {
            return [[
                "id": "coglet.host",
                "segment": "Host",
                "label": "Runtime Host",
                "kind": "coglet",
                "status": mapRuntimeState(state),
                "subtitle": reason ?? "state: \(state.rawValue)",
                "description": "Local cogletd runtime supervisor (no coglets currently loaded).",
            ]]
        }

        var seenIds = Set<String>()
        return coglets.enumerated().map { index, coglet in
            let rawId = coglet.id.trimmingCharacters(in: .whitespacesAndNewlines)
            let baseId = rawId.isEmpty ? "unnamed-\(index)" : rawId
            var nodeId = "coglet.\(baseId)"
            var suffix = 2
            while seenIds.contains(nodeId) {
                nodeId = "coglet.\(baseId)-\(suffix)"
                suffix += 1
            }
            seenIds.insert(nodeId)

            let shortLabel = shortCogletName(baseId)
            let ownedActions = actions.filter { $0.owner == coglet.id }
            // Array order is newest first.
            let events: [[String: Any]] = ownedActions.suffix(20).reversed().map { act in
                var summary = act.text ?? "Observed \(act.capability) action"
                var payload = "id=\(act.id) · final=\(act.final)"
                if let code = act.errorCode {
                    // A string outside the fixed list could be an error text, so it is not shown.
                    let reason = failureReasons[code]
                    summary = "Not completed: \(reason ?? "unknown reason") · \(summary)"
                    if reason != nil { payload += " · error=\(code)" }
                }
                var event: [String: Any] = [
                    "kind": act.errorCode == nil ? "signal" : "exception",
                    "type": act.capability,
                    "source": "Softmax.Runtime.\(shortLabel)",
                    "summary": summary,
                    "payload": payload,
                ]
                // No time is claimed for an action that was never stamped.
                if let observed = act.observedAt {
                    event["ts"] = eventTime(observed, now: now, calendar: calendar)
                    // Whole minutes, so an unchanged list gives the same snapshot until a minute passes.
                    event["ageMin"] = max(0, (now.timeIntervalSince(observed) / 60).rounded(.down))
                }
                return event
            }

            var node: [String: Any] = [
                "id": nodeId,
                "segment": sanitizeSegment(shortLabel),
                "label": shortLabel,
                "kind": "coglet",
                "status": mapRuntimeState(coglet.status),
                "subtitle": "v\(coglet.version) · \(coglet.status.rawValue)",
                "description": "Installed coglet \(baseId) (version \(coglet.version)).",
                "telemetry": [
                    "metrics": [] as [[String: Any]],
                    "events": events,
                    "logs": [] as [[String: Any]],
                ] as [String: Any],
            ]

            // The fault is the runtime's, so each failed coglet carries the runtime's reason.
            if coglet.status == .error, let reason {
                node["note"] = reason
                node["description"] = describe("Installed coglet \(baseId) (version \(coglet.version)).", reason: reason)
            }

            let observedCaps = Array(Set(ownedActions.map(\.capability))).sorted()
            if !observedCaps.isEmpty {
                node["ioContract"] = [
                    "envelope": "Surface 0.2 CBOR · observed actions",
                    "requests": [] as [[String: Any]],
                    "responses": observedCaps.map { cap in
                        [
                            "name": cap,
                            "to": "Softmax.Surfaces",
                            "schema": "{ capability: \"\(cap)\", epoch: u64 }",
                        ]
                    },
                    "alarms": [] as [[String: Any]],
                ] as [String: Any]
            }
            return node
        }
    }

    /// The Surface error codes, in plain words.
    private static let failureReasons = [
        "cancelled": "cancelled",
        "conflict": "conflicts with other output",
        "deadline_exceeded": "deadline passed",
        "internal": "internal error",
        "invalid_argument": "invalid argument",
        "not_found": "target not found",
        "permission_denied": "permission denied",
        "resource_exhausted": "limit reached",
        "unavailable": "not available",
        "unsupported": "not supported",
    ]

    /// The time of day, with the date if that was not today.
    private static func eventTime(_ date: Date, now: Date, calendar: Calendar) -> String {
        let day: Date.FormatStyle.DateStyle = calendar.isDate(date, inSameDayAs: now) ? .omitted : .abbreviated
        return date.formatted(Date.FormatStyle(date: day, time: .shortened,
                                               locale: calendar.locale ?? .autoupdatingCurrent,
                                               calendar: calendar, timeZone: calendar.timeZone))
    }

    /// The status follows push-to-talk alone; Accessibility and Screen Recording are only information.
    static func hostNode(permissions: PermissionSnapshot, accessibility: String,
                         screenRecording: String) -> [String: Any] {
        func readable(_ permission: GuidedPermission, _ status: PermissionStatus) -> String {
            "\(permission.title): \(status.displayLabel)"
        }
        let pushToTalk: [(GuidedPermission, PermissionStatus)] = [
            (.microphone, permissions.microphone), (.inputMonitoring, permissions.inputMonitoring),
        ]
        let information = [
            readable(.accessibility, PermissionStatus(rawValue: accessibility) ?? .unknown),
            readable(.screenRecording, PermissionStatus(rawValue: screenRecording) ?? .unknown),
        ].joined(separator: " · ")
        var node: [String: Any] = [
            "id": "sub.macos",
            "segment": "MacOS",
            "label": "macOS Host",
            "kind": "substrate",
            "status": permissions.canUseGlobalPushToTalk ? "healthy" : "attention",
            "subtitle": pushToTalk.map { readable($0.0, $0.1) }.joined(separator: " · "),
            "description": information,
        ]
        let missing = pushToTalk.filter { $0.1 != .granted }.map { $0.0.title }
        if !missing.isEmpty {
            // Names first: a narrow ROLE column cuts the end of the sentence.
            let pronoun = missing.count == 1 ? "it" : "them"
            let reason = "Missing \(missing.joined(separator: " and ")): push-to-talk does not work without "
                + "\(pronoun); grant \(pronoun) in System Settings > Privacy & Security."
            node["note"] = reason
            node["description"] = "\(reason) \(information)"
        }
        return node
    }

    /// Capture needs both the app's opt-in and the macOS permission; neither implies the other.
    static func screenNode(captureEnabled: Bool, permission: String) -> (status: String, subtitle: String) {
        let label = (PermissionStatus(rawValue: permission) ?? .unknown).displayLabel
        return (captureEnabled && permission == "granted" ? "healthy" : "idle",
                "capture \(captureEnabled ? "on" : "off") · permission: \(label)")
    }

    private static func buildSurfaceChildren(model: ShellModel) -> [[String: Any]] {
        let screen = screenNode(captureEnabled: model.screenCaptureEnabled,
                                permission: model.settingsConsent.screenRecording)
        let mcpReason = oneLine(model.mcpSettings.status)
        let mcpFailure = oneLine(model.mcpSettings.failure)
        var mcp: [String: Any] = [
            "id": "surface.mcp",
            "segment": "MCP",
            "label": "MCP Host",
            "kind": "coglet",
            "status": mcpFailure != nil ? "error" : model.mcpSettings.enabled ? "healthy" : "idle",
            "subtitle": mcpReason ?? (model.mcpSettings.enabled ? "enabled" : "disabled"),
            "description": describe("Sandboxed SoftmaxMCPHost adapter.", reason: mcpReason),
        ]
        if let mcpFailure { mcp["note"] = mcpFailure }
        let voiceNotice = model.voiceRouteNotice
        let faceWhat = "Voice capture, playback, and Babybear expression surface."
        var face: [String: Any] = [
            "id": "surface.face",
            "segment": "Face",
            "label": "Face & Voice",
            "kind": "coglet",
            "status": faceStatus(model.talkState),
            "subtitle": "\(model.voiceRouteLabel) · \(model.talkState.rawValue)",
            // The notice is a full sentence, so no separator sign follows it.
            "description": voiceNotice.map { "\($0) \(faceWhat)" } ?? faceWhat,
        ]
        if let voiceNotice { face["note"] = voiceNotice }
        let browserWhat = "Authenticated browser extension surface bridge."
        var browser: [String: Any] = [
            "id": "surface.browser",
            "segment": "Browser",
            "label": "Browser Bridge",
            "kind": "coglet",
            "status": model.browserBridgeActive ? "running" : "idle",
            "subtitle": model.browserBridgeStatusLabel,
            "description": browserWhat,
        ]
        // A fixed text: the service's own message may quote an error, so it stays in Settings.
        if model.browserBridgeFailed {
            let reason = "The browser bridge could not start, so no extension can connect."
            browser["status"] = "attention"
            browser["note"] = reason
            browser["description"] = describe(browserWhat, reason: reason)
        }
        return [
            face,
            browser,
            [
                "id": "surface.screen",
                "segment": "Screen",
                "label": "Screen Awareness",
                "kind": "coglet",
                "status": screen.status,
                "subtitle": screen.subtitle,
                "description": "Opt-in screen perception surface with Softmax window exclusion.",
            ],
            [
                "id": "surface.overlay",
                "segment": "Overlay",
                "label": "Visual Overlay",
                "kind": "coglet",
                "status": model.overlayVisible ? "running" : "idle",
                "subtitle": model.overlayVisible ? "visible" : "hidden",
                "description": "Isolated sketch/figure overlay surface.",
            ],
            mcp,
        ]
    }

    /// The built-in surfaces and one node for each external adapter. An installation that could not be
    /// loaded has no adapter entry, so the group itself has to say that one is missing.
    static func surfaceGroup(builtIn: [[String: Any]], adapters: [AdapterHostSupervisor.Adapter],
                             discoveryFailed: Bool) -> [String: Any] {
        var group: [String: Any] = [
            "id": "softmax.surfaces",
            "segment": "Surfaces",
            "label": "Surfaces",
            "kind": "group",
            "status": discoveryFailed ? "attention" : "healthy",
            "subtitle": "Local macOS surface adapters",
            "children": builtIn + adapters.map { adapterNode($0) },
        ]
        if discoveryFailed {
            let reason = "An installed adapter could not be loaded."
            group["note"] = reason
            group["description"] = reason
        }
        return group
    }

    /// Takes only the manifest's id and name: its paths, arguments and environment stay out of the page.
    private static func adapterNode(_ adapter: AdapterHostSupervisor.Adapter) -> [String: Any] {
        // The supervisor keeps `failed` after an adapter is switched off, so the switch is read first.
        let state: (status: String, subtitle: String, reason: String?)
        if !adapter.enabled {
            state = ("idle", "switched off", nil)
        } else if adapter.failed {
            state = ("error", "failed · retrying", "The adapter stopped or could not start.")
        } else if adapter.running {
            state = ("running", "running", nil)
        } else {
            state = ("idle", "not running", nil)
        }
        var node: [String: Any] = [
            "id": "surface.adapter.\(adapter.id)",
            // A dot separates address segments. An adapter id may hold dots but never `~`, so this
            // stays unique, and the prefix keeps it apart from the built-in surfaces.
            "segment": "Adapter-" + adapter.id.replacingOccurrences(of: ".", with: "~"),
            "label": oneLine(adapter.manifest.name) ?? adapter.id,
            "kind": "coglet",
            "status": state.status,
            "subtitle": state.subtitle,
            "description": describe("Separately installed external adapter.", reason: state.reason),
        ]
        if let reason = state.reason { node["note"] = reason }
        return node
    }

    private static func edge(_ id: String, _ source: String, _ target: String, _ stream: String,
                             _ label: String, active: Bool, tier: Int) -> [String: Any] {
        [
            "id": id,
            "source": source,
            "target": target,
            "stream": stream,
            "label": label,
            "active": active,
            "tier": tier,
        ]
    }

    /// The details panel shows only the description, so it has to carry the reason too.
    private static func describe(_ what: String, reason: String?) -> String {
        [reason, what].compactMap { $0 }.joined(separator: " · ")
    }

    /// A `nil` state means the app has no hub connection object at all. `startFailure` says that the
    /// bundled hub keeps failing to start; it explains more than what the connection to it ran into.
    private static func hubNode(_ state: HubConnectionState?, errorMessage: String?, startFailure: String?)
        -> (status: String, subtitle: String, description: String, note: String?) {
        let reason = startFailure ?? oneLine(errorMessage)
        // Offline with a reason is a failure, which must not look idle or be hidden by "Active only".
        let failure = startFailure ?? (state == .offline ? reason : nil)
        let node: (status: String, word: String)
        switch state {
        case .connected: node = ("healthy", "connected")
        case .connecting: node = ("idle", "connecting")
        case .offline: node = (failure == nil ? "idle" : "attention", "offline")
        case nil: node = ("idle", "not started")
        }
        return (startFailure == nil ? node.status : "attention",
                oneLine([node.word, reason].compactMap { $0 }.joined(separator: " · ")) ?? node.word,
                describe("Managed Coglet router & peering hub connection.", reason: reason), failure)
    }

    /// Only a voice turn in progress is `running`.
    private static func faceStatus(_ state: AppState) -> String {
        switch state {
        case .listening, .thinking, .speaking: return "running"
        case .idle: return "healthy"
        case .onboarding, .offline: return "idle"
        case .error: return "error"
        }
    }

    private static func mapRuntimeState(_ state: RuntimeState) -> String {
        switch state {
        case .running: return "running"
        case .stopped: return "stopped"
        case .error: return "error"
        }
    }

    private static func shortCogletName(_ id: String) -> String {
        if id.hasPrefix("coglet:"), id.count > 19 {
            return String(id.dropFirst(7).prefix(12))
        }
        return id
    }

    private static func sanitizeSegment(_ raw: String) -> String {
        let cleaned = raw.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) || $0 == "_" }
        let str = String(String.UnicodeScalarView(cleaned))
        return str.isEmpty ? "Coglet" : str
    }
}

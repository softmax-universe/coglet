import Foundation
import CogletTypes
import CogletSurface
import SoftmaxCore
import SoftmaxRuntime

@MainActor extension ShellModel {
    /// Serializes normalized observations onto the actual installed Face SDK
    /// session. Missing operations/grants return unavailable, never a direct
    /// tool executor or a fabricated success acknowledgement.
    func deliverRealtimeEvent(_ event: SpeechSessionEvent) {
        guard !testing, let voice = realtimeVoice else { return }
        let generation = runtime.generation
        let sessionGeneration = voice.session.incarnation
        let previous = realtimeEventDelivery
        realtimeEventDelivery = Task { [weak self, weak voice] in
            await previous?.value
            guard let self, let voice, voice.session.incarnation == sessionGeneration,
                  runtime.generation == generation else { return }
            let accepted = await runtime.submitSpeechObservation(kind: event.kind, payload: event.runtimePayload(preferredRoute: voice.session.manager.preferred), providerGeneration: sessionGeneration.uuidString, generation: generation)
            guard voice.session.incarnation == sessionGeneration, runtime.generation == generation else { return }
            if accepted { paceRealtimeOverlay(event) }
            if !accepted, case .toolCall(_, let call, _, _) = event {
                _ = voice.session.toolResult(call: call, status: "failed", value: ["code": "unavailable",
                    "message": "The installed Face runtime has no authorized tool route."])
            }
        }
    }
    /// Local playback metadata only: this neither captures a screen nor grants
    /// an overlay action. Those still require their installed SDK adapters.
    private func paceRealtimeOverlay(_ event: SpeechSessionEvent) {
        switch event {
        case .position(let stream, let item, let played, let position, let state):
            guard let state = OverlaySpeechPlaybackState(rawValue: state), played >= 0, position >= 0 else { return }
            overlayAdapter.receiveSpeechPosition(.init(stream: stream, chunk: 0, item: item,
                playedMS: UInt64(played), positionMS: UInt64(position), state: state))
        case .bargeIn(let utterance, let stream, let item, let played, let position, let reflex):
            guard let reflex = OverlaySpeechBargeInReflex(rawValue: reflex), played >= 0, position >= 0 else { return }
            overlayAdapter.receiveSpeechBargeIn(.init(utterance: utterance, stream: stream, item: item,
                playedMS: UInt64(played), positionMS: UInt64(position), reflex: reflex))
        default: break
        }
    }
    func deliverRealtimeSessionClosed(_ id: String, incarnation: UUID) {
        let generation = runtime.generation, previous = realtimeEventDelivery
        realtimeEventDelivery = Task { [weak self] in
            await previous?.value
            guard let self, runtime.generation == generation else { return }
            _ = await runtime.submitSpeechObservation(kind: "interaction.session_closed",
                payload: .record([("session", .text(id))]), providerGeneration: incarnation.uuidString, generation: generation)
        }
    }
    func fenceRealtimeGeneration(_ incarnation: UUID) {
        let generation = runtime.generation, previous = realtimeEventDelivery
        realtimeEventDelivery = Task { [weak self] in
            await previous?.value
            await self?.runtime.fenceSpeech(providerGeneration: incarnation.uuidString, generation: generation)
        }
    }
    /// Only SDK-admitted actions reach this method via RuntimeHost.onAction.
    func performRealtimeAction(_ action: RuntimeAction) -> Bool {
        if action.capability == "speech.session_open" {
            guard let voice = realtimeVoice, case .text(let id)? = action.arguments["session"],
                  case .text(let route)? = action.arguments["route"] else { runtime.complete(action, error: "unavailable"); return true }
            voice.session.openSpeechSession(id: id, route: route) { [weak self] accepted in
                self?.runtime.complete(action, error: accepted ? nil : "unavailable")
            }
            return true
        }
        if action.capability == "interaction.inject_context" {
            guard let voice = realtimeVoice, case .text(let id)? = action.arguments["session"],
                  voice.session.admittedSession == id else { runtime.complete(action, error: "not_found"); return true }
            guard case .text(let event)? = action.arguments["event_id"],
                  case .text(let text)? = action.arguments["summary"],
                  case .text(let urgency)? = action.arguments["urgency"],
                  let mode = RealtimeInjectionMode(rawValue: urgency) else {
                runtime.complete(action, error: "invalid_argument"); return true
            }
            let accepted = voice.session.injectContext(session: id, eventID: event, text: text, mode: mode)
            runtime.complete(action, error: accepted ? nil : "unavailable"); return true
        }
        if action.capability == "speech.session_close" {
            let accepted: Bool
            if case .text(let id)? = action.arguments["session"] { accepted = realtimeVoice?.session.closeSpeechSession(id: id) ?? false }
            else { accepted = false }
            runtime.complete(action, error: accepted ? nil : "not_found"); return true
        }
        guard action.capability == "speech.tool_result" || action.capability == "speech.work_result" else { return false }
        guard let voice = realtimeVoice, case .text(let call)? = action.arguments["call"] else {
            runtime.complete(action, error: "not_found"); return true
        }
        let accepted: Bool
        let value = action.arguments["value"]?.runtimeJSON as? [String: Any] ?? [:]
        if action.capability == "speech.tool_result" {
            let ok = action.arguments["ok"] == .boolean(true)
            accepted = voice.session.toolResult(call: call, status: ok ? "started" : "failed", value: value)
        } else {
            guard action.speechProviderGeneration == voice.session.incarnation.uuidString else {
                runtime.complete(action, error: "not_found"); return true
            }
            guard case .text(let status)? = action.arguments["status"], ["succeeded", "failed"].contains(status) else {
                runtime.complete(action, error: "invalid_argument"); return true
            }
            accepted = voice.session.workResult(call: call, status: status, value: value)
        }
        runtime.complete(action, error: accepted ? nil : "not_found")
        return true
    }
}

extension SpeechSessionEvent {
    var runtimePayload: CBORValue { runtimePayload(preferredRoute: nil) }

    /// `speech.start` carries the user-selected cloud route (Settings > Voice & Shortcuts)
    /// so the installed Face runtime admits that route instead of the static
    /// `/code/face/realtime.json` default. Non-cloud routes omit the field.
    func runtimePayload(preferredRoute: VoiceRoute?) -> CBORValue {
        func n(_ value: Int) -> CBORValue { .unsigned(UInt64(max(0, value))) }
        switch self {
        case .start(let id, let position):
            var fields: [(String, CBORValue)] = [("utterance", .text(id)), ("position_ms", n(position))]
            if let route = preferredRoute, route == .openaiRealtime || route == .geminiLive {
                fields.append(("route", .text(route.rawValue)))
            }
            return .record(fields)
        case .partial(let id, let revision, let text):
            return .record([("utterance", .text(id)), ("revision", n(revision)), ("text", .text(text))])
        case .end(let id, let revision, let text, let position):
            return .record([("utterance", .text(id)), ("revision", n(revision)), ("text", .text(text)), ("position_ms", n(position))])
        case .position(let stream, let item, let played, let position, let state):
            return .record([("stream", .text(stream)), ("chunk", n(0)), ("item", .text(item)), ("played_ms", n(played)), ("position_ms", n(position)), ("state", .text(state))])
        case .bargeIn(let id, let stream, let item, let played, let position, let reflex):
            return .record([("utterance", .text(id)), ("stream", .text(stream)), ("item", .text(item)), ("played_ms", n(played)), ("position_ms", n(position)), ("reflex", .text(reflex))])
        case .toolCall(let session, let call, let name, let arguments):
            return .record([("session", .text(session)), ("call", .text(call)), ("name", .text(name)),
                ("arguments", .record(arguments.map { ($0.key, .text($0.value)) }))])
        }
    }
}
private extension CBORValue {
    var runtimeJSON: Any {
        switch self {
        case .text(let s): return s
        case .unsigned(let n): return n
        case .negative(let n): return n
        case .boolean(let b): return b
        case .null: return NSNull()
        case .array(let values): return values.map(\.runtimeJSON)
        case .map(let entries): return entries.reduce(into: [String: Any]()) { $0[$1.key] = $1.value.runtimeJSON }
        }
    }
}

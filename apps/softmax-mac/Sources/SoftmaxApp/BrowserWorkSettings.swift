import AppKit
import SwiftUI
import LocalAuthentication
import SoftmaxCore
import SoftmaxRuntime
import SoftmaxAppSurface
import CogletTypes

/// Finite native selection, not installation or authority. The existing signed
/// Store pair and independently enrolled S4a connection are still mandatory.
/// No URLs, argv, app adapter, or provider message can invoke this owner.
@MainActor final class BrowserWorkSettingsOwner: ObservableObject, RealtimeNativeMedia {
    @Published private(set) var status = "Off — browser work requires an independently installed signed pair"
    @Published private(set) var execution: [String] = []
    @Published private(set) var disclosure: [String] = []
    @Published private(set) var selected = false
    @Published private(set) var busy = false
    private weak var shell: ShellModel?
    private let session: RealtimeVoiceSession
    private let browser = BrowserSurfaceOwner()
    private var config: URL?
    private var consumer: URL?
    private var receiverConfig: URL?
    private var epoch = UUID()
    private var runtimeGeneration: UInt64?
    private var providerGeneration: String?
    private var consumed = false
    /// Provider route of the last start refused for its credential, never the secret.
    private var rejectedRoute: String?
    private var pump: Task<Void, Never>?
    private var authentication: LAContext?
    private enum Input { case media(RealtimeNativeCommand), observation(SpeechSessionEvent) }
    private lazy var fifo = NativeRealtimeFIFO<Input>(fence: { [weak self] in self?.fence() })

    init(shell: ShellModel, session: RealtimeVoiceSession) { self.shell = shell; self.session = session }

    func select(remoteReceiver: Bool = false) {
        guard !busy, !selected, let shell, !shell.testing, !shell.runtime.isTerminating,
              shell.ptt.state == .idle else { return }
        session.clearNativeMedia() // retire the preceding selection before minting this epoch
        // Explicit selection cannot create signed registrations or grants.
        let panel = NSOpenPanel(); panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
        panel.message = "Select the existing signed browser owner's private configuration. This does not install or authorize it."
        guard panel.runModal() == .OK, let config = panel.url else { return }
        var receiverConfig: URL?
        if remoteReceiver {
            panel.message = "Select the existing receiver’s private router service configuration."
            guard panel.runModal() == .OK, let receiver = panel.url else { return }
            receiverConfig = receiver
        }
        let directory = NSOpenPanel(); directory.canChooseDirectories = true; directory.canChooseFiles = false
        directory.allowsMultipleSelection = false
        directory.message = "Select the independently provisioned browser-work runtime directory. Existing histories are never reset."
        guard directory.runModal() == .OK, let consumer = directory.url else { return }
        let current = UUID(); epoch = current; busy = true; rejectedRoute = nil
        Task { [weak self] in
            guard let self else { return }
            defer { if epoch == current { busy = false; authentication = nil } }
            do {
                let context = LAContext(); authentication = context
                guard try await context.evaluatePolicy(.deviceOwnerAuthentication,
                    localizedReason: "Select the installed browser pair for one finite voice session; execution and disclosure require separate decisions"),
                      epoch == current, !shell.runtime.isTerminating, shell.ptt.state == .idle else { return }
                _ = try shell.browserService.authenticatedRuntimeLease()
                self.receiverConfig = receiverConfig
                self.config = config; self.consumer = consumer; selected = true; consumed = false
                fifo = NativeRealtimeFIFO<Input>(fence: { [weak self] in self?.fence() })
                session.selectNativeMedia(retire: { [weak self] in self?.retire() }) { [weak self] token, id in
                    guard let self else { throw HubError.unavailable }
                    return try await start(token: token, id: id, epoch: current)
                }
                status = "Selected — next push-to-talk starts one original session (maximum 30 seconds, no renewal)"
            } catch { if epoch == current { status = "Off — authenticated browser selection refused" } }
        }
    }

    private func start(token: EphemeralRealtimeToken, id: String, epoch expected: UUID) async throws -> any RealtimeNativeMedia {
        guard epoch == expected, selected, !consumed, let shell, let config, let consumer,
              RealtimeNativeEndpoint.accepts(token),
              token.expiresAt.timeIntervalSinceNow > 30, !Task.isCancelled else { throw HubError.unavailable }
        consumed = true
        let lease = try shell.browserService.authenticatedRuntimeLease()
        await shell.runtime.stop()
        guard epoch == expected, selected, lease.isCurrent, !shell.runtime.isTerminating else { throw HubError.unavailable }
        let route = token.route == .openaiRealtime ? "openai" : "gemini"
        let result = await shell.runtime.startInstalledBrowser(configURL: config, browserDirectory: consumer, receiverConfigURL: receiverConfig,
            bootstrap: .init(provider: route,
                             token: token.token, model: token.model, session: id)) { [self] mailbox in
                guard epoch == expected, selected, lease.isCurrent, !Task.isCancelled else { throw HubError.unavailable }
                try browser.attach(mailbox: mailbox, adapter: shell.browserService.adapter, authenticated: lease)
            }
        startFinished(result, route: route, epoch: expected)
        guard epoch == expected, selected, lease.isCurrent, shell.runtime.state == .running else {
            if epoch == expected { browser.detach() }; throw HubError.unavailable
        }
        runtimeGeneration = shell.runtime.generation; providerGeneration = session.incarnation.uuidString
        status = "Running — execution and provider disclosure are independently off until approved for the exact request"
        pump = Task { [weak self] in await self?.run(epoch: expected) }
        return RealtimeNativeMediaLease(current: { [weak self] in self?.epoch == expected },
            send: { [weak self] in self?.enqueue($0) }, fence: { [weak self] in self?.retire() })
    }

    func startFinished(_ result: RuntimeBrowserStartResult, route: String, epoch expected: UUID) {
        // The child's exit may already have retired this selection; never overwrite a newer one.
        guard result == .credentialRejected, epoch == expected || (!selected && !busy) else { return }
        rejectedRoute = route; status = retiredStatus
    }
    private var retiredStatus: String {
        guard let rejectedRoute else { return "Off — original browser session retired; explicit selection required" }
        return "Off — credential_rejected: the \(rejectedRoute) provider refused the session credential; explicit selection required"
    }

    func enqueue(_ command: RealtimeNativeCommand) {
        let bytes: Int
        switch command { case .audio(let data): bytes = data.count
        case .setup(let model, let instructions): bytes = model.utf8.count + instructions.utf8.count
        default: bytes = 1 }
        _ = fifo.append(.media(command), bytes: bytes)
    }
    func observe(_ event: SpeechSessionEvent) {
        // Account encoded observation size, including private transcript text.
        let bytes = (try? CogletTypes.CBORCodec.encodeProfile(event.runtimePayload).count) ?? 1_048_577
        _ = fifo.append(.observation(event), bytes: bytes)
    }
    private func run(epoch expected: UUID) async {
        guard let shell, let generation = runtimeGeneration, let providerGeneration else { retire(); return }
        var ticks = 0
        do {
            while epoch == expected, selected, !fifo.retired {
                guard shell.runtime.generation == generation, shell.runtime.state == .running else { throw HubError.unavailable }
                try await fifo.drain { [session] input in
                    switch input {
                    case .media(let command):
                        let media: RuntimeBrowserMediaCommand
                        switch command {
                        case .setup(let model, let instructions): media = .setup(model: model, instructions: instructions, voice: nil)
                        case .begin: media = .begin
                        case .audio(let data): media = .audio(pcm16: data)
                        case .commit: media = .commit
                        }
                        try await shell.runtime.sendBrowserMedia(media, generation: generation)
                    case .observation(let event):
                        guard await shell.runtime.submitSpeechObservation(kind: event.kind, payload: event.runtimePayload,
                            providerGeneration: providerGeneration, generation: generation) else { throw HubError.unavailable }
                    }
                    // Retain the session in this invocation, not a successor.
                    _ = session
                }
                guard !fifo.retired, epoch == expected else { return }
                // One original message at a time; its SDK observations MUST
                // finish before receiving another original call-bearing message.
                if let text = try await shell.runtime.receiveBrowserMedia(generation: generation) {
                    guard epoch == expected, !fifo.retired else { return }
                    session.receiveNative(text)
                    continue
                }
                ticks += 1
                if ticks % 10 == 0 {
                    let pending = try await shell.runtime.pendingBrowserDecisions(generation: generation)
                    guard epoch == expected, !fifo.retired else { return }
                    execution = pending.execution; disclosure = pending.disclosure
                }
                try await Task.sleep(for: .milliseconds(10))
            }
        } catch { if epoch == expected { retire() } }
    }
    func decide(_ decision: RuntimeBrowserDecision, request: String, allow: Bool) {
        guard !busy, selected, let shell, let generation = runtimeGeneration,
              (decision == .execution ? execution : disclosure).contains(request) else { return }
        busy = true; let current = epoch
        Task { [weak self] in
            guard let self else { return }
            defer { if epoch == current { busy = false } }
            do {
                // Exact request only; Store reconstructs all authority metadata.
                try await shell.runtime.decideBrowser(decision, request: request, allow: allow, generation: generation)
                guard epoch == current else { return }
                execution.removeAll { $0 == request }; disclosure.removeAll { $0 == request }
            } catch { if epoch == current { retire() } } // uncertain acknowledgment is never retried
        }
    }
    private func fence() {
        shell?.runtime.fenceInstalledBrowser() // includes a child not yet attached to our mailbox
        browser.detach() // synchronously retire mailbox and reap original child
        pump?.cancel(); pump = nil; execution = []; disclosure = []; selected = false
        authentication?.invalidate(); authentication = nil
        status = retiredStatus
    }
    func retire() {
        epoch = UUID(); busy = false; fifo.retire(); fence()
        config = nil; consumer = nil; receiverConfig = nil; runtimeGeneration = nil; providerGeneration = nil
    }
    func disable() { retire(); session.clearNativeMedia() }
}

struct BrowserPreviewTokens: RealtimeTokenSource {
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken { throw HubError.unavailable }
}

/// Render the same registered controls in previews without enabling any owner,
/// socket, token, manifest, or authentication side effects.
struct BrowserWorkSettingsView: View {
    @StateObject private var owner: BrowserWorkSettingsOwner
    let shell: ShellModel
    init(shell: ShellModel) {
        self.shell = shell
        _owner = StateObject(wrappedValue: shell.realtimeVoice?.browserWork ??
            BrowserWorkSettingsOwner(shell: shell, session: RealtimeVoiceSession(manager:
                RealtimeSessionManager(preferred: .text, tokens: BrowserPreviewTokens()))))
    }
    var body: some View {
        BrowserWorkControls(owner: owner, registry: shell.appControls, failure: shell.appControlFailure)
            .disabled(shell.testing)
    }
}

struct BrowserWorkControls: View {
    @ObservedObject var owner: BrowserWorkSettingsOwner
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Finite Face browser work").modifier(SettingsRowText()).fontWeight(.semibold)
            Text(owner.status).modifier(SettingsRowText())
            HStack {
                Button("Select installed browser pair…") { owner.select() }
                    .disabled(owner.selected || owner.busy)
                    .nativeBrowserSetting(id: "settings.connectedapps.work.select", registry: registry,
                        role: "button", label: "Select installed browser pair", verbs: ["press"], failure: failure)
                Button("Select existing remote receiver…") { owner.select(remoteReceiver: true) }
                    .disabled(owner.selected || owner.busy)
                    .nativeBrowserSetting(id: "settings.connectedapps.work.select_remote", registry: registry,
                        role: "button", label: "Select existing remote receiver", verbs: ["press"], failure: failure)
            }
            Button("Retire browser voice session") { owner.disable() }
                .nativeBrowserSetting(id: "settings.connectedapps.work.retire", registry: registry,
                    role: "button", label: "Retire browser voice session", verbs: ["press"], failure: failure)
            decisions(owner.execution, kind: .execution, name: "execution")
            decisions(owner.disclosure, kind: .disclosure, name: "provider disclosure")
        }.softmaxFont(SoftmaxDesignTokens.fontBody).foregroundStyle(.primary)
    }
    private func decisions(_ requests: [String], kind: RuntimeBrowserDecision, name: String) -> some View {
        ForEach(requests, id: \.self) { request in
            VStack(alignment: .leading) {
                Text("Original request \(request): \(name)").modifier(SettingsRowText())
                HStack {
                    Button("Allow \(name)") { owner.decide(kind, request: request, allow: true) }
                        .nativeBrowserSetting(id: BrowserWorkControlIDs.decision(disclosure: kind == .disclosure, request: request, allow: true), registry: registry,
                            role: "button", label: "Allow \(name)", verbs: ["press"], failure: failure)
                    Button("Deny \(name)") { owner.decide(kind, request: request, allow: false) }
                        .nativeBrowserSetting(id: BrowserWorkControlIDs.decision(disclosure: kind == .disclosure, request: request, allow: false), registry: registry,
                            role: "button", label: "Deny \(name)", verbs: ["press"], failure: failure)
                }.disabled(owner.busy)
            }
        }
    }
}

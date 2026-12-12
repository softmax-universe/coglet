import Foundation
import Combine
import SoftmaxRuntime

extension ShellModel {
    func configureRuntime() {
        guard !testing, !runtime.isTerminating, speechDelivery == nil else { return }
        runtimeSubscription = runtime.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
        runtime.onStopOutput = { [weak self] in self?.faceHost.stopRuntimeOutput() }
        runtime.onHelperFault = { [weak self] in
            self?.ptt.cancel(); self?.mcpSettings.shutdown()
        }
        runtime.onAction = { [weak self] action in
            guard let self else { return }
            if performRealtimeAction(action) { return }
            faceHost.perform(action) { [weak self] error in self?.runtime.complete(action, error: error) }
        }
        Task { await runtime.start() }
        // Explicit attended-acceptance launch only: an operator-appended transcript
        // line takes the same RuntimeHost.submitTranscript path as local speech.
        let launch = ProcessInfo.processInfo.arguments
        if let i = launch.firstIndex(of: "--companion-acceptance-directory"), launch.indices.contains(i + 1) {
            let inbox = AcceptanceTranscriptInbox(directory: URL(fileURLWithPath: launch[i + 1]),
                ready: { [weak self] in self?.runtime.state == .running && self?.runtime.isTerminating == false },
                submit: { [weak self] text in
                    guard let self else { return }
                    await runtime.submitTranscript(text, generation: runtime.generation)
                })
            acceptanceTranscripts = inbox; inbox.start()
        }
        speechDelivery = Task { [weak self] in
            guard let self else { return }
            for await input in ptt.speechInput {
                guard case .utterance(let utterance) = input,
                      ptt.operationID == utterance.operationID, ptt.state == .thinking else { continue }
                realtimeVoice?.submit(utterance)
            }
        }
    }
}

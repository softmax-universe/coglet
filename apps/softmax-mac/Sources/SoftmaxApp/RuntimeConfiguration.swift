import Foundation
import Combine
import SoftmaxRuntime

extension ShellModel {
    func configureRuntime() {
        guard !testing, !runtime.isTerminating, speechDelivery == nil else { return }
        runtimeSubscription = runtime.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
        runtime.onStopOutput = { [weak self] in self?.faceHost.stopRuntimeOutput() }
        runtime.onHelperFault = { [weak self] in
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
            self?.handsFree = false; self?.ptt.cancel(); self?.mcpSettings.shutdown()
=======
            self?.stopHandsFree(); self?.ptt.cancel(); self?.mcpSettings.shutdown()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        }
        runtime.onAction = { [weak self] action in
            guard let self else { return }
            if performRealtimeAction(action) { return }
            faceHost.perform(action) { [weak self] error in self?.runtime.complete(action, error: error) }
        }
        reconcileHubRuntime()
        faceHost.updateFromShell()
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

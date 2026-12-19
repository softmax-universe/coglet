import Foundation
import Combine
import SoftmaxRuntime

extension ShellModel {
    func restartLocalManagedHub() {
        guard !testing, let connection = hubConnection, connection.isLocalManaged,
              let device = connection.deviceID else { return }
        cogentHubSupervisor?.start(device: device)
    }
    func reconcileConversationRuntime() {
        guard !testing, !runtime.isTerminating else { return }
        let previous = runtimeReconcile
        runtimeReconcile = Task { [weak self] in
            await previous?.value
            guard let self, !runtime.isTerminating else { return }
            if hubConnection?.conversationDestination == .local { await runtime.start() }
            else {
                await runtime.stopForConversationHandoff()
            }
        }
    }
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
        reconcileConversationRuntime()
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

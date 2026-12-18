import Foundation
import SoftmaxCore
import SoftmaxRuntime

extension ShellModel {
    func cancelHubConversation() {
        if let turn = faceHost.hubConversation.turn { hubConnection?.conversationCancel(turnID: turn) }
        faceHost.hubConversation.stop()
    }
    /// Pairing is an explicit destination choice. Offline/old paired routers fail
    /// visibly; they must never cause a turn to run locally or be replayed later.
    func deliverConversation(_ text: String, source: ConversationSource, generation: UInt64) async throws {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, text.utf8.count <= 4096 else { throw HubError.unavailable }
        guard let connection = hubConnection, connection.destination != .unknown else { throw HubError.unavailable }
        if connection.conversationDestination == .remote {
            cancelHubConversation()
            let id = UUID().uuidString.lowercased()
            faceHost.hubConversation.begin(id)
            faceHost.hubConversation.onFailure = { [weak self] in self?.recordVoiceTurnFailed("Router conversation stopped.") }
            do { try connection.conversationTurn(text: text, turnID: id, source: source) }
            catch { faceHost.hubConversation.stop(); throw error }
        } else {
            guard await runtime.submitTranscript(text, generation: generation) else { throw HubError.unavailable }
        }
    }
}

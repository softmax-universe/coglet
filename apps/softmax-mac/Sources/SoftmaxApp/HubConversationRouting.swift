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
        // Local voice commands ("run Minecraft") are handled on this Mac and never reach the hub.
        // No match, or no enabled plugin: fall through unchanged.
        if let handled = await voiceCommands.handle(text) {
            recordLocalTurn(text, source: source, reply: handled.result.reply, succeeded: handled.result.succeeded)
            return
        }
        guard let connection = hubConnection, connection.destination != .unknown else { throw HubError.unavailable }
        if connection.conversationDestination == .remote {
            cancelHubConversation()
            let id = UUID().uuidString.lowercased()
            faceHost.hubConversation.begin(id)
            do { try connection.conversationTurn(text: text, turnID: id, source: source, focusSeq: source == .voice ? pttFocusSeq : nil) }
            catch { faceHost.hubConversation.stop(); throw error }
        } else {
            guard await runtime.submitTranscript(text, generation: generation) else { throw HubError.unavailable }
        }
    }
}

@MainActor
public enum ConversationSendCommand {
    public static func run(context: ControlRegistry.EffectContext?,
                           deliver: () async throws -> Void, didDeliver: () -> Void) async throws {
        if let context { try context.perform({}) }
        try await deliver()
        if let context { try context.perform(didDeliver) } else { didDeliver() }
    }
}

import Foundation

/// One operation's authority is the intersection of its caller and backend
/// generations. Keep this scope alive through the operation and close it on
/// exit, so long-lived parent tokens do not retain completed operation hooks.
final class MCPLinkedCancellation {
    let token = MCPCancellationToken()
    private var registrations: [MCPCancellationToken.Registration] = []
    init(_ parents: [MCPCancellationToken]) throws {
        do {
            for parent in parents {
                let child = token
                registrations.append(try parent.register { child.revoke() })
            }
            try token.check()
        } catch {
            token.revoke()
            registrations.forEach { $0.release() }
            throw error
        }
    }
    func close() {
        registrations.forEach { $0.release() }
        registrations = []
    }
    deinit { close() }
}

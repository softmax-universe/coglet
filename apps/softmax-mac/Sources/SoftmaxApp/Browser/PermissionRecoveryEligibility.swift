/// Normal reply completion clears the current turn but does not supersede a
/// refused request. Stop, local requests and proactive turns explicitly dismiss
/// recovery; connection/runtime checks remain with the native caller.
public enum PermissionRecoveryEligibility {
    public static func allows(refusedTurn: String, currentTurn: String?) -> Bool {
        currentTurn == nil || currentTurn == refusedTurn
    }
}

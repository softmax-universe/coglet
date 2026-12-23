/// Launch-only reconciliation. Live grants, not a versioned/persisted checklist,
/// decide whether an already-onboarded user needs the guided consent flow.
public enum PermissionLaunchRecovery {
    @MainActor
    public static func run(
        testing: Bool,
        onboardingComplete: Bool,
        skipped: Set<GuidedPermission> = [],
        refresh: () -> Set<GuidedPermission>,
        start: () async -> Void
    ) async {
        guard !testing, onboardingComplete else { return }
        let granted = refresh()
        guard GuidedPermissionPlan.next(granted: granted, skipped: skipped) != nil else { return }
        await start()
    }
}

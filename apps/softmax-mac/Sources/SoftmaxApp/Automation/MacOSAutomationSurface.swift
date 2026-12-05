import CogletTypes
import Foundation
import SoftmaxRuntime

@MainActor
final class MacOSAutomationSurface: ExtensionSurfaceAuthorizedHandler {
    nonisolated let namespacePrefix = "macos."
    nonisolated let readOperations: Set<String> = ["macos.apps"]
    nonisolated let actionOperations: Set<String> = ["macos.step", "macos.script"]
    nonisolated let eventOperations: Set<String> = ["macos.interrupted"]
    nonisolated let exclusiveResource: String? = "macos.gui"

    private static var desktopLease: UUID?
    private let instance = UUID()
    private let discovery: MacOSAppDiscovery
    private let steps: MacOSStepController
    private let scripts: MacOSScriptRunner
    private let stepEnabled: @Sendable () -> Bool
    private var resourceOwner: String?
    private var executingStep = false
    private var executingScript = false
    private var emit: (@Sendable (String, CBORValue) -> Void)?

    init(discovery: MacOSAppDiscovery, steps: MacOSStepController, scripts: MacOSScriptRunner,
         stepEnabled: @escaping @Sendable () -> Bool) {
        self.discovery = discovery
        self.steps = steps
        self.scripts = scripts
        self.stepEnabled = stepEnabled
    }

    convenience init() {
        let targets = MacOSTargetValidator.live()
        self.init(discovery: MacOSAppDiscovery(), steps: MacOSStepController(targets: targets),
                  scripts: MacOSScriptRunner(targets: targets), stepEnabled: {
                      // UserDefaults supports concurrent reads. Do not hop to the
                      // main actor from the native synthesis authorization gate.
                      UserDefaults.standard.bool(forKey: "macos.supervisedDrive")
                  })
    }

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] {
        ["macos.apps": discovery.snapshot()]
    }

    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async { self.emit = emit }

    func acquireResource(owner: String) async throws {
        guard Self.desktopLease == nil, !executingStep else { throw ExtensionSurfaceFailure.conflict }
        Self.desktopLease = instance
        resourceOwner = owner
    }

    func releaseResource(owner: String) async {
        guard resourceOwner == owner else { return }
        resourceOwner = nil
        if !executingStep { Self.desktopLease = nil }
    }

    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        // A direct call lacks the durable runtime ticket.
        throw ExtensionSurfaceFailure.permissionDenied
    }

    func performAuthorizedAction(operation: String, args: CBORValue, owner: String, actionID: String,
                                 authorized: @escaping @Sendable () -> Bool) async throws -> CBORValue {
        guard authorized(), !Task.isCancelled else { throw ExtensionSurfaceFailure.cancelled }
        switch operation {
        case "macos.script":
            guard !executingScript, !executingStep else { throw ExtensionSurfaceFailure.conflict }
            executingScript = true
            defer { executingScript = false }
            return try await scripts.run(args, authorized: authorized)
        case "macos.step":
            guard Self.desktopLease == instance, resourceOwner == owner, stepEnabled() else {
                throw ExtensionSurfaceFailure.permissionDenied
            }
            guard !executingStep, !executingScript else { throw ExtensionSurfaceFailure.conflict }
            let step = try MacOSStep(args)
            executingStep = true
            defer {
                executingStep = false
                if resourceOwner == nil { Self.desktopLease = nil }
            }
            // Local policy is revocable while the consent card is open and
            // between any two synthesized events, independently of the grant.
            let permitted = stepEnabled
            try await steps.perform(step, authorized: { authorized() && permitted() }) { [emit] reason in
                emit?("macos.interrupted", .map([.init(key: "action_id", value: .text(actionID)),
                                                .init(key: "reason", value: .text(reason.rawValue))]))
            }
            return .map([])
        default:
            throw ExtensionSurfaceFailure.unsupported
        }
    }
}

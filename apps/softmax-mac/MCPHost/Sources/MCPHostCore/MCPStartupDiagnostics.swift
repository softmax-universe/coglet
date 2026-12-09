import Foundation
#if os(macOS)
import OSLog
#endif

/// Local provisioning telemetry, not authority or a wire protocol. Only closed
/// stage/event names and elapsed time are emitted: never Error descriptions,
/// configuration, account selectors, credentials, tokens, or provider replies.
public struct MCPStartupDiagnostics {
    public enum Stage: String, CaseIterable, Sendable {
        case review, ownerAuthentication = "owner-authentication"
        case revalidation, helperLaunch = "helper-launch"
        case helperReadiness = "helper-readiness", runtimeAttachment = "runtime-attachment"
        case parentWatchdog = "parent-watchdog", machIsolation = "mach-isolation"
        case parentAuthentication = "parent-authentication", configuration
        case localInventory = "local-inventory", bundleResources = "bundle-resources"
        case deploymentAuthorization = "deployment-authorization", nodeCredential = "node-credential"
        case backendConfiguration = "backend-configuration", catalog, ledger, session
        case signalRegistration = "signal-registration", listener, readiness
    }
    public enum Event: String, CaseIterable, Sendable { case entered, failed, ready, keychainRefused = "keychain-refused" }
    public private(set) var stage: Stage
    private let origin: UInt64

    public init(stage: Stage = .review, nowNS: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        self.stage = stage; origin = nowNS
    }

    /// Deterministic rendering also allows portable redaction/bounds tests.
    public func record(_ event: Event, status: Int32? = nil,
                       nowNS: UInt64 = DispatchTime.now().uptimeNanoseconds) -> String {
        let elapsed = nowNS >= origin ? (nowNS - origin) / 1_000_000 : 0
        var text = "mcp-startup stage=\(stage.rawValue) event=\(event.rawValue) elapsed_ms=\(elapsed)"
        // Only the OS result of SecItemCopyMatching, never its result object.
        if event == .keychainRefused, stage == .nodeCredential, let status { text += " osstatus=\(status)" }
        return text
    }

    public mutating func enter(_ next: Stage) {
        stage = next; emit(.entered)
    }

    public func emit(_ event: Event, status: Int32? = nil) {
        #if os(macOS)
        let logger = Logger(subsystem: "com.softmax.app", category: "mcp-startup")
        let text = record(event, status: status)
        if event == .failed || event == .keychainRefused {
            logger.error("\(text, privacy: .public)")
        } else {
            logger.notice("\(text, privacy: .public)")
        }
        #endif
    }
}

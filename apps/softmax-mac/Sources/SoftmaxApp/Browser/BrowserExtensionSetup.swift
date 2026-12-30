import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

extension BrowserBridgeAdapter {
    /// Read-only status for native setup and companion-icon readiness; starts no task.
    public func extensionStatus() async throws -> Bool {
        try BrowserExtensionControl.validateResult(try await extensionSetupRequest("extension.status", args: .object([:])))
    }

    /// Call only from a local-only native button, not an app-adapter invocation.
    /// The extra native card ensures that even an accidental caller cannot silently enable.
    public func enableExtensionFromPersonClick() async throws {
        try await confirmExtensionEnable()
    }
}

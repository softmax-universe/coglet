import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

extension BrowserBridgeAdapter {
    /// Setup UI only: no page, planner, guest or reconnect path may call this.
    public func extensionStatus() async throws -> Bool {
        try BrowserExtensionControl.validateResult(try await extensionSetupRequest("extension.status", args: .object([:])))
    }

    /// Call only from a local-only native button, not an app-adapter invocation.
    /// The extra native card ensures that even an accidental caller cannot silently enable.
    public func enableExtensionFromPersonClick() async throws {
        try await confirmExtensionEnable()
    }
}

import Foundation
import CogletSurface
import struct SoftmaxAppSurface.AppSurfaceProvisioning

/// The ONE trusted product catalog an installed runtime selects. The SDK session
/// binds a single catalog, so app and browser are alternatives. The selection is by
/// the installer's pinned digest only, never by a peer or guest advertisement.
struct RuntimeSurfaceProvision {
    let profile: SurfaceContractProfile
    let catalog: TrustedExtensionCatalog?
    let operations: [SurfaceOperation]
    let operationNames: Set<String>
    let resources: Set<String>
    let enablesApp: Bool
    let enablesBrowser: Bool

    init(configuration: Data) throws {
        if BrowserSurfaceProvisioning.selects(configuration: configuration) {
            let browser = try BrowserSurfaceProvisioning(configuration: configuration)
            profile = browser.profile; catalog = browser.catalog; operations = browser.operations
            operationNames = browser.operationNames; resources = browser.resources
            enablesApp = false
            enablesBrowser = browser.operations.contains { $0.name.hasPrefix("browser.") }
        } else {
            let app = try AppSurfaceProvisioning(configuration: configuration)
            profile = app.profile; catalog = app.catalog; operations = app.operations
            operationNames = app.operationNames; resources = app.resources
            enablesApp = app.enablesApp; enablesBrowser = false
        }
    }
}

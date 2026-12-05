import Foundation
import CogletSurface
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import struct SoftmaxAppSurface.FaceWorkProvisioning

/// Selects the installer's pinned catalogs, never peer/guest advertisements.
/// Browser remains a single-catalog S4a alternative; the non-browser path preserves
/// AppSurfaceProvisioning's explicitly pinned app/screen/overlay/Face-work composition.
struct RuntimeSurfaceProvision {
    let profile: SurfaceContractProfile
    let catalog: TrustedExtensionCatalog?
    let operations: [SurfaceOperation]
    let operationNames: Set<String>
    let resources: Set<String>
    let enablesApp: Bool
    let enablesBrowser: Bool
    let enablesScreen: Bool
    let enablesOverlay: Bool
    let enablesMacOS: Bool
    let faceWork: FaceWorkProvisioning?

    init(configuration: Data) throws {
        if BrowserSurfaceProvisioning.selects(configuration: configuration) {
            // Do not let the helper consume extra catalogs or Face-work setup
            // that the narrower browser SDK session did not validate/select.
            guard let root = try JSONSerialization.jsonObject(with: configuration) as? [String: Any],
                  root["trusted_extension_catalogs"] == nil,
                  let setup = root["setup"] as? [String: Any],
                  try FaceWorkProvisioning.load(setup: setup) == nil else {
                throw NativeSurfaceError("permission_denied")
            }
            let browser = try BrowserSurfaceProvisioning(configuration: configuration)
            profile = browser.profile; catalog = browser.catalog; operations = browser.operations
            operationNames = browser.operationNames; resources = browser.resources
            enablesApp = false; enablesScreen = false; enablesOverlay = false; faceWork = nil
            enablesMacOS = false
            enablesBrowser = browser.operations.contains { $0.name.hasPrefix("browser.") }
        } else {
            let app = try AppSurfaceProvisioning(configuration: configuration)
            profile = app.profile; catalog = app.catalog; operations = app.operations
            operationNames = app.operationNames; resources = app.resources
            enablesApp = app.enablesApp; enablesBrowser = false
            enablesScreen = app.enablesScreen; enablesOverlay = app.enablesOverlay; enablesMacOS = app.enablesMacOS; faceWork = app.faceWork
        }
    }
}

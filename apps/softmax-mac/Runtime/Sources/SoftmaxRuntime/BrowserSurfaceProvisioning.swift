import Foundation
import CogletSurface

/// Trusted installed configuration only (S4a). Mirrors `AppSurfaceProvisioning`:
/// never fed by a peer advertisement or a guest request. The SDK binds exactly ONE
/// trusted extension catalog per session, so a coglet is provisioned for the
/// browser catalog OR the app catalog, not both, until the SDK supports several.
/// Selecting the catalog adds no authority: every operation must still be named by
/// the installed manifest (`subscriptions` + `required_capabilities`), and
/// `browser.commit` is available only if the manifest names it. Person consent for
/// `browser.commit` is NOT a provisioning decision; it is unconditional in the
/// native adapter.
public struct BrowserSurfaceProvisioning {
    /// SHA-256 of `spec/catalogs/browser.catalog.v1.json` (and its `.sha256`).
<<<<<<< 3d4e399ec159f506c96ce91fd497dfc4941850c2
    public static let catalogPin = "1a8cbf543e8d709df720b6aa2d1ffd80f6b4038405bb44c4f688d7b2dfd865a6"
=======
    public static let catalogPin = "a27c73a422a9190e146a25a201349b3e428531bcfc6cb412c0306f6629064f95"
>>>>>>> 9316f1df03253d80cacc9c63ebfc1e385761c262
    /// Fixed qualified operation set; the catalog may not widen it (no `browser.eval`
    /// exists in the catalog or here).
    public static let qualifiedOperations: Set<String> = [
        "browser.tabs", "browser.open", "browser.snapshot", "browser.extract", "browser.batch",
        "browser.screenshot", "browser.keep", "browser.close", "browser.commit", "browser.downloads",
        "browser.bookmarks", "browser.history", "browser.cookies", "browser.query", "browser.edit", "browser.kept",
        "browser.navigated", "browser.stopped"
    ]

    public let profile: SurfaceContractProfile
    public let catalog: TrustedExtensionCatalog
    public let operations: [SurfaceOperation]
    public let operationNames: Set<String>
    public let resources: Set<String>

    /// True when the installed configuration pins the browser catalog.
    public static func selects(configuration: Data) -> Bool {
        guard let root = try? JSONSerialization.jsonObject(with: configuration) as? [String: Any],
              let record = root["trusted_extension_catalog"] as? [String: Any],
              let pin = record["sha256"] as? String else { return false }
        return pin == catalogPin
    }

    public init(configuration: Data) throws {
        guard let root = try JSONSerialization.jsonObject(with: configuration) as? [String: Any],
              let setup = root["setup"] as? [String: Any], let manifest = setup["manifest"] as? [String: Any],
              let subscriptions = manifest["subscriptions"] as? [String],
              let required = manifest["required_capabilities"] as? [String],
              let exclusive = manifest["exclusive_outputs"] as? [String],
              let provision = root["trusted_extension_catalog"] as? [String: Any],
              Set(provision.keys) == ["json", "sha256"],
              let json = provision["json"] as? String, let pin = provision["sha256"] as? String,
              pin == Self.catalogPin else { throw NativeSurfaceError("permission_denied") }
        // Browser names (`browser.*`) are valid only under the surface-0.2 profile.
        guard let selector = setup["contract_profile"] as? String, selector == SurfaceContractProfile.surface02.rawValue else {
            throw NativeSurfaceError("permission_denied")
        }
        profile = .surface02
        catalog = try TrustedExtensionCatalog(json: Array(json.utf8), sha256: pin, contractProfile: profile)
        let builtins = SurfaceOperation.builtins.filter {
            ["speech.start", "speech.end", "speech.speak_chunk", "expression.set_expression"].contains($0.name)
        }
        let available = builtins + catalog.operations.filter { Self.qualifiedOperations.contains($0.name) }
        let requested = Set(subscriptions + required)
        guard requested.isSubset(of: Set(available.map(\.name))) else { throw NativeSurfaceError("unavailable") }
        let selected = requested.union(["speech.start", "speech.end"])
        operationNames = selected
        operations = available.filter { selected.contains($0.name) }
        // Browser entries declare no exclusive resources; existing audio leases unchanged.
        resources = Set(exclusive).union(["audio.mic", "audio.speaker"])
    }
}

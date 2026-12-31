import Foundation
import CogletSurface

/// Trusted installed configuration only. Never feed peer advertisements or a
/// guest request here. The embedded runtime receives these SAME original bytes.
/// Selecting a catalog/profile does not add manifest operations or resource leases.
public struct AppSurfaceProvisioning {
    /// Qualified app catalog before the `plugins` Settings route: an installed runtime that names it still starts.
    public static let legacyCatalogPin = "c8f4f18356dabc47996b520fff2d8a3190de2fb61fd02fea227b1f31cfdd4e5f"
    /// Qualified catalog before the Avatar route.
    public static let pluginsCatalogPin = "bf0220ed1f9e40096eecca55ff2400f4f4b2d4b8ab41d72d32f965151bd8f421"
    /// Current app catalog: adds the `avatar` Settings route.
    public static let catalogPin = "7549e941e46e0f0dc585726a590884d55941a27886a0a2db8e2dd39691484145"
    public static let interactionSessionCatalogPin = "cafdc55c2845b13a3c6db39916770bb4de8b2a5aa3c7e87e60977c61665d1c35"
    public static let screenCatalogPin = "8ccf3072cf5cefb5e4836099801bd73493a0c627f597bbe87fa21fa7b8c7ddf5"
    /// Immutable rc9 catalog: retain its ledger identity; only unchanged native schemas are admitted.
    public static let legacyOverlayCatalogPin = "bcc43a4e883b6e06a93bfc09d65d6af365bbd2b5b8464ecaab78f452168f079f"
    /// Qualified v1 overlay catalog (before `overlay.image`): same native schemas as the current catalog.
    public static let v1OverlayCatalogPin = "54e9877093c91e48ef34493db1945b784b0a3b264c2f6d91506e0299ad4191ef"
    /// Current overlay catalog: adds `overlay.image` (projects as `kind = "card"`).
    public static let overlayCatalogPin = "03ad1dc2a9ebe0b21d9ff3fa1a2ddd23202b853844887b751e1f85f5fb18f313"
    public static let mcpCatalogPin = "614cc845aaafee6d6b881b8b5738d5e4174dc91987a0e347a10dd458f57dbfc1"
    /// Qualified macOS catalog (before `macos.open_file`).
    public static let legacyMacOSCatalogPin = "1fc426b99e81c2c0ebf61f7afd5ef838de75a7fbc6dd7466b176719953529024"
    /// Current macOS catalog: adds `macos.open_file`.
    public static let macOSCatalogPin = "627bc1025fb6689685fa2b997fdb9d327c9193e141248b6061c5e982d29c4174"
    static let appFamilyPins: Set<String> = [catalogPin, legacyCatalogPin, pluginsCatalogPin]
    static let overlayFamilyPins: Set<String> = [overlayCatalogPin, v1OverlayCatalogPin, legacyOverlayCatalogPin]
    static let macOSFamilyPins: Set<String> = [macOSCatalogPin, legacyMacOSCatalogPin]
    public let faceWork: FaceWorkProvisioning?
    public let profile: SurfaceContractProfile
    public let catalog: TrustedExtensionCatalog?
    public let operations: [SurfaceOperation]
    public let operationNames: Set<String>
    public let resources: Set<String>
    public var enablesApp: Bool { operations.contains { $0.name.hasPrefix("softmax.app.") } }
    public var enablesScreen: Bool { operations.contains { $0.name.hasPrefix("screen.") } }
    public var enablesOverlay: Bool { operations.contains { $0.name.hasPrefix("overlay.") } }

    public var enablesMacOS: Bool { operations.contains { $0.name.hasPrefix("macos.") } }

    public init(configuration: Data) throws {
        guard let root = try ClosedWorkJSON.object(configuration),
              let setup = root["setup"] as? [String: Any], let manifest = setup["manifest"] as? [String: Any],
              let subscriptions = manifest["subscriptions"] as? [String],
              let required = manifest["required_capabilities"] as? [String],
              let exclusive = manifest["exclusive_outputs"] as? [String] else { throw AppSurfaceFailure.invalidArguments }
        faceWork = try FaceWorkProvisioning.load(setup: setup)
        if let selector = setup["contract_profile"] {
            guard let raw = selector as? String, let parsed = SurfaceContractProfile(rawValue: raw) else { throw AppSurfaceFailure.invalidArguments }
            profile = parsed
        } else { profile = .surface01 }
        if root["trusted_extension_catalog"] != nil && root["trusted_extension_catalogs"] != nil {
            throw AppSurfaceFailure.invalidArguments
        }
        let rawCatalogRecords: [[String: Any]]
        if let provision = root["trusted_extension_catalog"] {
            guard let record = provision as? [String: Any] else { throw AppSurfaceFailure.permissionDenied }
            rawCatalogRecords = [record]
        } else if let provisions = root["trusted_extension_catalogs"] {
            guard let array = provisions as? [[String: Any]], !array.isEmpty else {
                throw AppSurfaceFailure.permissionDenied
            }
            rawCatalogRecords = array
        } else {
            rawCatalogRecords = []
        }
        var allowedPins: Set<String> = [Self.interactionSessionCatalogPin, Self.catalogPin, Self.legacyCatalogPin, Self.pluginsCatalogPin, FaceWorkProvisioning.catalogPin, Self.screenCatalogPin, Self.overlayCatalogPin, Self.v1OverlayCatalogPin, Self.legacyOverlayCatalogPin, Self.mcpCatalogPin, Self.macOSCatalogPin, Self.legacyMacOSCatalogPin]
        if faceWork?.browser != nil {
            guard profile == .surface02 else { throw AppSurfaceFailure.permissionDenied }
            allowedPins.formUnion([FaceWorkProvisioning.browserIntentPin, FaceWorkProvisioning.browserCatalogPin])
        }
        var loadedCatalogs: [TrustedExtensionCatalog] = []
        var loadedPins: Set<String> = []
        for record in rawCatalogRecords {
            guard Set(record.keys) == ["json", "sha256"],
                  let json = record["json"] as? String, let pin = record["sha256"] as? String,
                  allowedPins.contains(pin), !loadedPins.contains(pin),
                  (pin != Self.mcpCatalogPin && !Self.macOSFamilyPins.contains(pin)) || profile == .surface02 else {
                throw AppSurfaceFailure.permissionDenied
            }
            if let workPin = faceWork?.catalogSHA256, rawCatalogRecords.count == 1, pin != workPin,
               !([Self.interactionSessionCatalogPin, Self.catalogPin, Self.legacyCatalogPin, Self.pluginsCatalogPin, Self.screenCatalogPin, Self.overlayCatalogPin, Self.v1OverlayCatalogPin, Self.legacyOverlayCatalogPin, Self.mcpCatalogPin, Self.macOSCatalogPin, Self.legacyMacOSCatalogPin].contains(pin)) {
                throw AppSurfaceFailure.permissionDenied
            }
            let parsed = try TrustedExtensionCatalog(json: Array(json.utf8), sha256: pin, contractProfile: profile)
            loadedCatalogs.append(parsed)
            loadedPins.insert(pin)
        }
        if faceWork?.browser != nil {
            guard loadedPins.contains(FaceWorkProvisioning.browserIntentPin),
                  loadedPins.contains(FaceWorkProvisioning.browserCatalogPin),
                  !loadedPins.contains(FaceWorkProvisioning.catalogPin) else {
                throw AppSurfaceFailure.permissionDenied
            }
        }
        if loadedCatalogs.isEmpty {
            catalog = nil
        } else if loadedCatalogs.count == 1 {
            catalog = loadedCatalogs[0]
        } else {
            catalog = try TrustedExtensionCatalog(combining: loadedCatalogs)
        }
        // Preserve the existing production speech subset, not every SDK builtin.
        let builtins = SurfaceOperation.builtins.filter {
            ["speech.start", "speech.partial", "speech.end", "speech.position", "speech.barge_in",
             "speech.speak_chunk", "expression.set_expression", "speech.session_open", "speech.session_close",
             "speech.tool_result", "speech.work_intent", "speech.work_done", "speech.work_result", "speech.work_state"].contains($0.name)
        }
        // The bundled ADR-0030 and ADR-0049 catalogs are immutable and remain the
        // persistence identity. Finite qualified operation sets never infer grants:
        // every manifest operation and resource must still be selected explicitly.
        let foundation: Set<String> = !loadedPins.isDisjoint(with: Self.appFamilyPins) ? ["softmax.app.state", "softmax.app.controls",
            "softmax.app.view_changed", "softmax.app.focus_changed", "softmax.app.window_changed",
            "softmax.app.navigate", "softmax.app.open_window", "softmax.app.close_window", "softmax.app.set_focus",
            "softmax.app.invoke", "softmax.app.control_changed",
            "softmax.app.set_setting", "softmax.app.invoke_sensitive"] : []
        if let work = faceWork, !loadedPins.contains(work.catalogSHA256) { throw AppSurfaceFailure.permissionDenied }
        let intent: Set<String> = (faceWork != nil && loadedPins.contains(faceWork!.catalogSHA256))
            ? ["intent.request", "intent.cancel", "intent.report"] : []
        let screen: Set<String> = loadedPins.contains(Self.screenCatalogPin)
            ? ["screen.active_window", "screen.capture", "screen.document", "screen.frame_ready", "screen.revoked"] : []
        // rc9 figure parts carry recipe_json, not the native params schema.
        // Do not translate, reinterpret, or grant those operations. Keeping the
        // original bytes (including unused types) preserves combined catalog/WAL
        // identity. A manifest asking for either changed operation fails closed.
        guard loadedPins.intersection(Self.appFamilyPins).count <= 1,
              loadedPins.intersection(Self.overlayFamilyPins).count <= 1,
              loadedPins.intersection(Self.macOSFamilyPins).count <= 1 else {
            throw AppSurfaceFailure.permissionDenied
        }
        let legacyOverlay = loadedPins.contains(Self.legacyOverlayCatalogPin)
        let currentOverlay = loadedPins.contains(Self.overlayCatalogPin)
        let overlay: Set<String> = !loadedPins.intersection(Self.overlayFamilyPins).isEmpty
            ? ["overlay.state", "overlay.point", "overlay.highlight", "overlay.card",
               "overlay.sketch", "overlay.figure", "overlay.edit",
               "overlay.pause", "overlay.resume", "overlay.clear",
               "overlay.action", "overlay.dismissed"] : []
        var macOS: Set<String> = !loadedPins.intersection(Self.macOSFamilyPins).isEmpty
            ? ["macos.apps", "macos.script", "macos.step", "macos.interrupted"] : []
        if loadedPins.contains(Self.macOSCatalogPin) { macOS.insert("macos.open_file") }
        var qualifiedOverlay = legacyOverlay ? overlay.subtracting(["overlay.figure", "overlay.edit"]) : overlay
        if currentOverlay { qualifiedOverlay.insert("overlay.image") }
        let interaction: Set<String> = loadedPins.contains(Self.interactionSessionCatalogPin)
            ? ["interaction.inject_context", "interaction.session_closed"] : []
        let permitted = foundation.union(intent).union(screen).union(qualifiedOverlay).union(macOS).union(interaction)
        let available = builtins + (catalog?.operations.filter { permitted.contains($0.name) } ?? [])
        // Hub and runtime observations are not adapter capabilities.
        // Capture a local value, not partially initialized self, in the filter.
        let hasFaceWork = faceWork != nil
        let requested = Set(subscriptions.filter { $0 != "action.outcome" && ($0 != "intent.report" || hasFaceWork) } + required)
        let mcpNames = loadedPins.contains(Self.mcpCatalogPin)
            ? Set(catalog?.operations.filter { $0.name.hasPrefix("mcp.") }.map(\.name) ?? []) : []
        guard requested.isSubset(of: Set(available.map(\.name)).union(mcpNames)) else {
            throw AppSurfaceFailure.unsupported
        }
        // MCP is admitted to the shared service but always obtains its own
        // finite grant on the authenticated helper connection.
        let selected = requested.subtracting(mcpNames).union(["speech.start", "speech.end"])
        operationNames = selected
        operations = available.filter { selected.contains($0.name) }
        // Existing audio permissions remain unchanged. App/overlay/screen resources
        // are NEVER inferred from the catalog or operation request.
        resources = Set(exclusive).union(["audio.mic", "audio.speaker"])
        guard !foundation.intersection(selected).isEmpty ? (profile == .surface02) : true else {
            throw AppSurfaceFailure.permissionDenied
        }
    }
}

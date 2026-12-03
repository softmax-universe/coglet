import Foundation
import CogletSurface

/// Trusted installed configuration only. Never feed peer advertisements or a
/// guest request here. The embedded runtime receives these SAME original bytes.
/// Selecting a catalog/profile does not add manifest operations or resource leases.
public struct AppSurfaceProvisioning {
    public static let catalogPin = "3b2ad502dd3d111b9f6fcf832a51fccff2b8582348de8f9e354e75f2019354f9"
    public let faceWork: FaceWorkProvisioning?
    public let profile: SurfaceContractProfile
    public let catalog: TrustedExtensionCatalog?
    public let operations: [SurfaceOperation]
    public let operationNames: Set<String>
    public let resources: Set<String>
    public var enablesApp: Bool { operations.contains { $0.name.hasPrefix("softmax.app.") } }

    public init(configuration: Data) throws {
        guard let root = try JSONSerialization.jsonObject(with: configuration) as? [String: Any],
              let setup = root["setup"] as? [String: Any], let manifest = setup["manifest"] as? [String: Any],
              let subscriptions = manifest["subscriptions"] as? [String],
              let required = manifest["required_capabilities"] as? [String],
              let exclusive = manifest["exclusive_outputs"] as? [String] else { throw AppSurfaceFailure.invalidArguments }
        faceWork = try FaceWorkProvisioning.load(setup: setup)
        if let selector = setup["contract_profile"] {
            guard let raw = selector as? String, let parsed = SurfaceContractProfile(rawValue: raw) else { throw AppSurfaceFailure.invalidArguments }
            profile = parsed
        } else { profile = .surface01 }
        if let provision = root["trusted_extension_catalog"] {
            guard let record = provision as? [String: Any], Set(record.keys) == ["json", "sha256"],
                  let json = record["json"] as? String, let pin = record["sha256"] as? String,
                  pin == (faceWork?.catalogSHA256 ?? Self.catalogPin) else { throw AppSurfaceFailure.permissionDenied }
            catalog = try TrustedExtensionCatalog(json: Array(json.utf8), sha256: pin, contractProfile: profile)
        } else { catalog = nil }
        // Preserve the existing production speech subset, not every SDK builtin.
        let builtins = SurfaceOperation.builtins.filter {
            ["speech.start", "speech.partial", "speech.end", "speech.position", "speech.barge_in",
             "speech.speak_chunk", "expression.set_expression", "speech.session_open", "speech.session_close",
             "speech.tool_result", "speech.work_intent", "speech.work_done", "speech.work_result", "speech.work_state"].contains($0.name)
        }
        // The bundled ADR-0030 catalog is immutable and remains the persistence
        // identity. The finite qualified operation set does not infer grants:
        // every manifest operation and resource must still be selected explicitly.
        let foundation: Set<String> = ["softmax.app.state", "softmax.app.controls",
            "softmax.app.view_changed", "softmax.app.focus_changed", "softmax.app.window_changed",
            "softmax.app.navigate", "softmax.app.open_window", "softmax.app.close_window", "softmax.app.set_focus",
            "softmax.app.invoke", "softmax.app.control_changed",
            "softmax.app.set_setting", "softmax.app.invoke_sensitive"]
        if faceWork != nil && catalog == nil { throw AppSurfaceFailure.permissionDenied }
        let intent: Set<String> = faceWork == nil ? [] : ["intent.request", "intent.cancel", "intent.report"]
        let available = builtins + (catalog?.operations.filter { foundation.union(intent).contains($0.name) } ?? [])
        // Hub and runtime observations are not adapter capabilities.
        // Capture a local value, not partially initialized self, in the filter.
        let hasFaceWork = faceWork != nil
        let requested = Set(subscriptions.filter { $0 != "action.outcome" && ($0 != "intent.report" || hasFaceWork) } + required)
        guard requested.isSubset(of: Set(available.map(\.name))) else { throw AppSurfaceFailure.unsupported }
        let selected = requested.union(["speech.start", "speech.end"])
        operationNames = selected
        operations = available.filter { selected.contains($0.name) }
        // Existing audio permissions remain unchanged. App resources are NEVER
        // inferred from the catalog or operation request (especially sensitive).
        resources = Set(exclusive).union(["audio.mic", "audio.speaker"])
        guard !enablesApp || profile == .surface02 else { throw AppSurfaceFailure.permissionDenied }
    }
}

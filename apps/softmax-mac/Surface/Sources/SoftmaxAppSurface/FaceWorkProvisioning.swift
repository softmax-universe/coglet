import Foundation
import CoreFoundation

/// Administrator-installed Face mapping, not provider input or permission to
/// execute work. A supervisor must separately install the distinct router source
/// and exact executor, with their own grants. No identities or leases are inferred.
public struct FaceWorkProvisioning: Equatable, Sendable {
    public static let path = "/code/face/work.json"
    public static let catalogPin = "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346"
    public let catalogSHA256: String
    public let speechSource: String
    public let routerSource: String
    public let executor: String
    public let timeoutUS: UInt64

    public init(json: Data) throws {
        guard json.count <= 2048,
              let value = try JSONSerialization.jsonObject(with: json) as? [String: Any],
              Set(value.keys) == ["catalog_sha256", "speech_source", "router_source", "executor", "timeout_us"],
              let pin = value["catalog_sha256"] as? String, pin == Self.catalogPin,
              let speech = value["speech_source"] as? String, Self.source(speech),
              let router = value["router_source"] as? String, Self.source(router), speech != router,
              let executor = value["executor"] as? String, Self.identity(executor, prefix: "coglet:"),
              let timeout = value["timeout_us"] as? NSNumber,
              CFGetTypeID(timeout) != CFBooleanGetTypeID(),
              !String(cString: timeout.objCType).contains("d"),
              !String(cString: timeout.objCType).contains("f"),
              timeout.int64Value > 0, timeout.uint64Value <= 30_000_000 else {
            throw AppSurfaceFailure.invalidArguments
        }
        catalogSHA256 = pin; speechSource = speech; routerSource = router
        self.executor = executor; timeoutUS = timeout.uint64Value
    }

    static func identity(_ value: String, prefix: String) -> Bool {
        guard value.hasPrefix(prefix) else { return false }
        let suffix = value.dropFirst(prefix.count)
        return suffix.utf8.count == 64 && suffix.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    static func source(_ value: String) -> Bool {
        identity(value, prefix: "surface:") || identity(value, prefix: "hub:")
    }

    /// Decode only the exact plain-filesystem provisioning slot. Malformed hex
    /// and missing required explicit manifest selections fail before native start.
    public static func load(setup: [String: Any]) throws -> FaceWorkProvisioning? {
        guard let files = setup["initial_files"] as? [String: Any], let raw = files[path] else { return nil }
        guard let hex = raw as? String, hex.utf8.count <= 4096, hex.utf8.count % 2 == 0,
              hex.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw AppSurfaceFailure.invalidArguments
        }
        let chars = Array(hex.utf8)
        func digit(_ byte: UInt8) -> UInt8 { byte <= 57 ? byte - 48 : byte - 87 }
        let bytes = stride(from: 0, to: chars.count, by: 2).map { digit(chars[$0]) * 16 + digit(chars[$0 + 1]) }
        let config = try FaceWorkProvisioning(json: Data(bytes))
        guard let manifest = setup["manifest"] as? [String: Any],
              let owner = manifest["id"] as? String, identity(owner, prefix: "coglet:"),
              config.executor != owner,
              let required = manifest["required_capabilities"] as? [String],
              let subscriptions = manifest["subscriptions"] as? [String],
              Set(["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"]).isSubset(of: Set(required)),
              Set(["intent.report", "speech.work_intent", "speech.work_done"]).isSubset(of: Set(subscriptions)) else {
            throw AppSurfaceFailure.permissionDenied
        }
        return config
    }
}

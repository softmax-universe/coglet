import Foundation
import CoreFoundation

/// Administrator-installed Face mapping, not provider input or permission to
/// execute work. A supervisor must separately install the distinct router source
/// and exact executor, with their own grants. No identities or leases are inferred.
public struct FaceWorkProvisioning: Equatable, Sendable {
    public static let path = "/code/face/work.json"
    public static let catalogPin = "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346"
    public static let browserIntentPin = "c0ee1bb0d9c26c3ba75628ca62214f830ae68110dac4a1dd21869575eea16ea7"
<<<<<<< 3d4e399ec159f506c96ce91fd497dfc4941850c2
    public static let browserCatalogPin = "1a8cbf543e8d709df720b6aa2d1ffd80f6b4038405bb44c4f688d7b2dfd865a6"
=======
    public static let browserCatalogPin = "a27c73a422a9190e146a25a201349b3e428531bcfc6cb412c0306f6629064f95"
>>>>>>> 9316f1df03253d80cacc9c63ebfc1e385761c262
    public let browser: BrowserBinding?
    public let catalogSHA256: String
    public let speechSource: String
    public let routerSource: String
    public let executor: String
    public let timeoutUS: UInt64

    public init(json: Data) throws {
        guard json.count <= 2048,
              let value = try ClosedWorkJSON.object(json),
              Set(value.keys).subtracting(["browser"]) == ["catalog_sha256", "speech_source", "router_source", "executor", "timeout_us"],
              let pin = value["catalog_sha256"] as? String,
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
        if let raw = value["browser"] {
            let binding = try BrowserBinding(value: raw)
            guard pin == Self.browserIntentPin, executor == binding.browserExecutor else {
                throw AppSurfaceFailure.invalidArguments
            }
            browser = binding
        } else {
            guard pin == Self.catalogPin else { throw AppSurfaceFailure.invalidArguments }
            browser = nil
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

/// The existing Rust BrowserBinding map, not a registration or permission.
/// Keep every field mandatory and byte-exact; never derive an identity here.
public struct BrowserBinding: Equatable, Sendable {
    public let browserExecutor: String
    public let wasmSHA256: String
    public let browserAdapter: String
    public let generation: UInt64

    public init(value: Any) throws {
        guard let map = value as? [String: Any],
              Set(map.keys) == ["role", "browser_executor", "wasm_sha256", "browser_adapter",
                                "intent_catalog_sha256", "browser_catalog_sha256", "generation"],
              map["role"] as? String == "browser-work/v1",
              let executor = map["browser_executor"] as? String,
              FaceWorkProvisioning.identity(executor, prefix: "coglet:"),
              let wasm = map["wasm_sha256"] as? String,
              FaceWorkProvisioning.identity(wasm, prefix: ""),
              let adapter = map["browser_adapter"] as? String,
              FaceWorkProvisioning.identity(adapter, prefix: "surface:"),
              map["intent_catalog_sha256"] as? String == FaceWorkProvisioning.browserIntentPin,
              map["browser_catalog_sha256"] as? String == FaceWorkProvisioning.browserCatalogPin,
              let number = map["generation"] as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID(),
              !["d", "f"].contains(String(cString: number.objCType)),
              let generation = UInt64(number.stringValue), generation > 0 else {
            throw AppSurfaceFailure.invalidArguments
        }
        browserExecutor = executor; wasmSHA256 = wasm; browserAdapter = adapter
        self.generation = generation
    }
}

/// Foundation collapses duplicate JSON keys. Check the original validated token
/// stream too, including escaped keys and nested maps, before trusting a binding.
public enum ClosedWorkJSON {
    public static func object(_ data: Data) throws -> [String: Any]? {
        let value = try JSONSerialization.jsonObject(with: data)
        let bytes = Array(data)
        var stack: [Set<String>?] = []
        var i = 0
        func whitespace(_ b: UInt8) -> Bool { [9, 10, 13, 32].contains(b) }
        while i < bytes.count {
            switch bytes[i] {
            case 123: stack.append(Set<String>())
            case 91: stack.append(nil)
            case 125, 93: _ = stack.popLast()
            case 34:
                let start = i
                i += 1
                while i < bytes.count {
                    if bytes[i] == 92 { i += 2; continue }
                    if bytes[i] == 34 { break }
                    i += 1
                }
                var next = i + 1
                while next < bytes.count && whitespace(bytes[next]) { next += 1 }
                if next < bytes.count, bytes[next] == 58, !stack.isEmpty,
                   var keys = stack[stack.count - 1],
                   let key = try JSONSerialization.jsonObject(with: Data(bytes[start...i]), options: [.fragmentsAllowed]) as? String {
                    guard keys.insert(key).inserted else { throw AppSurfaceFailure.invalidArguments }
                    stack[stack.count - 1] = keys
                }
            default: break
            }
            i += 1
        }
        return value as? [String: Any]
    }
}

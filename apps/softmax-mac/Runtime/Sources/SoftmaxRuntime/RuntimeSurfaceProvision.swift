import Foundation
import CogletSurface
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import struct SoftmaxAppSurface.FaceWorkProvisioning
import struct SoftmaxAppSurface.BrowserBinding
import enum SoftmaxAppSurface.ClosedWorkJSON
import CryptoKit

/// Selects the installer's pinned catalogs, never peer/guest advertisements.
/// Legacy S4a is unchanged. Browser-work selects a separate closed provisioning
/// branch; composition and binding syntax never prove registration or authority.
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
    let browserWork: BrowserBinding?
    private var acceptanceBinding: (surface: String, coglet: String)? = nil

    init(configuration: Data) throws {
        guard let root = try ClosedWorkJSON.object(configuration),
              let setup = root["setup"] as? [String: Any] else { throw NativeSurfaceError("invalid_argument") }
        if let files = setup["initial_files"] as? [String: Any], files[AcceptanceSurfaceProvisioning.path] != nil {
            let attended = try AcceptanceSurfaceProvisioning(root: root, setup: setup, files: files)
            profile = .surface02; catalog = attended.catalog; operations = attended.operations
            operationNames = attended.operationNames; resources = attended.resources
            enablesApp = false; enablesBrowser = operationNames.contains { $0.hasPrefix("browser.") }
            enablesScreen = operationNames.contains { $0.hasPrefix("screen.") }
            enablesOverlay = operationNames.contains { $0.hasPrefix("overlay.") }
            enablesMacOS = operationNames.contains { $0.hasPrefix("macos.") }
            faceWork = nil; browserWork = nil
            acceptanceBinding = (attended.surface, attended.coglet)
        } else if let files = setup["initial_files"] as? [String: Any], files[BrowserWorkProvision.path] != nil {
            let consumer = try BrowserWorkProvision(root: root, setup: setup, files: files)
            profile = .surface02; catalog = consumer.catalog; operations = consumer.operations
            operationNames = Set(operations.map(\.name)); resources = []
            enablesApp = false; enablesBrowser = true; enablesScreen = false
            enablesOverlay = false; enablesMacOS = false; faceWork = nil
            browserWork = consumer.binding
        } else if BrowserSurfaceProvisioning.selects(configuration: configuration) {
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
            browserWork = nil
            enablesBrowser = browser.operations.contains { $0.name.hasPrefix("browser.") }
        } else {
            let app = try AppSurfaceProvisioning(configuration: configuration)
            profile = app.profile; catalog = app.catalog; operations = app.operations
            operationNames = app.operationNames; resources = app.resources
            enablesApp = app.enablesApp; enablesBrowser = false
            enablesScreen = app.enablesScreen; enablesOverlay = app.enablesOverlay; enablesMacOS = app.enablesMacOS; faceWork = app.faceWork
            browserWork = app.faceWork?.browser
        }
    }

    /// Compare the independent runtime binding before any helper or grant exists.
    func validateBinding(surface: String, coglet: String) throws {
        if let attended = acceptanceBinding,
           (attended.surface != surface || attended.coglet != coglet) { throw NativeSurfaceError("permission_denied") }
        if let work = faceWork, work.speechSource != surface { throw NativeSurfaceError("permission_denied") }
        if let binding = browserWork, faceWork == nil,
           (binding.browserAdapter != surface || binding.browserExecutor != coglet) {
            throw NativeSurfaceError("permission_denied")
        }
    }
}

private struct BrowserWorkProvision {
    static let path = "/code/browser-work/config.json"
    let binding: BrowserBinding
    let catalog: TrustedExtensionCatalog
    let operations: [SurfaceOperation]

    init(root: [String: Any], setup: [String: Any], files: [String: Any]) throws {
        guard files[FaceWorkProvisioning.path] == nil,
              files["/code/face/identity.json"] == nil, files["/code/face/realtime.json"] == nil,
              setup["contract_profile"] as? String == "surface-0.2",
              let raw = files[Self.path] as? String,
              let config = try ClosedWorkJSON.object(Self.decode(raw, maximum: 16384)),
              Set(config.keys) == ["binding", "router_source", "owner", "origins"],
              let owner = config["owner"] as? String, Self.principal(owner, prefix: "coglet:"),
              let router = config["router_source"] as? String, Self.principal(router, prefix: "surface:"),
              let origins = config["origins"] as? [String], !origins.isEmpty, origins.count <= 64,
              origins.allSatisfy(Self.origin),
              let manifest = setup["manifest"] as? [String: Any],
              manifest["exclusive_outputs"] as? [String] == [],
              let required = manifest["required_capabilities"] as? [String],
              let subscriptions = manifest["subscriptions"] as? [String],
              Set(required) == ["intent.complete", "browser.open", "browser.keep"], required.count == 3,
              Set(subscriptions) == ["intent.assign", "browser.stopped", "action.outcome"], subscriptions.count == 3,
              root["trusted_extension_catalog"] == nil,
              let records = root["trusted_extension_catalogs"] as? [[String: Any]], records.count == 2 else {
            throw NativeSurfaceError("permission_denied")
        }
        binding = try BrowserBinding(value: config["binding"] as Any)
        guard manifest["id"] as? String == binding.browserExecutor, owner != binding.browserExecutor,
              router != binding.browserAdapter, let wasm = files["/code/bin/step.wasm"] as? String,
              SHA256.hash(data: try Self.decode(wasm, maximum: 16_777_216)).map({ String(format: "%02x", $0) }).joined() == binding.wasmSHA256 else {
            throw NativeSurfaceError("permission_denied")
        }
        let pins = Set(records.compactMap { $0["sha256"] as? String })
        guard pins == [FaceWorkProvisioning.browserIntentPin, FaceWorkProvisioning.browserCatalogPin] else {
            throw NativeSurfaceError("permission_denied")
        }
        catalog = try TrustedExtensionCatalog(combining: records.map { record in
            guard Set(record.keys) == ["json", "sha256"], let json = record["json"] as? String,
                  let pin = record["sha256"] as? String else { throw NativeSurfaceError("permission_denied") }
            return try TrustedExtensionCatalog(json: Array(json.utf8), sha256: pin, contractProfile: .surface02)
        })
        let names = Set(required + subscriptions).subtracting(["action.outcome"])
        operations = catalog.operations.filter { names.contains($0.name) }
        guard Set(operations.map(\.name)) == names else { throw NativeSurfaceError("permission_denied") }
    }

    private static func principal(_ value: String, prefix: String) -> Bool {
        value.hasPrefix(prefix) && value.dropFirst(prefix.count).utf8.count == 64 &&
            value.dropFirst(prefix.count).utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    private static func decode(_ hex: String, maximum: Int) throws -> Data {
        guard !hex.isEmpty, hex.utf8.count <= maximum * 2, hex.utf8.count % 2 == 0,
              hex.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw NativeSurfaceError("invalid_argument")
        }
        let bytes = Array(hex.utf8)
        func digit(_ b: UInt8) -> UInt8 { b <= 57 ? b - 48 : b - 87 }
        return Data(stride(from: 0, to: bytes.count, by: 2).map { digit(bytes[$0]) * 16 + digit(bytes[$0 + 1]) })
    }
    private static func origin(_ value: String) -> Bool {
        guard value.hasPrefix("https://"), value.utf8.count <= 261 else { return false }
        let host = String(value.dropFirst(8)), labels = host.split(separator: ".", omittingEmptySubsequences: false)
        func alnum(_ b: UInt8) -> Bool { (48...57).contains(b) || (97...122).contains(b) }
        return host.utf8.count <= 253 && labels.count >= 2 &&
            !labels.allSatisfy { label in
                label.utf8.allSatisfy { (48...57).contains($0) } ||
                    (label.hasPrefix("0x") && label.count > 2 && label.dropFirst(2).utf8.allSatisfy {
                        (48...57).contains($0) || (97...102).contains($0)
                    })
            } &&
            labels.allSatisfy { label in
                let b = Array(label.utf8)
                return !b.isEmpty && b.count <= 63 && alnum(b[0]) && alnum(b[b.count - 1]) && b.allSatisfy { alnum($0) || $0 == 45 }
            }
    }
}

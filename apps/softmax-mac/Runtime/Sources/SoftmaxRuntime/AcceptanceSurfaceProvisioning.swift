import Foundation
import CogletSurface
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import enum SoftmaxAppSurface.ClosedWorkJSON

/// A separate, explicitly installed attended driver. This never selects itself
/// from a catalog advertisement, changes production provisioning, or bypasses
/// browser/MCP native authentication, per-request consent or kill/revoke gates.
struct AcceptanceSurfaceProvisioning {
    static let path = "/code/acceptance/config.json"
    static let profile = "adr0049-attended-v1"
    static let actions: Set<String> = [
        "speech.speak_chunk", "speech.session_open", "speech.session_close",
        "screen.capture", "screen.document", "overlay.point", "overlay.highlight",
        "overlay.card", "overlay.sketch", "overlay.figure", "overlay.edit",
        "overlay.pause", "overlay.resume", "overlay.clear", "browser.open",
        "browser.snapshot", "browser.extract", "browser.batch", "browser.screenshot",
        "browser.keep", "browser.close", "browser.commit", "mcp.call", "mcp.write_call",
        "macos.script", "macos.step"
    ]
    let catalog: TrustedExtensionCatalog
    let operations: [SurfaceOperation]
    let operationNames: Set<String>
    let resources: Set<String>
    let surface: String
    let coglet: String

    init(root: [String: Any], setup: [String: Any], files: [String: Any]) throws {
        guard files["/code/browser-work/config.json"] == nil,
              files["/code/face/work.json"] == nil,
              setup["contract_profile"] as? String == "surface-0.2",
              let hex = files[Self.path] as? String, !hex.isEmpty, hex.utf8.count <= 131072,
              hex.utf8.count % 2 == 0,
              hex.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw NativeSurfaceError("permission_denied")
        }
        let chars = Array(hex.utf8)
        func digit(_ b: UInt8) -> UInt8 { b <= 57 ? b - 48 : b - 87 }
        let raw = Data(stride(from: 0, to: chars.count, by: 2).map { digit(chars[$0]) * 16 + digit(chars[$0 + 1]) })
        guard let config = try ClosedWorkJSON.object(raw),
              Set(config.keys) == ["profile", "coglet", "surface", "operations", "commands"],
              config["profile"] as? String == Self.profile,
              let own = config["coglet"] as? String, Self.principal(own, prefix: "coglet:"),
              let source = config["surface"] as? String, Self.principal(source, prefix: "surface:"),
              let selected = config["operations"] as? [String], Set(selected).count == selected.count,
              Set(selected).isSubset(of: Self.actions),
              let commands = config["commands"] as? [String: Any], (1...32).contains(commands.count),
              let manifest = setup["manifest"] as? [String: Any], manifest["version"] as? String == "1.0",
              manifest["id"] as? String == own,
              let required = manifest["required_capabilities"] as? [String], required.count == selected.count,
              Set(required) == Set(selected),
              manifest["subscriptions"] as? [String] == ["speech.start", "speech.end", "action.outcome"],
              let exclusive = manifest["exclusive_outputs"] as? [String],
              root["trusted_extension_catalog"] == nil,
              let records = root["trusted_extension_catalogs"] as? [[String: Any]], records.count == 5 else {
            throw NativeSurfaceError("permission_denied")
        }
        for (phrase, value) in commands {
            guard phrase.hasPrefix("acceptance "), phrase.utf8.count <= 96,
                  phrase.utf8.allSatisfy({ $0 < 128 }), phrase.trimmingCharacters(in: .whitespacesAndNewlines) == phrase,
                  let command = value as? [String: Any], Set(command.keys) == ["capability", "args"],
                  let name = command["capability"] as? String, selected.contains(name), command["args"] is [String: Any] else {
                throw NativeSurfaceError("permission_denied")
            }
        }
        var leases: Set<String> = ["audio.mic", "audio.speaker"]
        if selected.contains(where: { $0.hasPrefix("overlay.") }) { leases.insert("overlay.surface") }
        if selected.contains("macos.step") { leases.insert("macos.gui") }
        guard Set(exclusive) == leases, exclusive.count == leases.count else { throw NativeSurfaceError("permission_denied") }
        let expected: Set<String> = [AppSurfaceProvisioning.screenCatalogPin, AppSurfaceProvisioning.overlayCatalogPin,
            BrowserSurfaceProvisioning.catalogPin, AppSurfaceProvisioning.mcpCatalogPin, AppSurfaceProvisioning.macOSCatalogPin]
        guard Set(records.compactMap { $0["sha256"] as? String }) == expected else { throw NativeSurfaceError("permission_denied") }
        catalog = try TrustedExtensionCatalog(combining: records.map { record in
            guard Set(record.keys) == ["json", "sha256"], let json = record["json"] as? String,
                  let pin = record["sha256"] as? String else { throw NativeSurfaceError("permission_denied") }
            return try TrustedExtensionCatalog(json: Array(json.utf8), sha256: pin, contractProfile: .surface02)
        })
        // MCP is admitted by the runtime but its authenticated helper owns its
        // independent finite grants. Never place MCP operations on Face's socket.
        let admittedNames = Set(selected.filter { !$0.hasPrefix("mcp.") }).union(["speech.start", "speech.end"])
        operationNames = admittedNames
        let available = SurfaceOperation.builtins + catalog.operations
        operations = available.filter { admittedNames.contains($0.name) }
        guard Set(operations.map(\.name)) == operationNames else { throw NativeSurfaceError("permission_denied") }
        resources = leases; surface = source; coglet = own
    }

    private static func principal(_ value: String, prefix: String) -> Bool {
        value.hasPrefix(prefix) && value.dropFirst(prefix.count).utf8.count == 64 &&
            value.dropFirst(prefix.count).utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}

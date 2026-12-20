#if os(macOS)
import Foundation
import Security
import Darwin
import MCPHostCore

/// No expected Team ID is sourced from a config file or environment. Derive it
/// from the running app's validated Apple signature, then pin both helper IDs.
public enum MCPSignedBundle {
    public struct Verified {
        public let teamID: String
        public let inventory: [MCPBundledServer]
        public let helper: URL
        public let runtime: URL
        public let serverDirectory: URL
        public let catalogPin: String
    }
    public static func verify(bundle: Bundle = .main) throws -> Verified {
        var own: SecCode?
        guard SecCodeCopySelf([], &own) == errSecSuccess, let own,
              SecCodeCheckValidity(own, [], nil) == errSecSuccess else { throw MCPProvisioningError.unavailable }
        var ownStatic: SecStaticCode?
        guard SecCodeCopyStaticCode(own, [], &ownStatic) == errSecSuccess, let ownStatic else { throw MCPProvisioningError.unavailable }
        var details: CFDictionary?
        guard SecCodeCopySigningInformation(ownStatic, SecCSFlags(rawValue: kSecCSSigningInformation), &details) == errSecSuccess,
              let info = details as? [String: Any],
              let team = info[kSecCodeInfoTeamIdentifier as String] as? String,
              team.range(of: #"^[A-Z0-9]{10}$"#, options: .regularExpression) != nil,
              info[kSecCodeInfoIdentifier as String] as? String == "com.softmax.app" else { throw MCPProvisioningError.unavailable }
        try MCPSignaturePolicy.validate(code: ownStatic, role: .app)
        let root = bundle.bundleURL
        // A user-writable signed bundle has a replacement window. Only an
        // administrator-installed, non-writable tree is eligible for MCP launch.
        do { try MCPBundleTreeTrust.validate(root) }
        catch { throw MCPProvisioningError.unsafeFilesystem }
        try check(root, team: team, identifier: "com.softmax.app", role: .app)
        let helper = root.appendingPathComponent("Contents/Helpers/SoftmaxMCPHost")
        let runtime = root.appendingPathComponent("Contents/Helpers/cogletd")
        try check(helper, team: team, identifier: "SoftmaxMCPHost", role: .helper)
        try check(runtime, team: team, identifier: "cogletd", role: .runtime)
        let resources = root.appendingPathComponent("Contents/Resources")
        let inventoryURL = resources.appendingPathComponent("mcp-local-servers.v1.json")
        let inventory: [MCPBundledServer]
        if FileManager.default.fileExists(atPath: inventoryURL.path) {
            let bytes = try Data(contentsOf: inventoryURL)
            guard bytes.count <= 65_536 else { throw MCPProvisioningError.unsafeConfiguration }
            inventory = try JSONDecoder().decode([MCPBundledServer].self, from: bytes)
        } else { inventory = [] }
        // No server implementation/dependency closure has yet been qualified.
        // A signed inventory is not proof that a native executable never loads
        // mutable plugins/config-as-code. Until the product supplies an enforced
        // immutable execution boundary, even a signed inventory MUST NOT enable
        // arbitrary code. This gate is executable policy, not README guidance.
        guard inventory.isEmpty else { throw MCPProvisioningError.unsafeConfiguration }
        let pinURL = resources.appendingPathComponent("mcp.catalog.v1.sha256")
        let pin = try String(contentsOf: pinURL, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        guard pin.utf8.count == 64, pin.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw MCPProvisioningError.unsafeConfiguration
        }
        return Verified(teamID: team, inventory: inventory, helper: helper, runtime: runtime,
                        serverDirectory: root.appendingPathComponent("Contents/Helpers/MCPServers"), catalogPin: pin)
    }
    private static func check(_ url: URL, team: String, identifier: String, role: MCPSignaturePolicy.Role) throws {
        var requirement: SecRequirement?
        let text = "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\" and identifier \"\(identifier)\""
        var code: SecStaticCode?
        guard SecRequirementCreateWithString(text as CFString, [], &requirement) == errSecSuccess,
              let requirement, SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
              SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode), requirement) == errSecSuccess else {
            throw MCPProvisioningError.unavailable
        }
        try MCPSignaturePolicy.validateAllSlices(code: code, role: role)
    }
}
#endif

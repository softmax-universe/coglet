#if canImport(AppKit)
import Foundation
import Security
import MCPHostCore
import Darwin

/// A caller's private launch file cannot authorize Keychain access or pick where
/// credentials are sent. The entire deployment comes from an immutable app seal
/// signed by the running helper's own Apple Team, before any credential lookup.
func authorizeCredentialDeployment(config: HostConfiguration, resources: URL) throws -> MCPDeploymentAuthority.Authorized {
    let root = resources.deletingLastPathComponent().deletingLastPathComponent()
    try MCPBundleTreeTrust.validate(root)
    var own: SecCode?
    guard SecCodeCopySelf([], &own) == errSecSuccess, let own,
          SecCodeCheckValidity(own, [], nil) == errSecSuccess else { throw MCPFailure("permission_denied") }
    var ownStatic: SecStaticCode?, details: CFDictionary?
    guard SecCodeCopyStaticCode(own, [], &ownStatic) == errSecSuccess, let ownStatic,
          SecCodeCopySigningInformation(ownStatic, SecCSFlags(rawValue: kSecCSSigningInformation), &details) == errSecSuccess,
          let info = details as? [String: Any],
          let team = info[kSecCodeInfoTeamIdentifier as String] as? String,
          team.range(of: #"^[A-Z0-9]{10}$"#, options: .regularExpression) != nil,
          info[kSecCodeInfoIdentifier as String] as? String == "SoftmaxMCPHost",
          config.teamID == team, config.runtimeSigningIdentifier == "cogletd" else { throw MCPFailure("permission_denied") }
    try MCPSignaturePolicy.validate(code: ownStatic, role: .helper)
    var requirement: SecRequirement?, appCode: SecStaticCode?
    let expression = "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\" and identifier \"com.softmax.app\""
    guard SecRequirementCreateWithString(expression as CFString, [], &requirement) == errSecSuccess, let requirement,
          SecStaticCodeCreateWithPath(root as CFURL, [], &appCode) == errSecSuccess, let appCode,
          SecStaticCodeCheckValidity(appCode,
            SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode),
            requirement) == errSecSuccess else { throw MCPFailure("permission_denied") }
    try MCPSignaturePolicy.validateAllSlices(code: appCode, role: .app)
    let path = resources.appendingPathComponent("mcp-deployment.v1.json")
    // Tree trust already rejects mutable aliases, ACL grants and untrusted
    // volumes. Administrators and signed product updates are trusted here.
    var infoFile = stat()
    guard lstat(path.path, &infoFile) == 0, infoFile.st_mode & S_IFMT == S_IFREG,
          infoFile.st_size > 0, infoFile.st_size <= 65_536 else { throw MCPFailure("permission_denied") }
    let bytes = try Data(contentsOf: path)
    guard bytes.count <= 65_536 else { throw MCPFailure("permission_denied") }
    let deployment = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: bytes)
    return try deployment.authorize(leaseEndpoint: config.leaseEndpoint, keychainService: config.keychainService,
        keychainAccount: config.keychainAccount, managed: config.managedServers, local: config.localServers,
        secretLocalIDs: config.localSecretServers ?? [], pins: config.pins)
}
#endif

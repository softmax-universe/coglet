import Foundation
#if os(macOS)
import Security
#endif

/// Credential-bearing code must retain the OS loader's injection protections.
/// A valid Team signature or an immutable on-disk seal alone is insufficient.
public enum MCPSignaturePolicy {
    public enum Role { case app, helper, runtime }
    // Public Security.framework kSecCodeSignatureRuntime, also checked against
    // the SDK constant in native tests. Keep the policy testable off macOS.
    static let hardenedRuntime: UInt32 = 0x10000
    public static func validate(flags: UInt32, entitlementKeys: Set<String>, role: Role) throws {
        let allowed: Set<String>
        switch role {
        case .app:
            allowed = ["com.apple.security.device.audio-input", "com.apple.security.network.client",
                       "com.apple.security.network.server", "com.apple.application-identifier",
                       "com.apple.developer.team-identifier"]
        case .helper, .runtime: allowed = []
        }
        // Closed allowlist also refuses future injection exceptions by default:
        // get-task-allow, DYLD environment, disabled library validation, JIT,
        // unsigned executable memory and disabled executable-page protection.
        guard flags & hardenedRuntime != 0, entitlementKeys.isSubset(of: allowed) else {
            throw MCPFailure("permission_denied", "MCP requires hardened code without injection exceptions")
        }
    }
    /// Return offsets for every universal slice, or nil for a thin Mach-O.
    /// Unknown formats fail closed; Security.framework still validates each slice.
    static func sliceOffsets(header: Data, fileSize: UInt64) throws -> [UInt64]? {
        let bytes = Array(header)
        func number(_ offset: Int, _ count: Int, little: Bool = false) throws -> UInt64 {
            guard offset >= 0, offset + count <= bytes.count else { throw MCPFailure("permission_denied") }
            let part = Array(bytes[offset..<(offset + count)])
            return (little ? part.reversed().map { $0 } : part).reduce(0) { ($0 << 8) | UInt64($1) }
        }
        let magic = try number(0, 4)
        if [UInt64(0xfeedfacf), 0xcffaedfe, 0xfeedface, 0xcefaedfe].contains(magic) { return nil }
        let little = magic == 0xbebafeca || magic == 0xbfbafeca
        let wide = magic == 0xcafebabf || magic == 0xbfbafeca
        guard [UInt64(0xcafebabe), 0xbebafeca, 0xcafebabf, 0xbfbafeca].contains(magic) else { throw MCPFailure("permission_denied") }
        let count = try number(4, 4, little: little)
        guard count > 0, count <= 32 else { throw MCPFailure("permission_denied") }
        let stride = wide ? 32 : 20
        let headerEnd = UInt64(8 + Int(count) * stride)
        var offsets: [UInt64] = [], ranges: [Range<UInt64>] = []
        for index in 0..<Int(count) {
            let start = 8 + index * stride
            let offset = try number(start + 8, wide ? 8 : 4, little: little)
            let size = try number(start + (wide ? 16 : 12), wide ? 8 : 4, little: little)
            guard offset >= headerEnd, size >= 28, offset <= fileSize, size <= fileSize - offset,
                  !ranges.contains(where: { $0.overlaps(offset..<(offset + size)) }) else { throw MCPFailure("permission_denied") }
            ranges.append(offset..<(offset + size)); offsets.append(offset)
        }
        return offsets
    }
    #if os(macOS)
    /// Prelaunch checks must inspect all slices, not only the host architecture.
    public static func validateAllSlices(code: SecStaticCode, role: Role) throws {
        var details: CFDictionary?, path: CFURL?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &details) == errSecSuccess,
              let info = details as? [String: Any], let executable = info[kSecCodeInfoMainExecutable as String] as? URL,
              SecCodeCopyPath(code, [], &path) == errSecSuccess, let path else { throw MCPFailure("permission_denied") }
        let handle = try FileHandle(forReadingFrom: executable)
        defer { try? handle.close() }
        let size = try handle.seekToEnd(); try handle.seek(toOffset: 0)
        let header = try handle.read(upToCount: 1032) ?? Data()
        guard let offsets = try sliceOffsets(header: header, fileSize: size) else {
            try validate(code: code, role: role); return
        }
        for offset in offsets {
            var slice: SecStaticCode?
            let attributes = [kSecCodeAttributeUniversalFileOffset as String: NSNumber(value: offset)] as CFDictionary
            guard SecStaticCodeCreateWithPathAndAttributes(path, [], attributes, &slice) == errSecSuccess, let slice,
                  SecStaticCodeCheckValidity(slice, SecCSFlags(rawValue: kSecCSStrictValidate), nil) == errSecSuccess else { throw MCPFailure("permission_denied") }
            try validate(code: slice, role: role)
        }
    }
    public static func validate(code: SecStaticCode, role: Role) throws {
        var details: CFDictionary?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &details) == errSecSuccess,
              let info = details as? [String: Any],
              let flags = info[kSecCodeInfoFlags as String] as? NSNumber else { throw MCPFailure("permission_denied") }
        let keys: Set<String>
        if let raw = info[kSecCodeInfoEntitlementsDict as String] {
            guard let entitlements = raw as? [String: Any] else { throw MCPFailure("permission_denied") }
            keys = Set(entitlements.keys)
        } else { keys = [] }
        try validate(flags: flags.uint32Value, entitlementKeys: keys, role: role)
    }
    #endif
}

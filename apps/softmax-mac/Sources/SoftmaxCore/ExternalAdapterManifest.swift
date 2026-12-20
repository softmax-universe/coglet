import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
#if canImport(Security)
import Security
#endif

/// Local installation metadata, not an authority to bypass code-signing or macOS consent.
public struct ExternalAdapterManifest: Codable, Equatable, Sendable, Identifiable {
    public let id: String
    public let name: String
    public let executable: String
    public let signingIdentifier: String
    public let enabledByDefault: Bool
    public let arguments: [String]
    public let environment: [String: String]

    enum CodingKeys: String, CodingKey {
        case id, name, executable, arguments, environment
        case signingIdentifier = "signing_identifier"
        case enabledByDefault = "enabled_by_default"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        name = try values.decode(String.self, forKey: .name)
        executable = try values.decode(String.self, forKey: .executable)
        signingIdentifier = try values.decode(String.self, forKey: .signingIdentifier)
        enabledByDefault = try values.decodeIfPresent(Bool.self, forKey: .enabledByDefault) ?? false
        arguments = try values.decodeIfPresent([String].self, forKey: .arguments) ?? []
        environment = try values.decodeIfPresent([String: String].self, forKey: .environment) ?? [:]
        try validate()
    }

    public func validate() throws {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-")
        func identifier(_ value: String) -> Bool {
            !value.isEmpty && value.utf8.count <= 200 && value != "." && value != ".." &&
                value.unicodeScalars.allSatisfy(allowed.contains)
        }
        let components = executable.split(separator: "/", omittingEmptySubsequences: false)
        guard identifier(id), identifier(signingIdentifier), !name.isEmpty, name.utf8.count <= 200,
              !components.isEmpty, !executable.hasPrefix("/"),
              components.allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." && !$0.contains("\0") }),
              arguments.count <= 128, arguments.allSatisfy({ !$0.contains("\0") }),
              environment.count <= 128,
              environment.allSatisfy({ !$0.key.isEmpty && !$0.key.contains("=") && !$0.key.contains("\0") && !$0.value.contains("\0") })
        else { throw ExternalAdapterError.invalidManifest }
    }
}

public enum ExternalAdapterError: Error {
    case invalidManifest, unsafePath, invalidSignature
}

public enum ExternalAdapterVerification {
    public static let teamIdentifier = "Z7589R323Y"

    public static var defaultRoot: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/Softmax/adapters")
    }

    /// Every component below the installation root is private and non-symlinked.
    /// Staged updates use a real `current` directory, not a symlink switch.
    public static func checkPrivate(_ url: URL, directory: Bool) throws {
        var info = stat()
        guard lstat(url.path, &info) == 0, info.st_uid == geteuid(),
              info.st_mode & 0o077 == 0,
              info.st_mode & S_IFMT == (directory ? S_IFDIR : S_IFREG)
        else { throw ExternalAdapterError.unsafePath }
    }

    public static func load(root: URL, id: String) throws -> (ExternalAdapterManifest, URL) {
        guard !id.isEmpty, id != ".", id != "..", !id.contains("/"), !id.contains("\0") else {
            throw ExternalAdapterError.invalidManifest
        }
        try checkPrivate(root, directory: true)
        let directory = root.appendingPathComponent(id, isDirectory: true)
        try checkPrivate(directory, directory: true)
        let file = directory.appendingPathComponent("manifest.json")
        try checkPrivate(file, directory: false)
        let data = try Data(contentsOf: file)
        guard data.count <= 65_536 else { throw ExternalAdapterError.invalidManifest }
        let manifest = try JSONDecoder().decode(ExternalAdapterManifest.self, from: data)
        guard manifest.id == id else { throw ExternalAdapterError.invalidManifest }
        var executable = directory
        let components = manifest.executable.split(separator: "/")
        for (index, component) in components.enumerated() {
            executable.appendPathComponent(String(component))
            try checkPrivate(executable, directory: index != components.count - 1)
        }
        guard access(executable.path, X_OK) == 0 else { throw ExternalAdapterError.unsafePath }
        return (manifest, executable)
    }

    /// Uses Apple's verifier, never a mutable digest supplied by the installer.
    public static func verifySignature(executable: URL, identifier: String) throws {
        #if canImport(Security)
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(executable as CFURL, [], &code) == errSecSuccess,
              let code else { throw ExternalAdapterError.invalidSignature }
        var requirement: SecRequirement?
        let rule = "anchor apple generic and certificate leaf[subject.OU] = \"\(teamIdentifier)\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
        guard SecRequirementCreateWithString(rule as CFString, [], &requirement) == errSecSuccess,
              let requirement,
              SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSCheckAllArchitectures), requirement) == errSecSuccess
        else { throw ExternalAdapterError.invalidSignature }
        var rawInfo: CFDictionary?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &rawInfo) == errSecSuccess,
              let info = rawInfo as? [String: Any],
              info[kSecCodeInfoIdentifier as String] as? String == identifier,
              info[kSecCodeInfoTeamIdentifier as String] as? String == teamIdentifier,
              let flags = info[kSecCodeInfoFlags as String] as? NSNumber,
              flags.uint32Value & 0x10000 != 0 // CS_RUNTIME (hardened runtime)
        else { throw ExternalAdapterError.invalidSignature }
        #else
        throw ExternalAdapterError.invalidSignature
        #endif
    }
}

import Foundation
import Darwin
import Security

// Trust configuration and code-signing verification for the browser bridge.
//
// Fail closed: a browser is usable only when BOTH its Developer Team ID and
// its pinned store extension ID are configured. Chrome's canonical publisher
// key is recorded in apps/browser-extension/manifest.json; its ID is stable even
// while the store item is a draft. Vendor Team IDs come from a real signed install.
// Unverified vendors stay disabled; there is no development-extension override.

public enum BrowserKind: String, CaseIterable, Sendable, Codable {
    case chrome, arc, brave, edge, vivaldi
}

public struct BrowserTrustEntry: Sendable, Equatable {
    public let kind: BrowserKind
    public let displayName: String
    /// Main application bundle identifier, which is also the signing identifier
    /// of the process Chromium uses to spawn the native messaging host.
    public let bundleID: String
    /// Apple Developer Team ID of the browser vendor. nil = not yet verified => browser disabled.
    public let teamID: String?
    /// Exact pinned Chrome Web Store / Edge Add-ons extension ID. nil = unverified => browser disabled.
    public let extensionID: String?
    /// Path under `~/Library/Application Support` holding `NativeMessagingHosts`.
    public let supportDirectory: String
    /// Set only once the store page is live; a draft item's page is a 404.
    public let storePage: URL?

    public init(kind: BrowserKind, displayName: String, bundleID: String, teamID: String?,
                extensionID: String?, supportDirectory: String, storePage: URL? = nil) {
        self.kind = kind
        self.displayName = displayName
        self.bundleID = bundleID
        self.teamID = teamID
        self.extensionID = extensionID
        self.supportDirectory = supportDirectory
        self.storePage = storePage
    }

    public var extensionOrigin: String? {
        guard let extensionID, BrowserTrust.isValidExtensionID(extensionID) else { return nil }
        return "chrome-extension://\(extensionID)/"
    }

    /// Why this browser cannot be enabled, or nil when it is fully configured.
    public var unavailableReason: String? {
        if extensionOrigin == nil { return "The Softmax extension is not published for \(displayName) yet." }
        guard let teamID, BrowserTrust.isValidTeamID(teamID) else {
            return "\(displayName) code-signing identity is not configured in this build."
        }
        return nil
    }
}

public struct BrowserTrust: Sendable, Equatable {
    public let entries: [BrowserTrustEntry]

    public init(entries: [BrowserTrustEntry]) { self.entries = entries }

    public func entry(for kind: BrowserKind) -> BrowserTrustEntry? { entries.first { $0.kind == kind } }

    public static func isValidExtensionID(_ id: String) -> Bool {
        id.utf8.count == 32 && id.utf8.allSatisfy { $0 >= 0x61 && $0 <= 0x70 }   // a-p
    }

    public static func isValidTeamID(_ id: String) -> Bool {
        id.utf8.count == 10 && id.utf8.allSatisfy { ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x30 && $0 <= 0x39) }
    }

    public static func isValidIdentifier(_ id: String) -> Bool {
        !id.isEmpty && id.utf8.count <= 128 && id.utf8.allSatisfy {
            ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x61 && $0 <= 0x7a) || ($0 >= 0x30 && $0 <= 0x39) || $0 == 0x2e || $0 == 0x2d || $0 == 0x5f
        }
    }

    /// Chrome: canonical CWS draft public key supplied by the publisher; ID is
    /// SHA-256(SPKI DER)[:16], nibbles mapped to a-p. Team ID verified with
    /// codesign on the Mac mini's signed Google Chrome.app. See the release runbook.
    /// Other vendors stay nil until independently verified.
    public static let release = BrowserTrust(entries: [
        BrowserTrustEntry(kind: .chrome, displayName: "Google Chrome", bundleID: "com.google.Chrome",
                          teamID: "EQHXZ8M8AV", extensionID: "cknfnngnbjjibipdknkkbgiknfnjjkep", supportDirectory: "Google/Chrome"),
        BrowserTrustEntry(kind: .arc, displayName: "Arc", bundleID: "company.thebrowser.Browser",
                          teamID: nil, extensionID: nil, supportDirectory: "Arc/User Data"),
        BrowserTrustEntry(kind: .brave, displayName: "Brave", bundleID: "com.brave.Browser",
                          teamID: nil, extensionID: nil, supportDirectory: "BraveSoftware/Brave-Browser"),
        BrowserTrustEntry(kind: .edge, displayName: "Microsoft Edge", bundleID: "com.microsoft.edgemac",
                          teamID: nil, extensionID: nil, supportDirectory: "Microsoft Edge"),
        BrowserTrustEntry(kind: .vivaldi, displayName: "Vivaldi", bundleID: "com.vivaldi.Vivaldi",
                          teamID: nil, extensionID: nil, supportDirectory: "Vivaldi")
    ])

    public static let nativeHostName = "com.softmax.browser"
    public static let appIdentifier = "com.softmax.app"
    public static let hostIdentifier = "com.softmax.browser-host"
    public static let protocolVersion: Int64 = 1
}

// MARK: - Code signing

public struct PeerIdentity: Sendable, Equatable {
    public let pid: Int32
    public let uid: UInt32
    public let auditToken: Data?
    public init(pid: Int32, uid: UInt32, auditToken: Data?) {
        self.pid = pid; self.uid = uid; self.auditToken = auditToken
    }
}

/// `anchor apple generic and identifier "<id>" and certificate leaf[subject.OU] = "<team>"`
public struct CodeRequirement: Sendable, Equatable {
    public let identifier: String
    public let teamID: String

    public init(identifier: String, teamID: String) throws {
        guard BrowserTrust.isValidIdentifier(identifier), BrowserTrust.isValidTeamID(teamID) else {
            throw BrowserBridgeError.permissionDenied("invalid code requirement")
        }
        self.identifier = identifier
        self.teamID = teamID
    }

    public var requirementString: String {
        "anchor apple generic and identifier \"\(identifier)\" and certificate leaf[subject.OU] = \"\(teamID)\""
    }
}

public protocol CodeSigningVerifier: Sendable {
    /// Team ID of the running process, or nil when unsigned / ad hoc (=> everything fails closed).
    func selfTeamID() -> String?
    /// Throws unless the peer's *running* code satisfies the requirement.
    func verify(peer: PeerIdentity, requirement: CodeRequirement) throws
}

/// Real macOS Security.framework verifier. Not exercised by Linux CI; see BrowserBridgeProtocolTests
/// for the injectable fake used by logic tests.
public struct SecurityCodeSigningVerifier: CodeSigningVerifier {
    public init() {}

    public func selfTeamID() -> String? {
        var current: SecCode?
        guard SecCodeCopySelf(SecCSFlags(), &current) == errSecSuccess, let current else { return nil }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(current, SecCSFlags(), &staticCode) == errSecSuccess, let staticCode else { return nil }
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let dictionary = info as? [String: Any],
              let team = dictionary[kSecCodeInfoTeamIdentifier as String] as? String,
              BrowserTrust.isValidTeamID(team) else { return nil }
        return team
    }

    public func verify(peer: PeerIdentity, requirement: CodeRequirement) throws {
        var attributes: [String: Any] = [:]
        if let token = peer.auditToken {
            attributes[kSecGuestAttributeAudit as String] = token as CFData
        } else {
            attributes[kSecGuestAttributePid as String] = NSNumber(value: peer.pid)
        }
        var guest: SecCode?
        guard SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, SecCSFlags(), &guest) == errSecSuccess,
              let guest else { throw BrowserBridgeError.permissionDenied("peer code not found") }
        var secRequirement: SecRequirement?
        guard SecRequirementCreateWithString(requirement.requirementString as CFString, SecCSFlags(), &secRequirement) == errSecSuccess,
              let secRequirement else { throw BrowserBridgeError.internalError("requirement") }
        guard SecCodeCheckValidity(guest, SecCSFlags(), secRequirement) == errSecSuccess else {
            throw BrowserBridgeError.permissionDenied("peer code signature rejected")
        }
    }
}

public enum BrowserPeer {
    // sys/un.h: SOL_LOCAL = 0, LOCAL_PEERTOKEN = 6.
    private static let solLocal: Int32 = 0
    private static let localPeerToken: Int32 = 6

    /// Same-UID check (`getpeereid`) plus the kernel-provided audit token for the socket peer.
    public static func identity(of fd: Int32) throws -> PeerIdentity {
        var uid: uid_t = 0
        var gid: gid_t = 0
        guard getpeereid(fd, &uid, &gid) == 0 else { throw BrowserBridgeError.permissionDenied("peer credentials unavailable") }
        guard uid == geteuid() else { throw BrowserBridgeError.permissionDenied("peer uid mismatch") }
        var pid: pid_t = 0
        var pidLength = socklen_t(MemoryLayout<pid_t>.size)
        guard getsockopt(fd, solLocal, 2 /* LOCAL_PEERPID */, &pid, &pidLength) == 0, pid > 0 else {
            throw BrowserBridgeError.permissionDenied("peer pid unavailable")
        }
        var token = audit_token_t()
        var tokenLength = socklen_t(MemoryLayout<audit_token_t>.size)
        guard getsockopt(fd, solLocal, localPeerToken, &token, &tokenLength) == 0,
              tokenLength == socklen_t(MemoryLayout<audit_token_t>.size) else {
            throw BrowserBridgeError.permissionDenied("peer audit token unavailable")
        }
        let data = withUnsafeBytes(of: &token) { Data($0) }
        return PeerIdentity(pid: pid, uid: uid, auditToken: data)
    }
}

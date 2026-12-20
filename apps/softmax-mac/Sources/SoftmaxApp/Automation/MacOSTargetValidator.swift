import AppKit
import Darwin
import Security
import SoftmaxRuntime

struct MacOSProcessIdentity: Equatable {
    let pid: pid_t
    let bundleID: String
    let executable: URL
    let processGroup: pid_t
    let signingID: String
    let teamID: String?
    let applePlatform: Bool
    let startTime: Date
}

@MainActor
struct MacOSTargetValidator {
    let resolve: (String) -> MacOSProcessIdentity?
    let hostPID: pid_t
    let hostGroup: pid_t
    let hostBundle: URL
    let hostTeamID: String?

    static func isSoftmaxIdentifier(_ value: String) -> Bool {
        let id = value.lowercased()
        return id == "com.softmax" || id.hasPrefix("com.softmax.")
    }

    func target(_ bundleID: String) throws -> MacOSProcessIdentity {
        let id = bundleID.lowercased()
        guard !Self.isSoftmaxIdentifier(id), id != "com.apple.systemevents",
              !Self.securePromptBundles.contains(id), let hostTeamID, !hostTeamID.isEmpty,
              let target = resolve(bundleID), target.pid > 0, target.processGroup > 0,
              target.bundleID == bundleID, target.pid != hostPID, target.processGroup != hostGroup,
              !target.executable.resolvingSymlinksInPath().standardizedFileURL.path
                .hasPrefix(hostBundle.resolvingSymlinksInPath().standardizedFileURL.path + "/"),
              !target.signingID.isEmpty, target.teamID != nil || target.applePlatform,
              !(target.teamID == hostTeamID && Self.isSoftmaxIdentifier(target.signingID)) else {
            throw ExtensionSurfaceFailure.permissionDenied
        }
        return target
    }

    private static let securePromptBundles: Set<String> = [
        "com.apple.securityagent", "com.apple.authorizationhost", "com.apple.security.ui",
        "com.apple.coreautha.bundle", "com.apple.coreautha", "com.apple.keychainaccess",
        "com.apple.loginwindow", "com.apple.localauthentication.remoteui",
        "com.apple.Passwords".lowercased()
    ]

    static func live() -> Self {
        Self(resolve: { bundleID in
            let matches = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
                .filter { !$0.isTerminated }
            guard matches.count == 1, let app = matches.first, app.bundleIdentifier == bundleID,
                  let launch = app.launchDate, let appURL = app.bundleURL?.resolvingSymlinksInPath().standardizedFileURL,
                  NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID)?
                    .resolvingSymlinksInPath().standardizedFileURL == appURL,
                  let executable = app.executableURL?.resolvingSymlinksInPath().standardizedFileURL,
                  let signature = signingIdentity(pid: app.processIdentifier) else { return nil }
            var path = [CChar](repeating: 0, count: 4096)
            guard proc_pidpath(app.processIdentifier, &path, UInt32(path.count)) > 0 else { return nil }
            let processPath = path.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
            guard let processPath = String(bytes: processPath, encoding: .utf8),
                  URL(fileURLWithPath: processPath).resolvingSymlinksInPath().standardizedFileURL == executable,
                  !app.isTerminated else { return nil }
            return MacOSProcessIdentity(pid: app.processIdentifier, bundleID: bundleID, executable: executable,
                processGroup: getpgid(app.processIdentifier), signingID: signature.id, teamID: signature.team,
                applePlatform: signature.apple, startTime: launch)
        }, hostPID: getpid(), hostGroup: getpgrp(), hostBundle: Bundle.main.bundleURL,
           hostTeamID: signingIdentity(pid: getpid())?.team)
    }

    private static func signingIdentity(pid: pid_t) -> (id: String, team: String?, apple: Bool)? {
        var guest: SecCode?
        var staticCode: SecStaticCode?
        var info: CFDictionary?
        let attributes = [kSecGuestAttributePid as String: NSNumber(value: pid)] as CFDictionary
        guard SecCodeCopyGuestWithAttributes(nil, attributes, [], &guest) == errSecSuccess, let guest,
              SecCodeCheckValidity(guest, [], nil) == errSecSuccess,
              SecCodeCopyStaticCode(guest, [], &staticCode) == errSecSuccess, let staticCode,
              SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let fields = info as? [String: Any],
              let id = fields[kSecCodeInfoIdentifier as String] as? String else { return nil }
        let team = (fields[kSecCodeInfoTeamIdentifier as String] as? String).flatMap { $0.isEmpty ? nil : $0 }
        var apple = false
        if team == nil {
            var requirement: SecRequirement?
            if SecRequirementCreateWithString("anchor apple" as CFString, [], &requirement) == errSecSuccess,
               let requirement {
                apple = SecCodeCheckValidity(guest, [], requirement) == errSecSuccess
            }
        }
        return (id, team, apple)
    }
}

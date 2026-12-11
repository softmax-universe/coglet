// Operator-only Keychain -> anonymous pipe launcher. Never generates an identity.
// Compile/sign with the installed app's team and application-identifier entitlement.
import Foundation
import Security
import Darwin

#if !RECEIVER_CUSTODY_TEST
@main
#endif
struct RetainedReceiver {
    // Security's requirement language requires quotes around hyphenated identifiers.
    static let receiverRequirement = "anchor apple generic and identifier \"com.softmax.coglet-router-receiver\" and certificate leaf[subject.OU] = Z7589R323Y"

    static func authenticatedChild(_ child: Process, requirement: SecRequirement) -> Bool {
        var running: SecCode?
        let attributes = [kSecGuestAttributePid as String: NSNumber(value: child.processIdentifier)]
        return child.isRunning
            && SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, [], &running) == errSecSuccess
            && running.map { SecCodeCheckValidity($0, [], requirement) == errSecSuccess } == true
    }

    static func main() {
        do { try run() }
        catch {
            // No key material, Keychain result or child input in diagnostics.
            FileHandle.standardError.write(Data("retained receiver refused\n".utf8))
            exit(1)
        }
    }

    static func run() throws {
        let args = CommandLine.arguments
        guard args.count == 3, args[1].hasPrefix("/"), args[2].hasPrefix("/") else {
            throw Failure.refused
        }
        // Only a signed receiver from our release team may receive this secret.
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(URL(fileURLWithPath: args[1]) as CFURL,
                                         [], &code) == errSecSuccess, let code else {
            throw Failure.refused
        }
        var requirement: SecRequirement?
        guard SecRequirementCreateWithString(
            receiverRequirement as CFString,
            [], &requirement) == errSecSuccess,
              SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate),
                                         requirement) == errSecSuccess else {
            throw Failure.refused
        }
        let input = Pipe()
        let child = Process()
        child.executableURL = URL(fileURLWithPath: args[1])
        child.arguments = ["--router-service", args[2]]
        child.standardInput = input
        // Do not pass the launcher's environment (which can contain broker values).
        child.environment = ["PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": NSHomeDirectory()]
        try child.run()
        input.fileHandleForReading.closeFile()
        defer {
            try? input.fileHandleForWriting.close()
            if child.isRunning { child.terminate() }
            child.waitUntilExit()
        }
        // The pathname can change after static validation. Authenticate the
        // running child, blocked on its identity pipe, before even reading the
        // Keychain. Dynamic validity binds the signature to this process image.
        guard let requirement, Self.authenticatedChild(child, requirement: requirement) else {
            throw Failure.refused
        }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "com.softmax.mac.hub",
            kSecAttrAccount as String: "iroh-device",
            kSecUseDataProtectionKeychain as String: true,
            kSecAttrSynchronizable as String: false,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
            kSecUseAuthenticationUI as String: kSecUseAuthenticationUIFail
        ]
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              var key = result as? Data, key.count == 32 else { throw Failure.refused }
        defer { key.resetBytes(in: key.startIndex..<key.endIndex) }
        do {
            try input.fileHandleForWriting.write(contentsOf: key)
            try input.fileHandleForWriting.close()
        } catch {
            child.terminate()
            child.waitUntilExit()
            throw Failure.refused
        }
        key.resetBytes(in: key.startIndex..<key.endIndex)
        child.waitUntilExit()
        exit(child.terminationStatus)
    }

    enum Failure: Error { case refused }
}

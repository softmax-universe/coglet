// Native custody test only; never reads Keychain or uses device secrets.
// swiftc -parse-as-library -D RECEIVER_CUSTODY_TEST retained_receiver.swift test_retained_receiver.swift -o test-receiver
import Foundation
import Security

@main
struct ReceiverCustodyTests {
    static func requirement(_ text: String) -> SecRequirement {
        var result: SecRequirement?
        precondition(SecRequirementCreateWithString(text as CFString, [], &result) == errSecSuccess)
        return result!
    }
    static func main() throws {
        // Parse the exact production requirement before starting any child.
        // An unquoted hyphen is rejected by Security even for a signed helper.
        precondition(RetainedReceiver.receiverRequirement == "anchor apple generic and identifier \"com.softmax.coglet-router-receiver\" and certificate leaf[subject.OU] = Z7589R323Y")
        let receiver = requirement(RetainedReceiver.receiverRequirement)
        // A real signed process blocked on an anonymous pipe lets the same
        // production dynamic check distinguish its identity from a substituted
        // executable. No test hooks run in the production launcher.
        let input = Pipe()
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/cat")
        child.standardInput = input
        child.standardOutput = FileHandle.nullDevice
        try child.run()
        defer {
            try? input.fileHandleForWriting.close()
            if child.isRunning { child.terminate() }
            child.waitUntilExit()
        }
        let cat = requirement("anchor apple and identifier \"com.apple.cat\"")
        precondition(RetainedReceiver.authenticatedChild(child, requirement: cat))
        let differentImage = requirement("anchor apple and identifier \"com.apple.sh\"")
        precondition(!RetainedReceiver.authenticatedChild(child, requirement: differentImage))
        precondition(!RetainedReceiver.authenticatedChild(child, requirement: receiver))
        print("native child custody: matching image accepted; substituted and wrong receiver identities refused")
    }
}

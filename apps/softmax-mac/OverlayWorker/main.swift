import Foundation
#if SWIFT_PACKAGE
import OverlayWorkerSupport
#endif
import Darwin
import JavaScriptCore
import CoreText

@_silgen_name("sandbox_init")
private func overlaySandboxInit(_ profile: UnsafePointer<CChar>, _ flags: UInt64,
                                _ error: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> Int32
@_silgen_name("sandbox_free_error")
private func overlaySandboxFreeError(_ error: UnsafeMutablePointer<CChar>)

// One-shot, unprivileged worker: trusted resources are read before sandbox entry; user code
// never sees Foundation, an ObjC object, a URL, a path, a socket or a process API.
func runWorker() throws {
    guard CommandLine.arguments.count == 5 else { throw OverlayWorkerFailure.invalidArgument }
    let args = CommandLine.arguments
    let parentPID = pid_t(args[3]) ?? 0
    guard parentPID > 0, parentPID == getppid() else { throw OverlayWorkerFailure.permissionDenied }
    let token = try OverlayWorkerProtocol.readExactly(STDIN_FILENO, count: 32)
    let dir = URL(fileURLWithPath: args[2], isDirectory: true)
    let scripts = try ["draw-engine", "draw-native", "three-core", "three-parts"].map {
        try String(contentsOf: dir.appendingPathComponent($0 + ".js"), encoding: .utf8)
    }
    guard let vm = JSVirtualMachine(), let context = JSContext(virtualMachine: vm) else {
        throw OverlayWorkerFailure.unavailable
    }
    let font = CTFontCreateWithName("Helvetica" as CFString, 12, nil)
    // Force font tables/metrics to be resolved before file access is forbidden.
    _ = CTFontGetAscent(font)
    let host = JSValue(newObjectIn: context)!
    let now: @convention(block) () -> Double = { Double(DispatchTime.now().uptimeNanoseconds) / 1_000_000 }
    let measure: @convention(block) (String, Double) -> Double = { text, size in
        guard text.utf8.count <= 1024, size.isFinite, size > 0, size <= 2000 else { return 0 }
        let sized = CTFontCreateCopyWithAttributes(font, CGFloat(size), nil, nil)
        let attributes = [NSAttributedString.Key(kCTFontAttributeName as String): sized]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
        return CTLineGetTypographicBounds(line, nil, nil, nil)
    }
    let drain: @convention(block) (String) -> Void = { _ in }
    host.setValue(now, forProperty: "now")
    host.setValue(measure, forProperty: "measureText")
    host.setValue(drain, forProperty: "drain")
    context.setObject(host, forKeyedSubscript: "__host" as NSString)
    for script in scripts {
        context.evaluateScript(script)
        guard context.exception == nil else { throw OverlayWorkerFailure.unavailable }
    }
    // The worker itself is a client of a private parent-owned socket, never a listener.
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { throw OverlayWorkerFailure.unavailable }
    defer { close(fd) }
    OverlayWorkerProtocol.configure(fd)
    guard try OverlayWorkerProtocol.withAddress(args[1], { Darwin.connect(fd, $0, $1) }) == 0 else {
        throw OverlayWorkerFailure.unavailable
    }
    // Unsigned mode is allowed only when BOTH executables have no signing Team ID, not an
    // environment switch in the production app. The supervisor's initializer is internal.
    let requirement: String?
    if args[4] == "unsigned-native-test" {
        var own: SecCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &own) == errSecSuccess, let own,
              SecCodeCopySigningInformation(own, [], &info) == errSecSuccess,
              let info, (info as NSDictionary)[kSecCodeInfoTeamIdentifier] == nil else {
            throw OverlayWorkerFailure.permissionDenied
        }
        requirement = nil
    } else { requirement = args[4] }
    try OverlayWorkerProtocol.authenticate(fd, expectedPID: parentPID, requirement: requirement)
    // Close inherited stdin/stdout/stderr and all ambient descriptors. Only authenticated IPC
    // remains. Read commands only AFTER the sandbox is successfully installed (fail closed).
    for descriptor in 0..<getdtablesize() where descriptor != fd { _ = close(descriptor) }
    let profile = """
    (version 1)
    (allow default)
    (deny network*)
    (deny file*)
    (deny process-fork)
    (deny process-exec)
    """
    var message: UnsafeMutablePointer<CChar>?
    let status = profile.withCString { overlaySandboxInit($0, 0, &message) }
    if let message { overlaySandboxFreeError(message) }
    guard status == 0 else { throw OverlayWorkerFailure.permissionDenied }
    try OverlayWorkerProtocol.send(fd, data: token, cap: 32)
    let data = try OverlayWorkerProtocol.receive(fd, cap: OverlayWorkerProtocol.maxRequest)
    guard let object = try JSONSerialization.jsonObject(with: data) as? [String: String],
          Set(object.keys) == ["kind", "input"], let input = object["input"] else {
        throw OverlayWorkerFailure.invalidArgument
    }
    var output: String?
    switch object["kind"] {
    case "sketch":
        guard input.utf8.count <= 32_768 else { throw OverlayWorkerFailure.resourceExhausted }
        output = context.objectForKeyedSubscript("__overlayRun")?.call(withArguments: [input])?.toString()
    case "figure":
        // Parse as DATA using the captured JSON intrinsic, never interpolate a source string.
        guard let parts = context.objectForKeyedSubscript("JSON")?.invokeMethod("parse", withArguments: [input]) else {
            throw OverlayWorkerFailure.invalidArgument
        }
        let scene = context.objectForKeyedSubscript("OverlayThree")?.invokeMethod("build", withArguments: [parts])
        if let scene {
            output = context.objectForKeyedSubscript("JSON")?.invokeMethod("stringify", withArguments: [scene])?.toString()
        }
    default: throw OverlayWorkerFailure.invalidArgument
    }
    if let exception = context.exception {
        let code = exception.objectForKeyedSubscript("code")?.toString() ?? "invalid_argument"
        let failure = OverlayWorkerFailure(rawValue: code) ?? .invalidArgument
        output = "{\"error\":{\"code\":\"\(failure.rawValue)\",\"message\":\"worker build rejected\"}}"
    }
    guard let output, let bytes = output.data(using: .utf8) else { throw OverlayWorkerFailure.invalidArgument }
    try OverlayWorkerProtocol.send(fd, data: bytes, cap: object["kind"] == "sketch" ? 1_048_576 : OverlayWorkerProtocol.maxResponse)
}

import Security
let queue = DispatchQueue(label: "com.softmax.overlay.jsc", qos: .userInitiated)
let exitStatus: Int32 = queue.sync {
    do { try runWorker(); return 0 } catch { return 1 }
}
exit(exitStatus)

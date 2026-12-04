import Foundation
#if SWIFT_PACKAGE
import OverlayWorkerSupport
#endif
import Darwin
import JavaScriptCore
import CoreText
import Security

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
    // Some system JSC builds install a diagnostic console. Do not expose even that
    // ambient host object to the guest; the only native callbacks are __host below.
    context.evaluateScript("Object.defineProperty(globalThis, 'console', {value: undefined, writable: false, configurable: false});")
    guard context.exception == nil else { throw OverlayWorkerFailure.unavailable }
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
        // authenticate(nil) checks both signing identities, including truly unsigned
        // Intel test executables and ad-hoc-signed Apple Silicon executables.
        requirement = nil
    } else { requirement = args[4] }
    try OverlayWorkerProtocol.authenticate(fd, expectedPID: parentPID, requirement: requirement)
    // Do not close JavaScriptCore/libdispatch's internal kqueues or synchronization pipes.
    // Foundation's Process launch closes unrelated parent descriptors. Drop inherited stdio
    // and remaining filesystem handles before admitting guest code.
    for descriptor in 0..<getdtablesize() where descriptor != fd {
        var metadata = stat()
        let hasMetadata = fstat(descriptor, &metadata) == 0
        let kind = UInt32(metadata.st_mode) & UInt32(S_IFMT)
        let filesystemKinds = [UInt32(S_IFREG), UInt32(S_IFDIR), UInt32(S_IFCHR), UInt32(S_IFBLK)]
        if descriptor <= STDERR_FILENO || (hasMetadata && filesystemKinds.contains(kind)) {
            _ = close(descriptor)
        }
    }
    let profile = """
    (version 1)
    (allow default)
    (deny network*)
    (deny file*)
    (deny process-fork)
    (deny process-exec)
    (deny signal (target others))
    (deny mach-lookup)
    (deny iokit-open)
    (deny ipc-posix-shm*)
    (deny sysctl-write)
    (deny user-preference-write)
    """
    var message: UnsafeMutablePointer<CChar>?
    let status = profile.withCString { overlaySandboxInit($0, 0, &message) }
    if let message { overlaySandboxFreeError(message) }
    guard status == 0 else { throw OverlayWorkerFailure.permissionDenied }
    // Readiness proves actual OS denials, not just a successful sandbox_init call.
    try verifySandboxDenials()
    try OverlayWorkerProtocol.send(fd, data: token, cap: 32)
    let data = try OverlayWorkerProtocol.receive(fd, cap: OverlayWorkerProtocol.maxRequest)
    guard let object = try JSONSerialization.jsonObject(with: data) as? [String: String],
          Set(object.keys) == ["kind", "input"], let input = object["input"],
          !input.isEmpty, input.utf8.count <= OverlayWorkerProtocol.maxInput else {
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

@_silgen_name("bootstrap_look_up")
private func overlayBootstrapLookup(_ bootstrap: mach_port_t, _ name: UnsafePointer<CChar>,
                                    _ service: UnsafeMutablePointer<mach_port_t>) -> kern_return_t

private func verifySandboxDenials() throws {
    func denied(_ result: Int32, _ savedErrno: Int32) throws {
        guard result == -1, savedErrno == EPERM || savedErrno == EACCES else {
            throw OverlayWorkerFailure.permissionDenied
        }
    }
    // Signal 0 performs authorization only: never send a real signal to the app.
    let signalResult = kill(getppid(), 0)
    try denied(signalResult, errno)
    var bootstrap: mach_port_t = 0
    guard task_get_special_port(mach_task_self_, TASK_BOOTSTRAP_PORT, &bootstrap) == KERN_SUCCESS else {
        throw OverlayWorkerFailure.permissionDenied
    }
    defer { mach_port_deallocate(mach_task_self_, bootstrap) }
    for name in ["com.apple.pasteboard.1", "com.apple.coreservices.launchservicesd"] {
        var service: mach_port_t = 0
        let lookup = name.withCString { overlayBootstrapLookup(bootstrap, $0, &service) }
        if service != 0 { mach_port_deallocate(mach_task_self_, service) }
        guard lookup != KERN_SUCCESS else { throw OverlayWorkerFailure.permissionDenied }
    }
    let udp = socket(AF_INET, SOCK_DGRAM, 0)
    if udp < 0 { try denied(udp, errno) }
    else {
        defer { close(udp) }
        var target = sockaddr_in()
        target.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        target.sin_family = sa_family_t(AF_INET)
        target.sin_port = UInt16(9).bigEndian
        target.sin_addr.s_addr = inet_addr("127.0.0.1")
        var byte: UInt8 = 0
        let sent = withUnsafePointer(to: &target) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                sendto(udp, &byte, 1, 0, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        try denied(Int32(sent), errno)
    }
    for flags in [O_RDONLY, O_WRONLY] {
        let opened = open("/dev/null", flags)
        let saved = errno
        if opened >= 0 { close(opened) }
        try denied(opened, saved)
    }
    let network = socket(AF_INET, SOCK_STREAM, 0)
    if network < 0 {
        try denied(network, errno)
    } else {
        defer { close(network) }
        var target = sockaddr_in()
        target.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        target.sin_family = sa_family_t(AF_INET)
        target.sin_port = UInt16(9).bigEndian
        target.sin_addr.s_addr = inet_addr("127.0.0.1")
        let result = withUnsafePointer(to: &target) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(network, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        try denied(result, errno)
    }
    // No unsafe fork of a multithreaded JSC VM. If the policy is broken this can
    // only launch /usr/bin/true, which is reaped, and the helper fails closed.
    var child: pid_t = 0
    let executable = strdup("/usr/bin/true")!
    defer { free(executable) }
    var arguments: [UnsafeMutablePointer<CChar>?] = [executable, nil]
    var environment: [UnsafeMutablePointer<CChar>?] = [nil]
    let result = arguments.withUnsafeMutableBufferPointer { argv in
        environment.withUnsafeMutableBufferPointer { env in
            posix_spawn(&child, executable, nil, nil, argv.baseAddress!, env.baseAddress!)
        }
    }
    if result == 0 { var status: Int32 = 0; while waitpid(child, &status, 0) < 0 && errno == EINTR {} }
    guard result == EPERM || result == EACCES else { throw OverlayWorkerFailure.permissionDenied }
}

do { try runWorker(); exit(0) } catch { exit(1) }

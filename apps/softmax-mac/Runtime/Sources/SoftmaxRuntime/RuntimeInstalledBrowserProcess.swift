import CogletSurface
import CogletTypes
import Darwin
import Foundation
import Security
import SoftmaxAppSurface
import class SoftmaxCore.BrowserSurfaceMailbox

struct RuntimeBrowserLaunch {
    let original: URL
    let receiver: URL?

    var helper: String { receiver == nil ? "coglet-browser-host" : "coglet-router-receiver" }
    var arguments: [String] {
        if let receiver { return ["--remote-receiver", receiver.path, original.path] }
        return ["--config", original.path]
    }

    func spawn(executable: URL, root: URL, lockFD: Int32?, input: RuntimeControlPair,
               output: RuntimeControlPair, control: RuntimeControlPair, surface: RuntimeControlPair,
               admin: RuntimeControlPair, onExit: @escaping @Sendable (pid_t) -> Void) throws -> RuntimeHelperProcess {
        let identity = try receiver.map { _ in try RuntimeRetainedIdentity(executable) }
        let child = try RuntimeHelperProcess.spawn(executable: executable, arguments: arguments,
            root: root, log: root.appendingPathComponent("logs/browser-host.log"), lockFD: lockFD,
            stdoutPipeWriteFD: output.child, stdinFD: identity?.pipe.fileHandleForReading.fileDescriptor ?? input.child,
            browserControl: control, browserSurface: surface, browserAdministrator: admin,
            browserBootstrapFD: identity == nil ? nil : input.child, onExit: onExit)
        do { try identity?.deliver(to: child) }
        catch { child.terminate(grace: 0); throw error }
        return child
    }
}

/// The signed app owns the same retained item as the operator launcher.
/// Authenticate the directly supervised child before accessing that item.
struct RuntimeRetainedIdentity {
    let pipe = Pipe()
    private let requirement: SecRequirement

    init(_ executable: URL) throws {
        let text = #"anchor apple generic and identifier "com.softmax.coglet-router-receiver" and certificate leaf[subject.OU] = Z7589R323Y"#
        var required: SecRequirement?
        var code: SecStaticCode?
        guard SecRequirementCreateWithString(text as CFString, [], &required) == errSecSuccess,
              let required,
              SecStaticCodeCreateWithPath(executable as CFURL, [], &code) == errSecSuccess,
              let code, SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate), required) == errSecSuccess,
              fcntl(pipe.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            throw HostFailure("Retained receiver refused")
        }
        requirement = required
    }

    func deliver(to child: RuntimeHelperProcess) throws {
        let writer = pipe.fileHandleForWriting
        try pipe.fileHandleForReading.close()
        defer { try? writer.close() }
        var running: SecCode?
        let attributes = [kSecGuestAttributePid as String: NSNumber(value: child.pid)]
        guard child.isAlive,
              SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, [], &running) == errSecSuccess,
              let running, SecCodeCheckValidity(running, [], requirement) == errSecSuccess else {
            throw HostFailure("Retained receiver refused")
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
              var key = result as? Data, key.count == 32 else { throw HostFailure("Retained receiver refused") }
        result = nil
        defer { key.resetBytes(in: key.startIndex..<key.endIndex) }
        try writer.write(contentsOf: key)
        try writer.close()
    }
}

/// The original host reported that the provider refused the session credential.
struct RuntimeBrowserCredentialRejected: Swift.Error {}

public enum RuntimeBrowserStartResult: Sendable { case started, refused, credentialRejected }

/// Bootstrap goes only to the original child's anonymous descriptor, never argv,
/// environment, a file or diagnostics. It cannot adopt a Foundation connection.
public struct RuntimeBrowserBootstrap: Encodable, Sendable {
    let provider: String
    let token: String
    let model: String
    let session: String
    public init(provider: String, token: String, model: String, session: String) {
        self.provider = provider; self.token = token; self.model = model; self.session = session
    }
    func record() throws -> Data {
        guard ["openai", "gemini"].contains(provider), !token.isEmpty, token.utf8.count <= 8192,
              token.utf8.allSatisfy({ (33...126).contains($0) }),
              !model.isEmpty, model.utf8.count <= 256, model.utf8.allSatisfy({ (33...126).contains($0) }),
              !session.isEmpty, session.utf8.count <= 256,
              session.utf8.allSatisfy({ (33...126).contains($0) && $0 != 34 && $0 != 92 }) else {
            throw HostFailure("Original browser bootstrap refused")
        }
        var bytes = try JSONEncoder().encode(self)
        guard bytes.count <= 16_384 else { throw HostFailure("Original browser bootstrap refused") }
        bytes.append(10); return bytes
    }
}

/// Native selection is not a grant: Rust revalidates the actual signed pair,
/// Store witnesses, original source and retained epoch under its StateLock.
struct RuntimeInstalledBrowserSelection {
    let configURL: URL
    let origin: String
    let executor: String
    let speechSource: String
    let browserSource: String
    let lifetimeUS: UInt64
    let speech: RuntimeSurfaceProvision
    let browserCatalog: TrustedExtensionCatalog

    init(configURL: URL, speechConfiguration: Data, speechIdentity: String, owner: String,
         browserConfiguration: Data, browserIdentity: String, browserOwner: String) throws {
        let fd = Darwin.open(configURL.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw HostFailure("Installed browser configuration unavailable") }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        var metadata = stat()
        guard fstat(fd, &metadata) == 0, (metadata.st_mode & S_IFMT) == S_IFREG,
              metadata.st_uid == getuid(), metadata.st_mode & 0o077 == 0,
              metadata.st_nlink == 1, metadata.st_size > 0, metadata.st_size <= 1_048_576,
              let data = try file.read(upToCount: 1_048_577), data.count <= 1_048_576,
              let config = try ClosedWorkJSON.object(data),
              let origin = config["origin"] as? [String: Any], origin["target"] as? String == owner,
              let executor = config["executor"] as? [String: Any], executor["target"] as? String == browserOwner,
              let lifetime = config["lifetime_ms"] as? NSNumber,
              String(cString: lifetime.objCType) != "c", let milliseconds = UInt64(lifetime.stringValue),
              (1...30_000).contains(milliseconds) else {
            throw HostFailure("Installed browser configuration refused")
        }
        let speech = try RuntimeSurfaceProvision(configuration: speechConfiguration)
        let browser = try RuntimeSurfaceProvision(configuration: browserConfiguration)
        try speech.validateBinding(surface: speechIdentity, coglet: owner)
        try browser.validateBinding(surface: browserIdentity, coglet: browserOwner)
        let binding = try BrowserBinding(value: config["binding"] as Any)
        guard speech.faceWork?.browser == binding, browser.faceWork == nil, browser.browserWork == binding,
              binding.browserAdapter == browserIdentity, binding.browserExecutor == browserOwner,
              let catalog = browser.catalog else { throw HostFailure("Installed browser pair mismatch") }
        // The combined consumer catalog is independently pinned by provisioning.
        // Use only its exact browser catalog for the typed fd6 session.
        guard let object = try ClosedWorkJSON.object(browserConfiguration),
              let records = object["trusted_extension_catalogs"] as? [[String: Any]],
              let record = records.first(where: { $0["sha256"] as? String == BrowserSurfaceProvisioning.catalogPin }),
              let json = record["json"] as? String,
              Set(catalog.operations.map(\.name)).isSuperset(of: InstalledBrowserSurfaceStream.operationNames) else {
            throw HostFailure("Installed browser catalog unavailable")
        }
        browserCatalog = try TrustedExtensionCatalog(json: Array(json.utf8), sha256: BrowserSurfaceProvisioning.catalogPin,
                                                     contractProfile: .surface02)
        self.configURL = configURL; self.origin = owner; self.executor = browserOwner
        self.speechSource = speechIdentity; browserSource = browserIdentity
        lifetimeUS = milliseconds * 1000; self.speech = speech
    }
}

struct RuntimeInstalledBrowserClock: Decodable {
    let stage: String
    let origin: String
    let executor: String
    let speech_source: String
    let browser_source: String
    let anchor: String
    let instance: String
    let runtime_us: UInt64
    let continuous_us: UInt64

    static func startupClock(_ line: Data, receiverPending: inout Bool) throws -> Self? {
        let fields = try? JSONSerialization.jsonObject(with: line) as? [String: String]
        if fields == ["stage": "credential_rejected"] { throw RuntimeBrowserCredentialRejected() }
        if receiverPending, let fields, fields.count == 2, fields["device"] != nil, fields["hub"] != nil {
            receiverPending = false
            return nil
        }
        return try JSONDecoder().decode(Self.self, from: line)
    }

    func mapping(for selection: RuntimeInstalledBrowserSelection) throws -> RuntimeWorkClockMapping {
        func hex(_ value: String) -> Bool {
            value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
        }
        guard stage == "clock", origin == selection.origin, executor == selection.executor,
              speech_source == selection.speechSource, browser_source == selection.browserSource,
              hex(anchor), hex(instance) else { throw HostFailure("Original browser clock identity mismatch") }
        let mapping = RuntimeWorkClockMapping(runtimeUS: runtime_us, continuousUS: continuous_us)
        _ = try mapping.runtime(at: runtimeContinuousMicros())
        return mapping
    }
}

/// Confined to RuntimeExecutor. Two-phase startup lets MainActor attach the
/// already-authenticated native owner to the SAME-clock mailbox before fd6 runs.
/// No native enrollment, approval, reconnect or ledger reset is inferred here.
final class RuntimeInstalledBrowserProcess {
    let child: RuntimeHelperProcess
    let mailbox: BrowserSurfaceMailbox
    let deadline: UInt64
    private let selection: RuntimeInstalledBrowserSelection
    private let mapping: RuntimeWorkClockMapping
    private let startContinuous: UInt64
    private var stdoutFD: Int32
    private var surfaceFD: Int32
    private var stdoutBuffer = Data()
    private var stream: InstalledBrowserSurfaceStream?
    private var peer: NativeBrowserRustControlPeer?
    private var ingress: NativeBrowserSpeechIngressOwner?
    private(set) var session: SurfaceSession?
    private(set) var token: NativeObservationToken?
    private var closed = false
    private var mediaReceiver = RuntimeBrowserMediaReceiver()

    typealias Spawn = (RuntimeControlPair, RuntimeControlPair, RuntimeControlPair,
                       RuntimeControlPair, RuntimeControlPair) throws -> RuntimeHelperProcess

    init(selection: RuntimeInstalledBrowserSelection, bootstrap: RuntimeBrowserBootstrap, spawn: Spawn) throws {
        let record = try bootstrap.record()
        self.selection = selection
        startContinuous = try runtimeContinuousMicros()
        // Scope drops ALL parent copies of child endpoints before waiting for
        // readiness/EOF. No second reader or hidden lifeline survives startup.
        func create() throws -> (RuntimeHelperProcess, Int32, Int32, Int32) {
            let input = try RuntimeControlPair(), output = try RuntimeControlPair()
            let control = try RuntimeControlPair(), surface = try RuntimeControlPair(), admin = try RuntimeControlPair()
            let child = try spawn(input, output, control, surface, admin)
            var retained: [Int32] = []
            do {
                for pair in [input, output, surface] { retained.append(try pair.retainParent()) }
                return (child, retained[0], retained[1], retained[2])
            } catch { retained.forEach { Darwin.close($0) }; child.terminate(grace: 0); throw error }
        }
        let (child, input, output, surface) = try create()
        self.child = child; stdoutFD = output; surfaceFD = surface
        defer { Darwin.close(input) }
        do {
            var cursor = 0
            while cursor < record.count {
                let now = try runtimeContinuousMicros()
                guard now >= startContinuous, now - startContinuous < selection.lifetimeUS, child.isAlive else {
                    throw HostFailure("Original browser startup expired")
                }
                cursor = try runtimeControlWrite(input, record, from: cursor)
                if cursor < record.count { usleep(1000) }
            }
            _ = shutdown(input, SHUT_WR)
            let clock = try Self.readClock(output, child: child, start: startContinuous, lifetime: selection.lifetimeUS)
            mapping = try clock.mapping(for: selection)
            guard clock.continuous_us >= startContinuous,
                  clock.continuous_us - startContinuous < selection.lifetimeUS else {
                throw HostFailure("Original browser clock outside startup lifetime")
            }
            let remaining = selection.lifetimeUS - (clock.continuous_us - startContinuous)
            let (end, overflow) = clock.runtime_us.addingReportingOverflow(remaining)
            guard !overflow else { throw HostFailure("Original browser lifetime overflow") }
            deadline = end
            let mapping = mapping
            mailbox = BrowserSurfaceMailbox(originalOwnerFence: { [child] in child.terminate(grace: 0) },
                clock: { (try? mapping.runtime(at: runtimeContinuousMicros())) ?? UInt64.max })
        } catch {
            // No partially acquired process can outlive an initializer failure.
            child.terminate(grace: 0); Darwin.close(output); Darwin.close(surface); throw error
        }
    }

    private static func readClock(_ fd: Int32, child: RuntimeHelperProcess, start: UInt64, lifetime: UInt64) throws -> RuntimeInstalledBrowserClock {
        var line = Data()
        var receiverPending = true
        while true {
            let now = try runtimeContinuousMicros()
            guard now >= start, now - start < lifetime else { throw HostFailure("Original browser startup expired") }
            var byte: UInt8 = 0
            let n = try runtimeControlRead(fd, into: &byte, count: 1)
            if n == 0 {
                // Liveness only when drained: a refusing host exits right after its record.
                guard child.isAlive else { throw HostFailure("Original browser startup expired") }
                usleep(1000); continue
            }
            if byte == 10 {
                if let clock = try RuntimeInstalledBrowserClock.startupClock(line, receiverPending: &receiverPending) { return clock }
                line.removeAll(keepingCapacity: true)
                continue
            }
            line.append(byte)
            guard line.count <= 4096 else { throw HostFailure("Original browser startup record exceeded bound") }
        }
    }

    private func now() throws -> UInt64 {
        let continuous = try runtimeContinuousMicros()
        guard continuous >= startContinuous, continuous - startContinuous < selection.lifetimeUS,
              !closed, child.isAlive, !mailbox.isControlClosed else { throw HostFailure("Original browser owner retired") }
        let value = try mapping.runtime(at: continuous)
        guard value < deadline else { throw HostFailure("Original browser owner expired") }
        return value
    }

    func finish(browserStore: any SurfaceLedgerStore, speechStore: any SurfaceLedgerStore,
                backend: any SurfaceNativeBackend) throws {
        do {
            guard stream == nil, session == nil else { throw HostFailure("Original browser startup already consumed") }
            _ = try now()
            let transport = try SurfaceSocketTransport(authenticatedDescriptor: surfaceFD, runtimeUID: getuid(), contractProfile: .surface02)
            surfaceFD = -1 // ownership transferred to the transport
            let mapping = mapping
            let clock: () -> UInt64 = { (try? mapping.runtime(at: runtimeContinuousMicros())) ?? UInt64.max }
            stream = try InstalledBrowserSurfaceStream(transport: transport, identity: selection.browserSource,
                catalog: selection.browserCatalog,
                grant: .init(coglet: selection.executor, operations: InstalledBrowserSurfaceStream.operationNames,
                             resources: [], expires: deadline), store: browserStore, mailbox: mailbox, deadline: deadline,
                clock: clock, fence: { [child] in child.terminate(grace: 0) })
            while true {
                _ = try now()
                try stream?.pump()
                var byte: UInt8 = 0
                if try runtimeControlRead(stdoutFD, into: &byte, count: 1) == 1 {
                    if byte == 10 {
                        guard let value = try ClosedWorkJSON.object(stdoutBuffer), Set(value.keys) == ["stage"],
                              value["stage"] as? String == "ready", stream?.isReady == true else {
                            throw HostFailure("Original browser readiness refused")
                        }
                        break
                    }
                    stdoutBuffer.append(byte)
                    guard stdoutBuffer.count <= 4096 else { throw HostFailure("Original browser readiness exceeded bound") }
                }
                usleep(1000)
            }
            Darwin.close(stdoutFD); stdoutFD = -1; stdoutBuffer.removeAll()
            guard let control = child.browserControl else { throw HostFailure("Original browser control unavailable") }
            let peer = try control.makePeer(); self.peer = peer
            let provision = selection.speech
            let names = provision.operationNames.filter { !["intent.request", "intent.cancel", "intent.report"].contains($0) }
            let defs = provision.operations.filter { names.contains($0.name) }
            let session = try SurfaceSession(identity: selection.speechSource, boundCoglets: [selection.origin],
                operations: defs, store: speechStore, backend: backend, contractProfile: provision.profile,
                trustedCatalog: provision.catalog, initialGrants: [.init(coglet: selection.origin, operations: names,
                resources: provision.resources, expires: deadline)], clock: clock)
            self.session = session
            try session.start()
            try peer.consume(session.drain(), session: session)
            try peer.consume(session.drain(), session: session)
            let token = try session.openNativeObservationSession(owner: selection.origin, epoch: session.grantEpoch)
            self.token = token
            ingress = try NativeBrowserSpeechIngressOwner(session: session, token: token, channel: peer.makeChannel(session: session))
            try pump()
        } catch { close(); throw error }
    }

    func pump() throws {
        do {
            _ = try now()
            try stream?.pump()
            if let session, let peer {
                try peer.consume(session.drain(), session: session)
                try session.tick()
                try peer.consume(session.drain(), session: session)
                _ = try ingress?.reconcileTerminal()
            }
            _ = try now()
        } catch { close(); throw error }
    }
    func admitOriginalCall(turn: String) throws {
        do {
            _ = try now()
            guard let ingress else { throw HostFailure("Original browser ingress unavailable") }
            try ingress.admitOriginalCall(turn: turn)
            try pump()
        } catch { close(); throw error }
    }
    func sendMedia(_ command: RuntimeBrowserMediaCommand) throws {
        struct Request: Encodable { let op = "media"; let command: RuntimeBrowserMediaCommand }
        do {
            _ = try now()
            guard session != nil, let control = child.browserControl else { throw HostFailure("Original browser media unavailable") }
            let reply = try control.request(Array(JSONEncoder().encode(Request(command: command))))
            guard reply == Array("null".utf8) else { throw HostFailure("Original browser media acknowledgement refused") }
            _ = try now()
        } catch { close(); throw error }
    }
    func receiveMedia() throws -> String? {
        do {
            _ = try now()
            guard session != nil, let control = child.browserControl else { throw HostFailure("Original browser media unavailable") }
            let reply = try control.request(Array("{\"op\":\"receive_media\"}".utf8))
            let result = try mediaReceiver.consume(Data(reply))
            _ = try now(); return result
        } catch { close(); throw error }
    }
    func pendingDecisions() throws -> RuntimeBrowserPendingDecisions {
        do {
            _ = try now()
            guard session != nil, let admin = child.browserAdministrator else { throw HostFailure("Original browser administrator unavailable") }
            let pending = try admin.pending()
            _ = try now()
            return .init(execution: pending.execution, disclosure: pending.disclosure)
        } catch { close(); throw error }
    }
    func decide(_ decision: RuntimeBrowserDecision, request: String, allow: Bool) throws {
        do {
            _ = try now()
            guard session != nil, let admin = child.browserAdministrator else { throw HostFailure("Original browser administrator unavailable") }
            try admin.decide(decision == .execution ? .execution : .disclosure, request: request, allow: allow)
            _ = try now()
        } catch { close(); throw error }
    }
    func close() {
        guard !closed else { return }; closed = true
        // EXACT child reap precedes every SDK/native mailbox teardown, even if
        // the SDK channel was never constructed or its synchronous fence fails.
        child.terminate(grace: 0)
        ingress?.invalidate(); ingress = nil; peer?.fence(); peer = nil
        session?.disconnect(); session = nil; token = nil
        stream?.close(); stream = nil; mailbox.retire()
        if stdoutFD >= 0 { Darwin.close(stdoutFD); stdoutFD = -1 }
        if surfaceFD >= 0 { Darwin.close(surfaceFD); surfaceFD = -1 }
    }
    deinit { close() }
}

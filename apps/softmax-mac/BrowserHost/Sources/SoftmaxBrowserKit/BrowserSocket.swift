import Foundation
import Darwin

/// Blocking, framed (4-byte big-endian length) connection over an AF_UNIX stream socket.
/// Thread-safe for one reader thread plus any number of senders.
public final class BrowserBridgeConnection: @unchecked Sendable {
    public let fd: Int32
    private let writeLock = NSLock()
    private let stateLock = NSLock()
    private var closed = false

    public init(fd: Int32) {
        self.fd = fd
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
    }

    deinit { close() }

    public var isClosed: Bool { stateLock.lock(); defer { stateLock.unlock() }; return closed }

    public func setTimeouts(seconds: Int) {
        var tv = timeval(tv_sec: seconds, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    }

    public func clearTimeouts() { setTimeouts(seconds: 0) }

    public func send(_ payload: Data) throws {
        let frame = try BrowserFraming.encodeSocket(payload)
        writeLock.lock(); defer { writeLock.unlock() }
        guard !isClosed else { throw BrowserBridgeError.unavailable("connection closed") }
        try BrowserIO.writeAll(fd: fd, data: frame)
    }

    /// Returns nil at clean EOF (peer closed between frames).
    public func receive(maxBytes: Int) throws -> Data? {
        guard let header = try BrowserIO.readExactly(fd: fd, count: 4, allowEOFAtStart: true) else { return nil }
        let length = BrowserFraming.decodeSocketLength(header)
        guard length <= maxBytes else { throw BrowserBridgeError.resourceExhausted("frame too large") }
        if length == 0 { return Data() }
        guard let body = try BrowserIO.readExactly(fd: fd, count: length, allowEOFAtStart: false) else {
            throw BrowserBridgeError.unavailable("truncated frame")
        }
        return body
    }

    public func close() {
        stateLock.lock()
        let wasClosed = closed
        closed = true
        stateLock.unlock()
        if !wasClosed {
            shutdown(fd, SHUT_RDWR)
            Darwin.close(fd)
        }
    }
}

public enum BrowserIO {
    public static func writeAll(fd: Int32, data: Data) throws {
        var offset = 0
        let total = data.count
        try data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            while offset < total {
                let n = Darwin.write(fd, raw.baseAddress!.advanced(by: offset), total - offset)
                if n < 0 {
                    if errno == EINTR { continue }
                    throw BrowserBridgeError.unavailable("write failed")
                }
                offset += n
            }
        }
    }

    public static func readExactly(fd: Int32, count: Int, allowEOFAtStart: Bool) throws -> Data? {
        var buffer = Data(count: count)
        var offset = 0
        while offset < count {
            let n = buffer.withUnsafeMutableBytes { (raw: UnsafeMutableRawBufferPointer) -> Int in
                Darwin.read(fd, raw.baseAddress!.advanced(by: offset), count - offset)
            }
            if n < 0 {
                if errno == EINTR { continue }
                throw BrowserBridgeError.unavailable("read failed")
            }
            if n == 0 {
                if offset == 0 && allowEOFAtStart { return nil }
                throw BrowserBridgeError.unavailable("unexpected end of stream")
            }
            offset += n
        }
        return buffer
    }
}

// MARK: - Hello handshake

public struct BrowserHello: Sendable, Equatable {
    public let token: String
    public let browser: BrowserKind
    public let extensionOrigin: String

    public init(token: String, browser: BrowserKind, extensionOrigin: String) {
        self.token = token; self.browser = browser; self.extensionOrigin = extensionOrigin
    }

    public func encoded() throws -> Data {
        try BrowserJSON.object([
            "type": .string("hello"), "protocol": .int(BrowserTrust.protocolVersion),
            "token": .string(token), "browser": .string(browser.rawValue),
            "extension_origin": .string(extensionOrigin)
        ]).serialized()
    }

    public static func decode(_ data: Data) throws -> BrowserHello {
        let json = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxHelloBytes)
        guard case .object(let fields) = json else { throw BrowserBridgeError.invalidArgument("hello") }
        try BrowserOperationPolicy.closed(fields, required: ["type", "protocol", "token", "browser", "extension_origin"], optional: [])
        guard fields["type"]?.stringValue == "hello", fields["protocol"]?.intValue == BrowserTrust.protocolVersion,
              let token = fields["token"]?.stringValue, BrowserRunDirectory.isValidToken(token),
              let browserRaw = fields["browser"]?.stringValue, let browser = BrowserKind(rawValue: browserRaw),
              let origin = fields["extension_origin"]?.stringValue, origin.utf8.count <= 128 else {
            throw BrowserBridgeError.invalidArgument("hello")
        }
        return BrowserHello(token: token, browser: browser, extensionOrigin: origin)
    }

    public static let readyFrame: Data = Data(#"{"type":"ready"}"#.utf8)
}

// MARK: - Server (Softmax.app side)

public struct BrowserServerConfiguration: Sendable {
    public let runDirectory: BrowserRunDirectory
    public let token: String
    public let trust: BrowserTrust
    public let verifier: any CodeSigningVerifier
    /// Consulted per connection: only paired browsers may connect.
    public let enabledBrowsers: @Sendable () -> Set<BrowserKind>

    public init(runDirectory: BrowserRunDirectory, token: String, trust: BrowserTrust,
                verifier: any CodeSigningVerifier, enabledBrowsers: @escaping @Sendable () -> Set<BrowserKind>) {
        self.runDirectory = runDirectory
        self.token = token
        self.trust = trust
        self.verifier = verifier
        self.enabledBrowsers = enabledBrowsers
    }
}

public struct AuthenticatedBrowserHost: Sendable {
    public let connection: BrowserBridgeConnection
    public let browser: BrowserKind
}

/// Listens on the private 0600 socket. Every connection is checked, in order, for:
/// same UID (getpeereid), code signature of the *running* peer against
/// `identifier "com.softmax.browser-host"` + our own Team ID (audit token), the
/// per-session bearer token (constant time), and that the claimed browser is
/// paired and fully pinned. Anything else is closed without a reply.
public final class BrowserSocketServer: @unchecked Sendable {
    /// One `accept(2)`: the client descriptor, or -1 and its errno. Tests replace it to fail on demand.
    public typealias Accept = @Sendable (_ listenFD: Int32) -> (fd: Int32, error: Int32)
    public static let systemAccept: Accept = { listenFD in
        let fd = Darwin.accept(listenFD, nil, nil)
        return (fd, fd < 0 ? errno : 0)
    }

    private let configuration: BrowserServerConfiguration
    private let acceptClient: Accept
    private let onFailure: @Sendable (BrowserSocketServer) -> Void
    private let onHost: @Sendable (AuthenticatedBrowserHost) -> Void
    private let lock = NSLock()
    private var running = false

    /// `onFailure` is called once, from the accept thread, if the server stops listening by itself.
    /// Its owner should then `stop()` it and start another one.
    public init(configuration: BrowserServerConfiguration, acceptClient: @escaping Accept = BrowserSocketServer.systemAccept,
                onFailure: @escaping @Sendable (BrowserSocketServer) -> Void = { _ in },
                onHost: @escaping @Sendable (AuthenticatedBrowserHost) -> Void) {
        self.configuration = configuration
        self.acceptClient = acceptClient
        self.onFailure = onFailure
        self.onHost = onHost
    }

    public var socketPath: String { configuration.runDirectory.socketURL.path }

    public func start() throws {
        guard let team = configuration.verifier.selfTeamID() else {
            throw BrowserBridgeError.permissionDenied("Softmax is not Developer-ID/team signed; browser bridge stays off")
        }
        _ = try CodeRequirement(identifier: BrowserTrust.hostIdentifier, teamID: team)   // validate early
        try configuration.runDirectory.prepare()
        try configuration.runDirectory.writeToken(configuration.token)

        let path = socketPath
        var address = sockaddr_un()
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard path.utf8.count < capacity else { throw BrowserBridgeError.unavailable("run directory path too long for a socket") }

        // Only replace a stale socket that we own.
        var existing = stat()
        if lstat(path, &existing) == 0 {
            guard (existing.st_mode & S_IFMT) == S_IFSOCK, existing.st_uid == geteuid() else {
                throw BrowserBridgeError.permissionDenied("unexpected file at socket path")
            }
            unlink(path)
        }

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw BrowserBridgeError.unavailable("socket failed") }
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: capacity) { dest in
                _ = path.withCString { strncpy(dest, $0, capacity - 1) }
            }
        }
        let previousMask = umask(0o177)
        let bound = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        umask(previousMask)
        guard bound == 0, chmod(path, 0o600) == 0 else {
            Darwin.close(fd); throw BrowserBridgeError.unavailable("bind failed")
        }
        var bound_info = stat()
        guard lstat(path, &bound_info) == 0, (bound_info.st_mode & S_IFMT) == S_IFSOCK,
              (bound_info.st_mode & 0o7777) == 0o600, bound_info.st_uid == geteuid(), listen(fd, 8) == 0 else {
            Darwin.close(fd); unlink(path); throw BrowserBridgeError.unavailable("socket permissions rejected")
        }

        lock.lock(); running = true; lock.unlock()
        let thread = Thread { [weak self] in self?.acceptLoop(listenFD: fd) }
        thread.name = "softmax.browser.accept"
        thread.start()
    }

    public func stop() {
        lock.lock()
        running = false
        lock.unlock()
        // The accept thread owns and closes the listening fd (avoids closing an fd another thread is
        // blocked on, or racing fd reuse). Remove the socket and token immediately.
        unlink(socketPath)
        configuration.runDirectory.removeToken()
    }

    private func acceptLoop(listenFD: Int32) {
        defer { Darwin.close(listenFD) }
        while true {
            lock.lock(); let alive = running; lock.unlock()
            if !alive { return }
            var descriptor = pollfd(fd: listenFD, events: Int16(POLLIN), revents: 0)
            let ready = poll(&descriptor, 1, 200)
            if ready == 0 { continue }
            var failure = ready < 0 ? errno : 0
            if ready > 0 {
                let (client, error) = acceptClient(listenFD)
                if client >= 0 {
                    lock.lock(); let stillAlive = running; lock.unlock()
                    if !stillAlive { Darwin.close(client); return }
                    let thread = Thread { [weak self] in self?.handshake(fd: client) }
                    thread.name = "softmax.browser.handshake"
                    thread.start()
                    continue
                }
                failure = error
            }
            guard let pause = Self.pauseBeforeRetry(after: failure) else { break }
            if pause > 0 { Thread.sleep(forTimeInterval: pause) }
        }
        // The listener is unusable. Say so, unless `stop()` got here first.
        lock.lock(); let wasRunning = running; running = false; lock.unlock()
        if wasRunning { onFailure(self) }
    }

    /// Seconds to wait before listening again, or nil when the listener cannot recover.
    private static func pauseBeforeRetry(after error: Int32) -> TimeInterval? {
        switch error {
        // One client's connection, or an interrupted call.
        case EINTR, EAGAIN, ECONNABORTED, EPROTO: return 0
        // Out of descriptors or memory. The client stays queued, so polling again at once would spin.
        case EMFILE, ENFILE, ENOBUFS, ENOMEM: return 0.1
        default: return nil
        }
    }

    private func handshake(fd: Int32) {
        let connection = BrowserBridgeConnection(fd: fd)
        connection.setTimeouts(seconds: 5)
        do {
            let host = try authenticate(connection)
            connection.clearTimeouts()
            onHost(host)
        } catch {
            connection.close()   // no reply: unauthenticated peers learn nothing
        }
    }

    /// Exposed for tests (over a socketpair/real socket) so the policy is exercised without sleeping on timers.
    public func authenticate(_ connection: BrowserBridgeConnection) throws -> AuthenticatedBrowserHost {
        let peer = try BrowserPeer.identity(of: connection.fd)
        guard let team = configuration.verifier.selfTeamID() else {
            throw BrowserBridgeError.permissionDenied("unsigned")
        }
        try configuration.verifier.verify(peer: peer, requirement: try CodeRequirement(identifier: BrowserTrust.hostIdentifier, teamID: team))
        guard let raw = try connection.receive(maxBytes: BrowserLimits.maxHelloBytes) else {
            throw BrowserBridgeError.permissionDenied("no hello")
        }
        let hello = try BrowserHello.decode(raw)
        guard BrowserRunDirectory.tokensEqual(hello.token, configuration.token) else {
            throw BrowserBridgeError.permissionDenied("token rejected")
        }
        guard let entry = configuration.trust.entry(for: hello.browser), entry.unavailableReason == nil,
              entry.extensionOrigin == hello.extensionOrigin,
              configuration.enabledBrowsers().contains(hello.browser) else {
            throw BrowserBridgeError.permissionDenied("browser not enabled")
        }
        try connection.send(BrowserHello.readyFrame)
        return AuthenticatedBrowserHost(connection: connection, browser: hello.browser)
    }
}

// MARK: - Client (SoftmaxBrowserHost side)

public enum BrowserSocketClient {
    /// Connects, verifies the *server* (same UID + signed Softmax.app of our own team) BEFORE
    /// sending the bearer token, then performs the hello handshake.
    public static func connect(runDirectory: BrowserRunDirectory, hello makeHello: (String) throws -> BrowserHello,
                               verifier: any CodeSigningVerifier) throws -> BrowserBridgeConnection {
        let token = try runDirectory.readToken()
        let path = runDirectory.socketURL.path
        var info = stat()
        guard lstat(path, &info) == 0, (info.st_mode & S_IFMT) == S_IFSOCK, info.st_uid == geteuid(),
              (info.st_mode & 0o7777) == 0o600 else {
            throw BrowserBridgeError.permissionDenied("socket rejected")
        }
        var address = sockaddr_un()
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard path.utf8.count < capacity else { throw BrowserBridgeError.unavailable("path too long") }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw BrowserBridgeError.unavailable("socket failed") }
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: capacity) { dest in
                _ = path.withCString { strncpy(dest, $0, capacity - 1) }
            }
        }
        let status = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard status == 0 else { Darwin.close(fd); throw BrowserBridgeError.unavailable("Softmax is not running") }
        let connection = BrowserBridgeConnection(fd: fd)
        do {
            connection.setTimeouts(seconds: 5)
            let peer = try BrowserPeer.identity(of: fd)
            guard let team = verifier.selfTeamID() else { throw BrowserBridgeError.permissionDenied("unsigned host") }
            try verifier.verify(peer: peer, requirement: try CodeRequirement(identifier: BrowserTrust.appIdentifier, teamID: team))
            try connection.send(try makeHello(token).encoded())
            guard let ready = try connection.receive(maxBytes: 256), ready == BrowserHello.readyFrame else {
                throw BrowserBridgeError.permissionDenied("handshake rejected")
            }
            connection.clearTimeouts()
            return connection
        } catch {
            connection.close()
            throw error
        }
    }
}

import Darwin
import Foundation

/// Local `AF_UNIX` server (`<hub_root>/auth.sock`) serving fresh Cogora auth headers to the bundled `coglet-hub`.
/// Peer UID is checked via `getpeereid`; socket path is strictly validated `< 104` bytes and `0600`.
final class CogoraTokenServer: @unchecked Sendable {
    typealias Provider = @Sendable (String?) async -> CogoraCredential?

    let socketPath: String
    private let provider: Provider
    private let queue = DispatchQueue(label: "com.softmax.app.cogora-token-server", qos: .userInitiated, attributes: .concurrent)
    private let stateLock = NSLock()
    private var listenFD: Int32 = -1
    private var acceptSource: DispatchSourceRead?

    init(socketPath: String, provider: @escaping Provider) {
        self.socketPath = socketPath
        self.provider = provider
    }

    deinit {
        stop()
    }

    func start() throws {
        stateLock.lock()
        defer { stateLock.unlock() }
        if listenFD >= 0 { return }

        var addr = sockaddr_un()
        let pathBytes = Array(socketPath.utf8)
        guard !pathBytes.isEmpty, pathBytes.count < MemoryLayout.size(ofValue: addr.sun_path) else {
            throw POSIXError(.ENAMETOOLONG)
        }

        _ = Darwin.unlink(socketPath)
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
        _ = fcntl(fd, F_SETFL, O_NONBLOCK)

        addr.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &addr.sun_path) { dest in
            for (index, byte) in pathBytes.enumerated() { dest[index] = byte }
            dest[pathBytes.count] = 0
        }

        let bound = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.bind(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0 else {
            let err = errno
            Darwin.close(fd)
            throw POSIXError(POSIXErrorCode(rawValue: err) ?? .EADDRINUSE)
        }
        guard Darwin.chmod(socketPath, 0o600) == 0, Darwin.listen(fd, 16) == 0 else {
            let err = errno
            Darwin.close(fd)
            _ = Darwin.unlink(socketPath)
            throw POSIXError(POSIXErrorCode(rawValue: err) ?? .EIO)
        }

        listenFD = fd
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        source.setEventHandler { [weak self] in
            self?.acceptPending(listenFD: fd)
        }
        source.setCancelHandler {
            Darwin.close(fd)
        }
        acceptSource = source
        source.resume()
    }

    func stop() {
        stateLock.lock()
        let source = acceptSource
        let fd = listenFD
        acceptSource = nil
        listenFD = -1
        stateLock.unlock()

        if let source {
            source.cancel()
        } else if fd >= 0 {
            Darwin.close(fd)
        }
        _ = Darwin.unlink(socketPath)
    }

    private func acceptPending(listenFD: Int32) {
        while true {
            let clientFD = Darwin.accept(listenFD, nil, nil)
            if clientFD < 0 {
                if errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR { break }
                break
            }
            _ = fcntl(clientFD, F_SETFD, FD_CLOEXEC)
            // macOS accept() inherits O_NONBLOCK from listenFD; clear it so SO_RCVTIMEO/SO_SNDTIMEO apply.
            let flags = fcntl(clientFD, F_GETFL, 0)
            if flags >= 0 { _ = fcntl(clientFD, F_SETFL, flags & ~O_NONBLOCK) }
            var noSigPipe: Int32 = 1
            _ = setsockopt(clientFD, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
            queue.async { [provider] in
                Self.handle(clientFD: clientFD, provider: provider)
            }
        }
    }

    private static func handle(clientFD: Int32, provider: @escaping Provider) {
        var tv = timeval(tv_sec: 2, tv_usec: 0)
        _ = setsockopt(clientFD, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        _ = setsockopt(clientFD, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        var peerUID: uid_t = 0
        var peerGID: gid_t = 0
        guard getpeereid(clientFD, &peerUID, &peerGID) == 0, peerUID == geteuid() else {
            Darwin.close(clientFD)
            return
        }

        var received = Data()
        var buf = [UInt8](repeating: 0, count: 4096)
        while received.count < 16 * 1024 {
            let n = Darwin.read(clientFD, &buf, min(buf.count, 16 * 1024 - received.count))
            if n < 0 && errno == EINTR { continue }
            if n <= 0 { break }
            received.append(contentsOf: buf.prefix(n))
            if buf.prefix(n).contains(0x0A) { break }
        }

        let line = String(decoding: received, as: UTF8.self)
            .split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: true)
            .first.map(String.init) ?? ""
        var rejected: String?
        if let data = line.data(using: .utf8),
           let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
            if let value = json["rejected"] as? String, !value.isEmpty {
                rejected = value
            }
        }

        Task {
            defer { Darwin.close(clientFD) }
            let payload: [String: String]
            if let credential = await provider(rejected) {
                payload = ["header": credential.socketHeaderName, "value": credential.headerValue]
            } else {
                payload = ["error": "signed_out"]
            }
            guard var out = try? JSONSerialization.data(withJSONObject: payload) else { return }
            out.append(0x0A)
            out.withUnsafeBytes { bytes in
                guard let base = bytes.baseAddress else { return }
                var offset = 0
                while offset < bytes.count {
                    let written = Darwin.write(clientFD, base.advanced(by: offset), bytes.count - offset)
                    if written < 0 && errno == EINTR { continue }
                    if written <= 0 { break }
                    offset += written
                }
            }
        }
    }
}

import Foundation
#if canImport(Darwin)
import Darwin
import dnssd
#else
import Glibc
#endif

/// Credential-free HTTPS GET transport. Each hop resolves and pins a public IPv4 address;
/// curl retains the URL hostname for TLS verification/SNI. No ambient proxy or curl config.
/// Redirects are handled here, not by curl. IPv6-only origins fail closed for now.
public enum WebHTTP {
    public struct Response: Sendable {
        public let url: URL
        public let mime: String
        public let data: Data
        public var apiError: String? = nil
    }
    public static let maxBytes = 512 * 1024

    public static func isPublicIPv4(_ address: String) -> Bool {
        let raw = address.split(separator: ".", omittingEmptySubsequences: false)
        let parts = raw.compactMap { UInt8($0) }
        guard raw.count == 4, parts.count == 4 else { return false }
        let a = parts[0], b = parts[1], c = parts[2]
        return !(a == 0 || a == 10 || a == 127 || a >= 224
            || (a == 100 && (64...127).contains(b)) || (a == 169 && b == 254)
            || (a == 172 && (16...31).contains(b)) || (a == 192 && b == 168)
            || (a == 192 && b == 0 && (c == 0 || c == 2)) || (a == 192 && b == 88 && c == 99)
            || (a == 198 && (b == 18 || b == 19))
            || (a == 198 && b == 51 && c == 100) || (a == 203 && b == 0 && c == 113))
    }

    // DNSServiceRef owns cancellable resolver work, not a blocking getaddrinfo worker.
    // Every callback, completion and deallocation is serialized on this queue.
    #if canImport(Darwin)
    private final class Resolution: @unchecked Sendable {
        let queue = DispatchQueue(label: "Softmax.web-dns")
        var service: DNSServiceRef?
        var continuation: CheckedContinuation<[String], Error>?
        var addresses: [String] = []
        var cancelled = false

        func finish(_ result: Result<[String], Error>) {
            if let service { DNSServiceRefDeallocate(service); self.service = nil }
            let pending = continuation
            continuation = nil
            pending?.resume(with: result)
        }

        func cancel() {
            queue.async {
                self.cancelled = true
                self.finish(.failure(CancellationError()))
            }
        }

        func resolve(_ host: String) async throws -> [String] {
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { pending in
                    queue.async {
                        self.continuation = pending
                        guard !self.cancelled else { self.finish(.failure(CancellationError())); return }
                        let status = DNSServiceGetAddrInfo(&self.service, 0, 0,
                            DNSServiceProtocol(kDNSServiceProtocol_IPv4), host, { _, flags, _, error, _, address, _, context in
                                guard let context else { return }
                                let owner = Unmanaged<Resolution>.fromOpaque(context).takeUnretainedValue()
                                guard error == 0, let address else {
                                    owner.finish(.failure(WebToolFailure.unavailable)); return
                                }
                                var buffer = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                                guard getnameinfo(address, socklen_t(address.pointee.sa_len), &buffer,
                                                  socklen_t(buffer.count), nil, 0, NI_NUMERICHOST) == 0 else {
                                    owner.finish(.failure(WebToolFailure.unavailable)); return
                                }
                                let ip = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
                                // Check every delivered address, including earlier entries in a batch.
                                guard isPublicIPv4(ip) else { owner.finish(.failure(WebToolFailure.invalidURL)); return }
                                owner.addresses.append(ip)
                                if flags & DNSServiceFlags(kDNSServiceFlagsMoreComing) == 0 {
                                    owner.finish(.success(owner.addresses))
                                }
                            }, Unmanaged.passUnretained(self).toOpaque())
                        guard status == 0, let service = self.service,
                              DNSServiceSetDispatchQueue(service, self.queue) == 0 else {
                            self.finish(.failure(WebToolFailure.unavailable)); return
                        }
                    }
                }
            } onCancel: { self.cancel() }
        }
    }

    #endif

    struct Network: Sendable {
        var resolve: @Sendable (String) async throws -> [String] = { host in
            #if canImport(Darwin)
            return try await Resolution().resolve(host)
            #else
            // The app is Darwin-only; portable tests inject resolution. Fail closed.
            throw WebToolFailure.unavailable
            #endif
        }
        var now: @Sendable () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }
        var sleep: @Sendable (TimeInterval) async throws -> Void = { seconds in
            try await Task.sleep(for: .seconds(seconds))
        }
        var transfer: @Sendable (URL, String, TimeInterval) async throws -> Data = { url, address, remaining in
            let transfer = Transfer()
            return try await withTaskCancellationHandler {
                try await Task.detached { try transfer.run(url, address: address, remaining: remaining) }.value
            } onCancel: { transfer.cancel() }
        }
    }

    /// Cancellation can arrive before or after launch; the lock closes that race.
    private final class Transfer: @unchecked Sendable {
        private let lock = NSLock()
        private var process: Process?
        private var cancelled = false
        func cancel() {
            lock.lock(); defer { lock.unlock() }
            cancelled = true
            if let process, process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
        }
        func run(_ url: URL, address: String, remaining: TimeInterval) throws -> Data {
            try Task.checkCancellation()
            let host = url.host!
            let child = Process(), pipe = Pipe()
            child.executableURL = URL(fileURLWithPath: "/usr/bin/curl")
            child.environment = ["PATH": "/usr/bin:/bin", "LANG": "C"]
            child.arguments = ["--disable", "--silent", "--globoff", "--noproxy", "*", "--proto", "=https",
                               "--max-time", String(remaining), "--connect-timeout", String(min(5, remaining)), "--max-filesize", String(maxBytes),
                               "--resolve", "\(host):443:\(address)", "--include", "--user-agent", "SoftmaxApp/1.0 (public web reader)", "--request", "GET",
                               "--header", "Accept: text/html,text/plain,application/json,text/markdown", "--url", url.absoluteString]
            child.standardOutput = pipe
            child.standardError = FileHandle.nullDevice
            lock.lock()
            if cancelled { lock.unlock(); throw CancellationError() }
            do { try child.run(); process = child; lock.unlock() }
            catch { lock.unlock(); throw error }
            defer {
                // A read failure must not leave a child or pipe alive either.
                lock.lock()
                if child.isRunning { _ = kill(child.processIdentifier, SIGKILL) }
                process = nil
                lock.unlock()
                child.waitUntilExit()
                try? pipe.fileHandleForReading.close()
            }
            var data = Data()
            while let chunk = try pipe.fileHandleForReading.read(upToCount: 8192), !chunk.isEmpty {
                data.append(chunk)
                if data.count > maxBytes + 16_384 {
                    cancel(); child.waitUntilExit(); throw WebToolFailure.tooLarge
                }
            }
            child.waitUntilExit()
            lock.lock(); let wasCancelled = cancelled; process = nil; lock.unlock()
            if wasCancelled { throw CancellationError() }
            if child.terminationStatus == 63 { throw WebToolFailure.tooLarge }
            guard child.terminationStatus == 0 else { throw WebToolFailure.unavailable }
            return data
        }
    }

    public static func get(_ initial: URL) async throws -> Response {
        try await get(initial, network: Network())
    }

    static func get(_ initial: URL, network: Network) async throws -> Response {
        let deadline = network.now() + 15
        // Structured cancellation joins the resolver's cleanup before returning. There is
        // no orphaned getaddrinfo task; expiry cancels DNSServiceRef or the current curl.
        return try await withThrowingTaskGroup(of: Response.self) { group in
            group.addTask {
                try await get(initial) { url in
                    try Task.checkCancellation()
                    guard network.now() < deadline else { throw WebToolFailure.unavailable }
                    let addresses = try await network.resolve(url.host!)
                    try Task.checkCancellation()
                    guard !addresses.isEmpty, addresses.allSatisfy(isPublicIPv4) else { throw WebToolFailure.invalidURL }
                    let remaining = deadline - network.now()
                    guard remaining > 0 else { throw WebToolFailure.unavailable }
                    let raw = try await network.transfer(url, addresses[0], remaining)
                    try Task.checkCancellation()
                    guard network.now() < deadline else { throw WebToolFailure.unavailable }
                    return raw
                }
            }
            group.addTask {
                try await network.sleep(max(0, deadline - network.now()))
                throw WebToolFailure.unavailable
            }
            defer { group.cancelAll() }
            guard let response = try await group.next() else { throw WebToolFailure.unavailable }
            return response
        }
    }

    // Test seam around one pinned hop, not URL admission or redirect policy.
    static func get(_ initial: URL, hop: @Sendable (URL) async throws -> Data) async throws -> Response {
        var url = try WebTools.publicURL(initial.absoluteString)
        for index in 0...3 {
            try Task.checkCancellation()
            let raw = try await hop(url)
            try Task.checkCancellation()
            // Informational blocks (e.g. 103 Early Hints) precede the final response.
            // The 16 KiB limit covers all header blocks together, which also bounds their number.
            var start = raw.startIndex
            var lines: [String] = []
            var status = 0
            repeat {
                guard let split = raw.range(of: Data("\r\n\r\n".utf8), in: start..<raw.endIndex),
                      split.lowerBound - raw.startIndex <= 16_384,
                      let header = String(data: raw[start..<split.lowerBound], encoding: .utf8) else { throw WebToolFailure.unavailable }
                lines = header.components(separatedBy: "\r\n")
                status = lines[0].split(separator: " ").dropFirst().first.flatMap { Int($0) } ?? 0
                start = split.upperBound
            } while (100...199).contains(status) && status != 101
            var headers: [String: String] = [:]
            for line in lines.dropFirst() {
                guard let colon = line.firstIndex(of: ":") else { continue }
                let key = line[..<colon].lowercased()
                guard ["location", "content-type", "mediawiki-api-error"].contains(key) else { continue }
                guard headers[key] == nil else { throw WebToolFailure.unavailable }
                headers[key] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            }
            if [301, 302, 303, 307, 308].contains(status) {
                guard index < 3, let location = headers["location"],
                      let next = URL(string: location, relativeTo: url)?.absoluteURL else { throw WebToolFailure.invalidURL }
                url = try WebTools.publicURL(next.absoluteString)
                continue
            }
            guard (200...299).contains(status) else { throw WebToolFailure.unavailable }
            let body = Data(raw[start...])
            guard body.count <= maxBytes else { throw WebToolFailure.tooLarge }
            let mime = headers["content-type"]?.split(separator: ";").first.map(String.init)?.lowercased() ?? ""
            return Response(url: url, mime: mime, data: body, apiError: headers["mediawiki-api-error"])
        }
        throw WebToolFailure.unavailable
    }
}

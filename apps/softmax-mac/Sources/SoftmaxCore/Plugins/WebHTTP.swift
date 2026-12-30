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

    private static func resolve(_ host: String) throws -> String {
        var hints = addrinfo()
        hints.ai_family = AF_INET
        var first: UnsafeMutablePointer<addrinfo>?
        guard getaddrinfo(host, nil, &hints, &first) == 0, let first else { throw WebToolFailure.unavailable }
        defer { freeaddrinfo(first) }
        var cursor: UnsafeMutablePointer<addrinfo>? = first
        var addresses: [String] = []
        while let entry = cursor {
            var buffer = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            guard getnameinfo(entry.pointee.ai_addr, entry.pointee.ai_addrlen, &buffer,
                              socklen_t(buffer.count), nil, 0, NI_NUMERICHOST) == 0 else { throw WebToolFailure.invalidURL }
            let address = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            guard isPublicIPv4(address) else { throw WebToolFailure.invalidURL }
            addresses.append(address)
            cursor = entry.pointee.ai_next
        }
        guard let address = addresses.first else { throw WebToolFailure.unavailable }
        return address
    }

    /// Cancellation can arrive before or after launch; the lock closes that race.
    private final class Transfer: @unchecked Sendable {
        private let lock = NSLock()
        private var process: Process?
        private var cancelled = false
        func cancel() {
            lock.lock(); defer { lock.unlock() }
            cancelled = true
            if let process, process.isRunning { process.terminate() }
        }
        func run(_ url: URL) throws -> Data {
            try Task.checkCancellation()
            let host = url.host!
            let address = try resolve(host)
            let child = Process(), pipe = Pipe()
            child.executableURL = URL(fileURLWithPath: "/usr/bin/curl")
            child.environment = ["PATH": "/usr/bin:/bin", "LANG": "C"]
            child.arguments = ["--disable", "--silent", "--globoff", "--noproxy", "*", "--proto", "=https",
                               "--max-time", "15", "--connect-timeout", "5", "--max-filesize", String(maxBytes),
                               "--resolve", "\(host):443:\(address)", "--include", "--user-agent", "SoftmaxApp/1.0 (public web reader)", "--request", "GET",
                               "--header", "Accept: text/html,text/plain,application/json,text/markdown", "--url", url.absoluteString]
            child.standardOutput = pipe
            child.standardError = FileHandle.nullDevice
            lock.lock()
            if cancelled { lock.unlock(); throw CancellationError() }
            do { try child.run(); process = child; lock.unlock() }
            catch { lock.unlock(); throw error }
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
        try await get(initial) { url in
            let transfer = Transfer()
            return try await withTaskCancellationHandler {
                try await Task.detached { try transfer.run(url) }.value
            } onCancel: { transfer.cancel() }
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
                guard ["location", "content-type"].contains(key) else { continue }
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
            return Response(url: url, mime: mime, data: body)
        }
        throw WebToolFailure.unavailable
    }
}

import Foundation
import Darwin

/// Pumps Chromium native-messaging frames (stdin/stdout, 4-byte LE length) to and from the
/// authenticated private socket. It forwards only well-formed extension -> app messages
/// (response, frame, event, kill); anything else terminates the helper.
public final class BrowserHostRelay: @unchecked Sendable {
    private let nativeIn: Int32
    private let nativeOut: Int32
    private let connection: BrowserBridgeConnection
    private let done = DispatchSemaphore(value: 0)
    private let outLock = NSLock()

    public init(nativeIn: Int32, nativeOut: Int32, connection: BrowserBridgeConnection) {
        self.nativeIn = nativeIn
        self.nativeOut = nativeOut
        self.connection = connection
    }

    /// Blocks until either direction ends, then closes the socket.
    public func run() {
        let up = Thread { [self] in
            defer { done.signal() }
            while true {
                do {
                    guard let header = try BrowserIO.readExactly(fd: nativeIn, count: 4, allowEOFAtStart: true) else { return }
                    let length = BrowserFraming.decodeNativeLength(header)
                    guard length > 0, length <= BrowserLimits.maxFromBrowserMessageBytes,
                          let body = try BrowserIO.readExactly(fd: nativeIn, count: length, allowEOFAtStart: false) else { return }
                    _ = try BrowserEnvelope.decodeInbound(body, disabledReasons: true)   // validate shape; the app checks per-request opt-in
                    try connection.send(body)
                } catch { return }
            }
        }
        let down = Thread { [self] in
            defer { done.signal() }
            while true {
                do {
                    guard let body = try connection.receive(maxBytes: BrowserLimits.maxToBrowserMessageBytes) else { return }
                    let frame = try BrowserFraming.encodeNative(body)
                    outLock.lock(); defer { outLock.unlock() }
                    try BrowserIO.writeAll(fd: nativeOut, data: frame)
                } catch { return }
            }
        }
        up.name = "softmax.browser.relay.up"; down.name = "softmax.browser.relay.down"
        up.start(); down.start()
        done.wait()
        connection.close()
    }
}

public enum BrowserHostMain {
    public enum ExitCode: Int32 {
        case ok = 0
        case usage = 64
        case untrustedParent = 77
        case wrongExtension = 78
        case appUnavailable = 69
    }

    /// Entry point for `SoftmaxBrowserHost`. Every failure exits before any byte is read
    /// from or written to the browser, and before the bearer token leaves the process.
    public static func run(
        arguments: [String],
        parentPID: Int32,
        trust: BrowserTrust,
        verifier: any CodeSigningVerifier,
        runDirectory: BrowserRunDirectory,
        nativeIn: Int32,
        nativeOut: Int32,
        log: (String) -> Void
    ) -> ExitCode {
        guard arguments.count >= 2, arguments[1].hasPrefix("chrome-extension://") else {
            log("usage: launched without an extension origin"); return .usage
        }
        let origin = arguments[1]

        // 1. Parent must be a known Chromium browser, signed by its pinned Team ID.
        var matched: BrowserTrustEntry?
        for entry in trust.entries where entry.unavailableReason == nil {
            guard let team = entry.teamID,
                  let requirement = try? CodeRequirement(identifier: entry.bundleID, teamID: team) else { continue }
            let parent = PeerIdentity(pid: parentPID, uid: UInt32(geteuid()), auditToken: nil)
            if (try? verifier.verify(peer: parent, requirement: requirement)) != nil { matched = entry; break }
        }
        guard let browser = matched else { log("parent process is not a trusted Chromium browser"); return .untrustedParent }

        // 2. The caller extension must be exactly that browser's pinned store ID.
        guard browser.extensionOrigin == origin else { log("extension origin is not pinned"); return .wrongExtension }

        // 3. Connect (server identity verified before the token is sent).
        let connection: BrowserBridgeConnection
        do {
            connection = try BrowserSocketClient.connect(
                runDirectory: runDirectory,
                hello: { BrowserHello(token: $0, browser: browser.kind, extensionOrigin: origin) },
                verifier: verifier)
        } catch {
            log("Softmax app unavailable"); return .appUnavailable
        }
        BrowserHostRelay(nativeIn: nativeIn, nativeOut: nativeOut, connection: connection).run()
        return .ok
    }
}

import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
import SoftmaxBrowser
import SoftmaxBrowserKit
@testable import SoftmaxRuntime
@testable import SoftmaxBrowserRuntime
#if canImport(Darwin)
import Darwin
#endif

private struct CompiledJoinConsent: BrowserConsentPresenting {
    func requestConsent(_ request: BrowserConsentRequest) async -> Bool { false }
    func cancelAll() async {}
}

/// Only the extension's final wire is a fixture. All intermediate operations
/// traverse the production typed BrowserSurfaceOwner/Adapter. No enrollment or
/// real browser effect is asserted, and this fixture cannot approve commit.
private final class CompiledJoinBrowserPeer: BrowserBridgeTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var reply: (@Sendable (Data) -> Void)?
    private var messages: [BrowserJSON] = []
    var operations: [String] { lock.withLock { messages.compactMap { $0["operation"]?.stringValue } } }
    func connect(_ receive: @escaping @Sendable (Data) -> Void) { lock.withLock { reply = receive } }
    func close() {}
    func send(_ data: Data) throws {
        let message = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxToBrowserMessageBytes)
        lock.withLock { messages.append(message) }
        guard let id = message["id"], let operation = message["operation"]?.stringValue else { return }
        let result: BrowserJSON
        switch operation {
        case "task.begin", "task.end", "browser.keep": result = .object([:])
        case "browser.open":
            guard message["args"]?["url"]?.stringValue == "https://example.com/" else {
                throw NativeSurfaceError("invalid_argument")
            }
            result = .object(["tab_id": .int(9), "nav_seq": .int(1), "url": .string("https://example.com/"),
                              "title": .string("PRIVATE_TYPED_CANARY"), "nodes": .array([]), "truncated": .bool(false)])
        default: throw NativeSurfaceError("permission_denied")
        }
        let bytes = try BrowserJSON.object(["id": id, "result": result]).serialized()
        lock.withLock { reply }?(bytes)
    }
}

/// Explicit Mini integration. Ephemeral signed fixture identities and fixture
/// native/browser/provider peers are not deployment credentials or enrollment.
/// Requires an already-built Rust test executable, never cargo/rebuild in-test.
final class InstalledBrowserCompiledJoinTests: XCTestCase {
    @MainActor func testCompiledOwnerThroughTypedMailboxAndOriginalProvider() async throws {
        let env = ProcessInfo.processInfo.environment
        guard let binary = env["COGLET_INSTALLED_OWNER_TEST_BINARY"], let parent = env["COGLET_INSTALLED_SWIFT_ROOT"] else {
            throw XCTSkip("explicit compiled native installed-owner executable/root required")
        }
        let root = URL(fileURLWithPath: parent).appendingPathComponent("s" + String(UUID().uuidString.prefix(6)))
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        let listener = try SurfaceSocketListener(directory: root.appendingPathComponent("b").path,
                                                runtimeUID: getuid(), contractProfile: .surface02)
        defer { listener.close() }
        let metadata = root.appendingPathComponent("m.json")
        let log = root.appendingPathComponent("rust.log")
        FileManager.default.createFile(atPath: log.path, contents: Data())
        let output = try FileHandle(forWritingTo: log)
        defer { try? output.close() }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: binary)
        process.arguments = ["device_harness::installed_browser::installed_owner::installed_router_swift_typed_browser_and_original_provider", "--ignored", "--exact", "--nocapture", "--test-threads=1"]
        var childEnv = env
        childEnv["COGLET_INSTALLED_SWIFT_SOCKET"] = listener.path
        childEnv["COGLET_INSTALLED_SWIFT_METADATA"] = metadata.path
        process.environment = childEnv; process.standardOutput = output; process.standardError = output
        try process.run()
        defer { if process.isRunning { process.terminate() } }
        let until = ContinuousClock.now + .seconds(60)
        var transport: SurfaceSocketTransport?
        while transport == nil && process.isRunning && ContinuousClock.now < until {
            transport = try listener.acceptConnection()
            if transport == nil { try await Task.sleep(for: .milliseconds(5)) }
        }
        let initialLog = String(data: try Data(contentsOf: log), encoding: .utf8) ?? "Rust negotiation failed"
        let socket = try XCTUnwrap(transport, initialLog)
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: metadata)) as? [String: Any])
        let identity = try XCTUnwrap(fields["identity"] as? String)
        let executor = try XCTUnwrap(fields["executor"] as? String)
        let base = try XCTUnwrap(fields["clock"] as? UInt64)
        let started = DispatchTime.now().uptimeNanoseconds
        let clock: @Sendable () -> UInt64 = { base + (DispatchTime.now().uptimeNanoseconds - started) / 1_000 }
        let mailbox = BrowserSurfaceMailbox(clock: clock)
        let catalogs = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        let catalog = try TrustedExtensionCatalog(json: Array(Data(contentsOf: catalogs.appendingPathComponent("browser.catalog.v1.json"))),
                                                  sha256: BrowserSurfaceProvisioning.catalogPin, contractProfile: .surface02)
        let store = try FileSurfaceLedger(directory: root.appendingPathComponent("sdk"), newIdentity: true)
        let stream = try InstalledBrowserSurfaceStream(transport: socket, identity: identity, catalog: catalog,
            grant: EffectiveSurfaceGrant(coglet: executor, operations: InstalledBrowserSurfaceStream.operationNames,
                                         resources: [], expires: base + 60_000_000),
            store: store, mailbox: mailbox, deadline: base + 59_000_000, clock: clock)
        defer { stream.close() }
        let adapter = BrowserBridgeAdapter(policy: { .init(allowedOrigins: ["https://example.com"]) }, consent: CompiledJoinConsent())
        let wire = CompiledJoinBrowserPeer()
        let generation = await adapter.attach(wire)
        wire.connect { data in Task { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner()
        defer { native.detach() }
        var attached = false
        var streamError: String?
        while process.isRunning && ContinuousClock.now < until {
            do { try stream.pump() }
            catch { streamError = String(describing: error); break }
            if stream.isReady && !attached { native.attach(mailbox: mailbox, adapter: adapter); attached = true }
            try await Task.sleep(for: .milliseconds(2))
        }
        // EOF is normal only after the actual Rust test has completed all joined
        // receipt/provider assertions. It cannot be used as an acknowledgement.
        for _ in 0..<100 where process.isRunning { try await Task.sleep(for: .milliseconds(10)) }
        if process.isRunning { process.terminate(); XCTFail("compiled owner exceeded finite test deadline") }
        process.waitUntilExit()
        let raw = String(data: try Data(contentsOf: log), encoding: .utf8) ?? "unreadable Rust log"
        XCTAssertEqual(process.terminationStatus, 0, "\(streamError ?? "")\n\(raw)")
        XCTAssertTrue(raw.contains("1 passed; 0 failed"), raw)
        XCTAssertTrue(attached)
        XCTAssertEqual(wire.operations.filter { $0.hasPrefix("browser.") }, ["browser.open", "browser.keep"])
        stream.close()
        XCTAssertNil(mailbox.nextRunnable(), "closed stream never continues into a successor keep")
    }
}

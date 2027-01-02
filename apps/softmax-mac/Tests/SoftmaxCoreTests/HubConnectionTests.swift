import XCTest
@testable import SoftmaxCore

@MainActor
final class HubConnectionTests: XCTestCase {
    func testConfiguredFaceCogletIDFallsBackWhenRuntimeIsAbsentOrInvalid() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        XCTAssertEqual(HubPairing.configuredFaceCogletID(in: directory), HubPairing.defaultFaceCogletID)
        try Data(#"{"setup":{"manifest":{"id":"coglet:not-hex"}}}"#.utf8)
            .write(to: directory.appendingPathComponent("runtime.json"))
        XCTAssertEqual(HubPairing.configuredFaceCogletID(in: directory), HubPairing.defaultFaceCogletID)
    }

    func testConfiguredFaceCogletIDReadsValidRuntimeManifest() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let face = "coglet:" + String(repeating: "a", count: 64)
        let runtime = "{\"setup\":{\"manifest\":{\"id\":\"\(face)\"}}}"
        try Data(runtime.utf8).write(to: directory.appendingPathComponent("runtime.json"))
        XCTAssertEqual(HubPairing.configuredFaceCogletID(in: directory), face)
    }

    func testStartupDestinationSurvivesIdentityFailureAndRefusesUnknownStorage() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        store.fail = true
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        XCTAssertEqual(hub.destination, .unknown)
        hub.start()
        XCTAssertEqual(hub.destination, .remote); XCTAssertNotNil(hub.pairing)
        XCTAssertEqual(link.starts, 0); XCTAssertNotNil(hub.errorMessage)
        hub.stop(); store.failHubLoad = true
        hub.start()
        XCTAssertEqual(hub.destination, .remote)
        hub.stop()
        let unknown = HubConnection(account: HubAccount(store: store), link: link)
        unknown.start()
        XCTAssertEqual(unknown.destination, .unknown); XCTAssertNotNil(unknown.errorMessage)
        unknown.stop(); store.failHubLoad = false; store.hub = nil
        unknown.start()
        XCTAssertEqual(unknown.destination, .local)
        unknown.stop()
    }
    func testFailedExplicitReconnectRestoresBackgroundRecoveryWithoutOldAuthority() async throws {
        for failure in [HubLinkEvent.offline, .failed] {
            let store = MemoryHubStore(), link = FakeHubLink()
            store.key = Data(repeating: 8, count: 32)
            store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
            let hub = HubConnection(account: HubAccount(store: store), link: link)
            hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
            let started = expectation(description: "explicit attempt started")
            link.didStart = { started.fulfill() }
            var live = true
            let task = Task { try await hub.reconnectOnce { guard live else { throw HubError.unavailable } } }
            await fulfillment(of: [started], timeout: 2)
            let stale = link.callback
            let recovered = expectation(description: "ordinary lifecycle restored")
            link.didStart = { recovered.fulfill() }
            link.emit(failure)
            do { try await task.value; XCTFail("failed attempt succeeded") } catch {}
            live = false // Background lifecycle must not borrow this old command.
            await fulfillment(of: [recovered], timeout: 3)
            XCTAssertEqual(link.starts, 3)
            stale?(.connected)
            XCTAssertEqual(hub.state, .offline)
            link.emit(.ready(device: String(repeating: "a", count: 64))); link.emit(.connected)
            XCTAssertEqual(hub.state, .connected)
            hub.stop()
        }
    }
    func testExplicitReconnectHasFreshCorrelationAndActualCompletion() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let old = link.callback
        let started = expectation(description: "fresh helper started")
        link.didStart = { started.fulfill() }
        var completed = false
        let task = Task { try await hub.reconnectOnce(); completed = true }
        await fulfillment(of: [started], timeout: 2)
        XCTAssertEqual(link.starts, 2)
        XCTAssertFalse(completed)
        old?(.connected)
        XCTAssertEqual(hub.state, .connecting, "Original channel cannot complete new operation")
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertFalse(completed, "Queued connect is not terminal success")
        link.emit(.connected)
        try await task.value
        XCTAssertTrue(completed)
        XCTAssertEqual(hub.state, .connected)
        link.emit(.offline)
        XCTAssertEqual(hub.state, .offline, "Normal callbacks survive successful operation retirement")
        hub.stop()
    }
    func testExplicitReconnectRefusesDeferredEffectAfterCustodyRevoked() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let initialConnects = link.connects
        let started = expectation(description: "fresh helper started")
        link.didStart = { started.fulfill() }
        var live = true
        let task = Task { try await hub.reconnectOnce { guard live else { throw HubError.unavailable } } }
        await fulfillment(of: [started], timeout: 2)
        let stale = link.callback
        live = false
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        do { try await task.value; XCTFail("revoked reconnect succeeded") } catch {}
        XCTAssertEqual(link.connects, initialConnects)
        XCTAssertEqual(hub.state, .offline)
        stale?(.connected)
        XCTAssertEqual(hub.state, .offline)
        hub.stop()
    }
    func testExplicitReconnectCancellationStopsOnlyOriginalAttempt() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let started = expectation(description: "fresh helper started")
        link.didStart = { started.fulfill() }
        let task = Task { try await hub.reconnectOnce() }
        await fulfillment(of: [started], timeout: 2)
        let stale = link.callback
        task.cancel()
        do { try await task.value; XCTFail("cancelled reconnect succeeded") } catch {}
        XCTAssertEqual(hub.state, .offline)
        stale?(.connected)
        XCTAssertEqual(hub.state, .offline)
        let successorStarted = expectation(description: "successor helper started")
        link.didStart = { successorStarted.fulfill() }
        let successor = Task { try await hub.reconnectOnce() }
        await fulfillment(of: [successorStarted], timeout: 2)
        stale?(.failed)
        XCTAssertEqual(hub.state, .connecting)
        link.emit(.ready(device: String(repeating: "a", count: 64))); link.emit(.connected)
        try await successor.value
        hub.stop()
    }
    func testKeychainIdentitySurvivesRestartAndSignOutErasesIt() throws {
        let store = MemoryHubStore()
        let first = HubAccount(store: store, generate: { Data(repeating: 7, count: 32) })
        XCTAssertEqual(try first.identity(), Data(repeating: 7, count: 32))
        let restarted = HubAccount(store: store, generate: { XCTFail("must not rotate"); return Data() })
        XCTAssertEqual(try restarted.identity(), try first.identity())
        try restarted.signOut()
        XCTAssertNil(try store.loadKey())
        XCTAssertNil(try store.loadHub())
    }
    func testUnreadableKeyNeverSilentlyRotates() {
        let store = MemoryHubStore(); store.fail = true
        let account = HubAccount(store: store, generate: { XCTFail("must not generate"); return Data() })
        XCTAssertThrowsError(try account.identity())
    }
    func testOfflineReconnectAndLateCallbackAfterSignOut() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let hub = HubConnection(account: HubAccount(store: store, generate: { Data(repeating: 8, count: 32) }), link: link)
        hub.start()
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        let pairing = try HubPairing.parse(#"{"name":"Test hub","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"],"invite":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#)
        try hub.enroll(pairing)
        link.emit(.connected)
        XCTAssertEqual(hub.state, .connected)
        XCTAssertNil(try store.loadHub()?.invite)
        link.emit(.offline)
        XCTAssertEqual(hub.state, .offline)
        hub.retryNow()
        XCTAssertNil(link.lastPairing?.invite)
        link.emit(.connected)
        XCTAssertEqual(hub.state, .connected)
        let stale = link.callback
        hub.signOut()
        stale?(.connected)
        XCTAssertEqual(hub.state, .offline)
        XCTAssertNil(try store.loadKey())
        XCTAssertNil(try store.loadHub())
    }
    func testInterruptionRetryConnectsAtOnceFromOfflineAndOtherwiseSendsNothing() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 0, "A connection that never started stays stopped")
        hub.start()
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 1); XCTAssertEqual(link.connects, 0, "The helper must finish startup")
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(hub.state, .connecting)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.connects, 1)
        link.emit(.connected)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.connects, 1); XCTAssertEqual(hub.state, .connected)
        link.emit(.offline); link.emit(.offline); link.emit(.offline)
        XCTAssertEqual(hub.attempts, 3)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.connects, 2); XCTAssertEqual(hub.state, .connecting)
        XCTAssertEqual(hub.attempts, 0, "The backoff starts again from the beginning")
        XCTAssertEqual(link.starts, 1)
        hub.stop()
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 1); XCTAssertEqual(link.connects, 2)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64))); link.emit(.offline)
        hub.signOut()
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 2); XCTAssertEqual(link.connects, 3); XCTAssertEqual(hub.state, .offline)
    }

    func testInterruptionRetryRunsAWaitingRestartAtOnce() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let hub = HubConnection(account: HubAccount(store: store, generate: { Data(repeating: 9, count: 32) }), link: link)
        hub.start()
        defer { hub.stop() }
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        link.emit(.failed)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 2)
        XCTAssertEqual(hub.attempts, 0)
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(link.connects, 0, "An unpaired connection has nothing to send")
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 2); XCTAssertEqual(link.connects, 0)
    }

    func testInterruptionRetryLeavesAnExplicitReconnectAlone() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let started = expectation(description: "fresh helper started")
        link.didStart = { started.fulfill() }
        let task = Task { try await hub.reconnectOnce() }
        await fulfillment(of: [started], timeout: 2)
        hub.retryAfterInterruption()
        XCTAssertEqual(link.starts, 2); XCTAssertEqual(link.connects, 1)
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        hub.retryAfterInterruption()
        XCTAssertEqual(link.connects, 2, "Only the command's own connect is sent")
        link.emit(.connected)
        try await task.value
        hub.stop()
    }

    func testHelperCrashBeforePairingRestartsWithoutRotatingIdentity() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let hub = HubConnection(account: HubAccount(store: store, generate: { Data(repeating: 9, count: 32) }), link: link)
        hub.start()
        defer { hub.stop() }
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        let identity = try store.loadKey()
        link.emit(.failed)
        XCTAssertEqual(hub.state, .offline)
        let deadline = ContinuousClock.now + .seconds(3)
        while link.starts < 2, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(link.starts, 2, "An unpaired runtime must recover its pairing channel after a helper crash")
        XCTAssertEqual(try store.loadKey(), identity)
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(hub.deviceID, String(repeating: "a", count: 64))
    }

    func testTransientHelperLaunchFailureRestartsWithoutRotatingIdentity() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let key = Data(repeating: 6, count: 32)
        link.failStarts = 1
        let hub = HubConnection(account: HubAccount(store: store, generate: { key }), link: link)
        hub.start()
        defer { hub.stop() }
        XCTAssertEqual(hub.state, .offline)
        let deadline = ContinuousClock.now + .seconds(3)
        while link.starts < 2, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(link.starts, 2, "A transient helper launch failure must re-arm startup")
        XCTAssertEqual(try store.loadKey(), key)
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(hub.deviceID, String(repeating: "a", count: 64))
    }

    func testEnrollmentSaveFailureRestartsChannelAndRecoversSameIdentity() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let key = Data(repeating: 4, count: 32)
        let hub = HubConnection(account: HubAccount(store: store, generate: { key }), link: link)
        hub.start()
        defer { hub.stop() }
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        let pairing = try HubPairing.parse(#"{"name":"Test router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"],"invite":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#)
        try hub.enroll(pairing)
        let stale = link.callback
        store.failHubSave = true
        link.emit(.connected)
        XCTAssertEqual(hub.state, .offline)
        XCTAssertNil(try store.loadHub())
        store.failHubSave = false
        let deadline = ContinuousClock.now + .seconds(3)
        while link.starts < 2, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(link.starts, 2, "Enrollment persistence failure must restart the recovery channel")
        XCTAssertEqual(try store.loadKey(), key)
        stale?(.connected)
        XCTAssertNil(try store.loadHub(), "The old channel cannot persist an enrollment")
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(link.lastPairing?.hub, pairing.hub)
        link.emit(.connected)
        XCTAssertEqual(hub.state, .connected)
        XCTAssertNil(try store.loadHub()?.invite)
    }

    func testOfflinePendingInvitationCanBeReplacedWithoutAcceptingOldCallbacks() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let key = Data(repeating: 3, count: 32)
        let hub = HubConnection(account: HubAccount(store: store, generate: { key }), link: link)
        hub.start()
        defer { hub.stop() }
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        let original = try HubPairing.parse(#"{"name":"Original router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"],"invite":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#)
        let replacement = try HubPairing.parse(#"{"name":"Replacement router","hub":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","addresses":["127.0.0.1:4321"],"invite":"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"}"#)
        try hub.enroll(original)
        XCTAssertThrowsError(try hub.enroll(replacement), "An active enrollment cannot be replaced implicitly")
        link.emit(.offline)
        let stale = link.callback
        try hub.enroll(replacement)
        XCTAssertEqual(link.starts, 2, "Replacement must fence the original channel")
        stale?(.connected)
        XCTAssertNil(try store.loadHub(), "A late original response must not enroll the replacement")
        XCTAssertEqual(try store.loadKey(), key)
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertEqual(link.lastPairing?.hub, replacement.hub)
        link.emit(.connected)
        XCTAssertEqual(hub.pairing?.name, replacement.name)
        XCTAssertEqual(hub.state, .connected)
        XCTAssertNil(try store.loadHub()?.invite)
        XCTAssertThrowsError(try hub.enroll(original), "An enrolled router still requires explicit sign out")
    }

    func testFailedSignOutKeepsRetryReachableAndLaterSucceeds() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        let hub = HubConnection(account: HubAccount(store: store, generate: { Data(repeating: 9, count: 32) }), link: link)
        hub.start()
        link.emit(.ready(device: String(repeating: "a", count: 64)))
        XCTAssertNotNil(hub.deviceID)
        store.fail = true
        hub.signOut()
        XCTAssertNotNil(hub.deviceID, "Sign out must stay reachable after a failed cleanup")
        XCTAssertNotNil(hub.errorMessage)
        store.fail = false
        hub.signOut()
        XCTAssertNil(hub.deviceID)
        XCTAssertNil(hub.errorMessage)
        XCTAssertNil(try store.loadKey())
        XCTAssertNil(try store.loadHub())
    }
    func testStartupIdentityFailureKeepsSignOutReachableWithoutRotatingKey() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        let hub = HubConnection(account: HubAccount(store: store, generate: {
            XCTFail("A missing enrolled identity must not silently rotate")
            return Data(repeating: 1, count: 32)
        }), link: link)
        hub.start()
        defer { hub.stop() }
        XCTAssertEqual(link.starts, 0)
        XCTAssertNil(hub.deviceID)
        XCTAssertNotNil(hub.errorMessage)
        XCTAssertTrue(hub.canSignOut, "Startup identity errors must expose the explicit local reset action")
        store.failHubSave = true
        hub.signOut()
        XCTAssertTrue(hub.canSignOut, "Failed cleanup must leave the action reachable")
        store.failHubSave = false
        hub.signOut()
        XCTAssertFalse(hub.canSignOut)
        XCTAssertNil(hub.errorMessage)
        XCTAssertNil(try store.loadHub())
        XCTAssertNil(try store.loadKey())
    }

    func testMissingEntitlementIsReportedAndNeverRetried() throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.keyError = .missingEntitlement
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        var changes = 0
        hub.changed = { changes += 1 }
        hub.start()
        XCTAssertEqual(hub.errorMessage, HubConnection.missingEntitlementMessage)
        XCTAssertEqual(hub.state, .offline)
        XCTAssertEqual(changes, 1)
        XCTAssertEqual(link.starts, 0)
        // A scheduled retry counts an attempt, and a wake would run it early.
        XCTAssertEqual(hub.attempts, 0)
        hub.retryAfterInterruption()
        XCTAssertEqual(store.keyLoads, 1)
        hub.stop()
    }

    func testMissingEntitlementEndsARetryThatWasWaiting() {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.keyError = .storage
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start()
        XCTAssertEqual(hub.attempts, 1)
        store.keyError = .missingEntitlement
        hub.start()
        hub.retryAfterInterruption()
        XCTAssertEqual(store.keyLoads, 2)
        XCTAssertEqual(hub.errorMessage, HubConnection.missingEntitlementMessage)
        hub.stop()
    }

    func testMissingEntitlementFailsReconnectWithoutRecovery() async throws {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.hub = try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
        store.keyError = .missingEntitlement
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start()
        do { try await hub.reconnectOnce(); XCTFail("reconnect succeeded") } catch {}
        XCTAssertEqual(hub.errorMessage, HubConnection.missingEntitlementMessage)
        XCTAssertEqual(hub.attempts, 0)
        hub.retryAfterInterruption()
        XCTAssertEqual(store.keyLoads, 2)
        XCTAssertEqual(link.starts, 0)
        hub.stop()
    }

    func testPairingRejectsMalformedAndMismatchedDevice() throws {
        XCTAssertThrowsError(try HubPairing.parse("123456"))
        XCTAssertThrowsError(try HubPairing.parse(#"{"name":"Hub","hub":"invalid","addresses":[]}"#))
        let store = MemoryHubStore(), link = FakeHubLink()
        let hub = HubConnection(account: HubAccount(store: store, generate: { Data(repeating: 1, count: 32) }), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let pairing = try HubPairing.parse(#"{"name":"Hub","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":[],"device":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#)
        XCTAssertThrowsError(try hub.enroll(pairing))
        hub.signOut()
    }
}

@MainActor
final class MemoryHubStore: HubStore {
    var key: Data?, hub: HubPairing?, fail = false
    var failHubSave = false
    var failHubLoad = false
    var didLoadKey: (() -> Void)?
    var keyError: HubError?
    var keyLoads = 0
    func loadKey() throws -> Data? {
        keyLoads += 1
        if let keyError { throw keyError }
        if fail { throw HubError.storage }
        didLoadKey?(); return key
    }
    func saveKey(_ value: Data) throws { if fail { throw HubError.storage }; key = value }
    func deleteKey() throws { if fail { throw HubError.storage }; key = nil }
    func loadHub() throws -> HubPairing? { if failHubLoad { throw HubError.storage }; return hub }
    func saveHub(_ value: HubPairing?) throws { if failHubSave { throw HubError.storage }; hub = value }
}
@MainActor
final class FakeHubLink: HubLink {
    var callback: ((HubLinkEvent) -> Void)?
    var lastPairing: HubPairing?
    var starts = 0
    var connects = 0
    var didStart: (() -> Void)?
    var failStarts = 0
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        starts += 1
        if failStarts > 0 { failStarts -= 1; throw HubError.unavailable }
        callback = event
        didStart?()
    }
    func connect(_ pairing: HubPairing) throws { connects += 1; lastPairing = pairing }
    func stop() { callback = nil }
    func emit(_ event: HubLinkEvent) { callback?(event) }
}

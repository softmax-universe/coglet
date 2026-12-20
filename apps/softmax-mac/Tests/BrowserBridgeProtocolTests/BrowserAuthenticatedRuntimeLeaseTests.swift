import XCTest
import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
@testable import SoftmaxBrowser
#endif

private final class LeaseTrace: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String] = []
    func add(_ value: String) { lock.withLock { values.append(value) } }
    var all: [String] { lock.withLock { values } }
}

private final class LeaseTransport: BrowserBridgeTransport, @unchecked Sendable {
    let name: String
    let trace: LeaseTrace
    init(_ name: String, _ trace: LeaseTrace) { self.name = name; self.trace = trace }
    func send(_ data: Data) throws { trace.add(name + ".send") }
    func close() { trace.add(name + ".close") }
}

private actor HeldLeaseConsent: BrowserConsentPresenting {
    let entered: XCTestExpectation
    private var resume: CheckedContinuation<Void, Never>?
    private var held = false
    init(_ entered: XCTestExpectation) { self.entered = entered }
    func requestConsent(_ request: BrowserConsentRequest) async -> Bool { false }
    func cancelAll() async {
        if !held {
            held = true
            await withCheckedContinuation { continuation in resume = continuation; entered.fulfill() }
        }
    }
    func release() { resume?.resume(); resume = nil }
}

final class BrowserAuthenticatedRuntimeLeaseTests: XCTestCase {
    func testOverlappingReplacementCannotOverwriteOrRetireSuccessorFence() async throws {
        let trace = LeaseTrace(), entered = expectation(description: "old native cleanup held")
        let consent = HeldLeaseConsent(entered)
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot() }, consent: consent)
        _ = await adapter.attach(LeaseTransport("old", trace), originalOwnerFence: { trace.add("old.fence") })
        let first = Task { await adapter.attach(LeaseTransport("a", trace), originalOwnerFence: { trace.add("a.fence") }) }
        await fulfillment(of: [entered], timeout: 2)
        let second = Task { await adapter.attach(LeaseTransport("b", trace), originalOwnerFence: { trace.add("b.fence") }) }
        for _ in 0..<10_000 {
            if await adapter.connectionGeneration == 3 { break }
            await Task.yield()
        }
        let reserved = await adapter.connectionGeneration
        XCTAssertEqual(reserved, 3)
        await consent.release()
        let obsolete = await first.value, current = await second.value
        XCTAssertEqual(obsolete, 2); XCTAssertEqual(current, 3)
        XCTAssertTrue(trace.all.contains("a.fence")); XCTAssertTrue(trace.all.contains("a.close"))
        XCTAssertFalse(trace.all.contains("b.fence")); XCTAssertFalse(trace.all.contains("b.close"))
        await adapter.transportClosed(generation: obsolete)
        XCTAssertFalse(trace.all.contains("b.fence"))
        await adapter.kill(reason: "user_toolbar_stop")
        XCTAssertEqual(trace.all.filter { $0 == "b.fence" }.count, 1)
        let all = trace.all
        XCTAssertLessThan(try XCTUnwrap(all.firstIndex(of: "b.fence")), try XCTUnwrap(all.firstIndex(of: "b.send")))
    }

    @MainActor
    func testStopBurnsCandidateWhileReplacementCleanupIsHeld() async throws {
        let trace = LeaseTrace(), entered = expectation(description: "cleanup held")
        let consent = HeldLeaseConsent(entered), lease = BrowserAuthenticatedRuntimeLease()
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot() }, consent: consent)
        let service = BrowserBridgeService(permitsConnections: false)
        _ = await adapter.attach(LeaseTransport("old", trace))
        service.reserveRuntimeLease(lease)
        let replacement = Task { await adapter.attach(LeaseTransport("new", trace), originalOwnerFence: { lease.revoke() }) }
        await fulfillment(of: [entered], timeout: 2)
        service.kill()
        XCTAssertFalse(lease.isCurrent)
        await consent.release()
        let generation = await replacement.value
        XCTAssertThrowsError(try lease.attach(fence: {}, install: { XCTFail("stopped candidate") }))
        await adapter.transportClosed(generation: generation)
        service.shutdown()
    }

    func testRevocationFencesOriginalExactlyOnceBeforeCleanup() throws {
        let lease = BrowserAuthenticatedRuntimeLease(), trace = LeaseTrace()
        try lease.attach(fence: { trace.add("fence") }, install: { trace.add("install") })
        lease.revoke()
        trace.add("cleanup")
        lease.revoke()
        XCTAssertEqual(trace.all, ["install", "fence", "cleanup"])
        XCTAssertFalse(lease.isCurrent)
        XCTAssertThrowsError(try lease.attach(fence: {}, install: { XCTFail("retired attachment") }))
    }

    func testEOFBeforeAttachCannotAdoptSuccessor() throws {
        let original = BrowserAuthenticatedRuntimeLease(), successor = BrowserAuthenticatedRuntimeLease()
        original.revoke()
        XCTAssertThrowsError(try original.attach(fence: {}, install: { XCTFail("EOF attachment") }))
        XCTAssertTrue(successor.isCurrent)
        try successor.attach(fence: {}, install: {})
        XCTAssertThrowsError(try successor.attach(fence: {}, install: { XCTFail("duplicate attachment") }))
    }

    func testFailedInstallSynchronouslyFencesAndBurnsClaim() {
        struct Failed: Error {}
        let lease = BrowserAuthenticatedRuntimeLease(), trace = LeaseTrace()
        XCTAssertThrowsError(try lease.attach(fence: { trace.add("fence") }, install: {
            trace.add("install"); throw Failed()
        }))
        XCTAssertEqual(trace.all, ["install", "fence"])
        XCTAssertFalse(lease.isCurrent)
        lease.revoke()
        XCTAssertEqual(trace.all, ["install", "fence"])
    }

    func testDisconnectWaitsForAttachmentThenFencesBeforeReturning() throws {
        let lease = BrowserAuthenticatedRuntimeLease(), trace = LeaseTrace()
        let installed = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let done = expectation(description: "attachment and disconnect completed")
        done.expectedFulfillmentCount = 2
        DispatchQueue.global().async {
            do {
                try lease.attach(fence: { trace.add("fence") }, install: {
                    trace.add("install"); installed.signal()
                    _ = release.wait(timeout: .now() + 2)
                    trace.add("installed")
                })
            } catch { XCTFail("original install refused") }
            done.fulfill()
        }
        XCTAssertEqual(installed.wait(timeout: .now() + 2), .success)
        DispatchQueue.global().async {
            lease.revoke(); trace.add("cleanup"); done.fulfill()
        }
        release.signal()
        wait(for: [done], timeout: 3)
        XCTAssertEqual(trace.all, ["install", "installed", "fence", "cleanup"])
    }

    @MainActor
    func testOptInAndPreviewDoNotCreateAuthenticatedLease() throws {
        let name = "lease-preview-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let policy = BrowserPolicyStore(defaults: defaults)
        policy.enabledBrowsers = [.chrome]
        let service = BrowserBridgeService(store: policy, permitsConnections: false)
        XCTAssertThrowsError(try service.authenticatedRuntimeLease())
        service.resumeIfEnabled()
        XCTAssertThrowsError(try service.authenticatedRuntimeLease())
        service.kill(); service.shutdown()
    }
}

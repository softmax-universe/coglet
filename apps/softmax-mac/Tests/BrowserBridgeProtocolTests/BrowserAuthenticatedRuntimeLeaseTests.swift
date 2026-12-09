import XCTest
import Foundation
#if canImport(SoftmaxBrowser)
@testable import SoftmaxBrowser
#endif

private final class LeaseTrace: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String] = []
    func add(_ value: String) { lock.withLock { values.append(value) } }
    var all: [String] { lock.withLock { values } }
}

final class BrowserAuthenticatedRuntimeLeaseTests: XCTestCase {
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

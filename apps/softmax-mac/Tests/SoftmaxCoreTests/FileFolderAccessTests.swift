import Foundation
import XCTest
@testable import SoftmaxCore

final class FileFolderAccessTests: XCTestCase {
    private let folderNames = ["Desktop", "Documents", "Downloads", "Pictures"]
    func testCancellationReturnsWhileFirstProbeIsHeldAndStopsLaterProbes() async throws {
        let started = expectation(description: "first folder probe held")
        let returned = expectation(description: "cancelled search returned")
        let released = expectation(description: "held probe returned")
        let next = expectation(description: "must not probe another folder")
        next.isInverted = true
        let release = DispatchSemaphore(value: 0)
        let folders = FileFindCore.folders.map { URL(fileURLWithPath: "/test/\($0)") }
        let call = Task {
            do {
                _ = try await FileFolderAccess.closed(folders) { folder in
                    guard folder.lastPathComponent == "Desktop" else {
                        next.fulfill()
                        return false
                    }
                    started.fulfill()
                    _ = release.wait(timeout: .now() + 5)
                    released.fulfill()
                    return false
                }
                XCTFail("cancelled probe must throw")
            } catch is CancellationError {
                returned.fulfill()
            } catch {
                XCTFail("unexpected error: \(error)")
            }
        }
        await fulfillment(of: [started], timeout: 2)
        call.cancel()
        // Cancellation must finish before the OS probe is released.
        await fulfillment(of: [returned], timeout: 2)
        release.signal()
        await call.value
        await fulfillment(of: [released], timeout: 2)
        await fulfillment(of: [next], timeout: 0.2)
    }

    func testRefusedFoldersAreReportedInScopeOrder() async throws {
        let folders = FileFindCore.folders.map { URL(fileURLWithPath: "/test/\($0)") }
        let closed = try await FileFolderAccess.closed(folders) { folder in
            ["Desktop", "Downloads"].contains(folder.lastPathComponent)
        }
        XCTAssertEqual(closed, ["Desktop", "Downloads"])
    }
}

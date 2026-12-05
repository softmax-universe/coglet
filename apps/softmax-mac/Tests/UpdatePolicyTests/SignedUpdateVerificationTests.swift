import Foundation
import Sparkle
import XCTest
@testable import Softmax

final class SignedUpdateVerificationTests: XCTestCase {
    func testPackagedAppRequiresEdDSAVerificationWithoutFallback() throws {
        let app = Bundle.main
        XCTAssertEqual(app.bundleIdentifier, "com.softmax.app")
        XCTAssertEqual(app.object(forInfoDictionaryKey: "SURequireSignedFeed") as? Bool, true)
        XCTAssertEqual(app.object(forInfoDictionaryKey: "SUVerifyUpdateBeforeExtraction") as? Bool, true)
        XCTAssertEqual(app.object(forInfoDictionaryKey: "SUSignedFeedFailureExpirationInterval") as? Int, 0)
        let key = try XCTUnwrap(app.object(forInfoDictionaryKey: "SUPublicEDKey") as? String)
        XCTAssertEqual(Data(base64Encoded: key)?.count, 32)
    }

    @MainActor
    func testDelegateRejectsUnverifiedStatuses() throws {
        XCTAssertNoThrow(try SignedUpdatePolicy.requireVerifiedFeed(.succeeded))
        XCTAssertThrowsError(try SignedUpdatePolicy.requireVerifiedFeed(.skipped))
        XCTAssertThrowsError(try SignedUpdatePolicy.requireVerifiedFeed(.failed))
        // Call the concrete witness: Swift 6.3 crashes emitting the optional
        // throwing Objective-C protocol invocation's NSError bridging thunk.
        // The production delegate still conforms to SPUUpdaterDelegate.
        let delegate = UpdateAvailability()
        let controller = SPUStandardUpdaterController(
            startingUpdater: false, updaterDelegate: delegate, userDriverDelegate: nil)
        let item = SUAppcastItem.empty()
        XCTAssertThrowsError(try delegate.updater(
            controller.updater, shouldProceedWithUpdate: item, updateCheck: .updates))
        // Sparkle sends didFindValidUpdate for resumed installers without
        // invoking shouldProceedWithUpdate first.
        delegate.updater(controller.updater, didFindValidUpdate: item)
        XCTAssertEqual(delegate.updaterShouldRelaunchApplication(controller.updater), false)
    }
}

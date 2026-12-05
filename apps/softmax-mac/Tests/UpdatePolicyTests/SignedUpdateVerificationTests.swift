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
        XCTAssertEqual(app.object(forInfoDictionaryKey: "SUAllowsAutomaticUpdates") as? Bool, false)
        let key = try XCTUnwrap(app.object(forInfoDictionaryKey: "SUPublicEDKey") as? String)
        XCTAssertEqual(Data(base64Encoded: key)?.count, 32)
    }

    @MainActor
    func testDelegateRejectsUnverifiedStatuses() throws {
        XCTAssertNoThrow(try SignedUpdatePolicy.requireVerifiedFeed(.succeeded))
        XCTAssertThrowsError(try SignedUpdatePolicy.requireVerifiedFeed(.skipped))
        XCTAssertThrowsError(try SignedUpdatePolicy.requireVerifiedFeed(.failed))
        let delegate: any SPUUpdaterDelegate = UpdateAvailability()
        let controller = SPUStandardUpdaterController(
            startingUpdater: false, updaterDelegate: delegate, userDriverDelegate: nil)
        XCTAssertThrowsError(try delegate.updater?(
            controller.updater, shouldProceedWithUpdate: SUAppcastItem.empty(), updateCheck: .updates))
    }
}

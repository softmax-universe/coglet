import XCTest
@testable import SoftmaxCore

final class PermissionLaunchRecoveryTests: XCTestCase {
    @MainActor
    func testCompletedOnboardingLaunchStartsForEachMissingOrNewPermission() async {
        for missing in GuidedPermission.allCases {
            var events: [String] = []
            await PermissionLaunchRecovery.run(testing: false, onboardingComplete: true, refresh: {
                events.append("refresh")
                return Set(GuidedPermission.allCases).subtracting([missing])
            }, start: { events.append("start") })
            XCTAssertEqual(events, ["refresh", "start"], "Missing \(missing)")
        }
    }

    @MainActor
    func testLaunchAsksOnlyForPermissionsNotPassedOver() async {
        var starts = 0
        for (granted, skipped, expected) in [
            (Set<GuidedPermission>([.microphone, .inputMonitoring, .accessibility]), Set<GuidedPermission>([.screenRecording]), 0),
            ([.microphone, .accessibility], [.screenRecording], 1)
        ] {
            starts = 0
            await PermissionLaunchRecovery.run(testing: false, onboardingComplete: true, skipped: skipped,
                refresh: { granted }, start: { starts += 1 })
            XCTAssertEqual(starts, expected)
        }
        XCTAssertEqual(GuidedPermissionPlan.remembered(skipped: [.accessibility, .screenRecording], granted: [.accessibility]),
                       [.screenRecording])
    }

    @MainActor
    func testTCCResetStartsOnceForAllMissingPermissions() async {
        var starts = 0
        await PermissionLaunchRecovery.run(testing: false, onboardingComplete: true,
            refresh: { [] }, start: { starts += 1 })
        XCTAssertEqual(starts, 1)
    }

    @MainActor
    func testAllGrantedOnlyRefreshes() async {
        var refreshes = 0
        await PermissionLaunchRecovery.run(testing: false, onboardingComplete: true, refresh: {
            refreshes += 1
            return Set(GuidedPermission.allCases)
        }, start: { XCTFail("No consent flow when all permissions are granted") })
        XCTAssertEqual(refreshes, 1)
    }

    @MainActor
    func testFirstLaunchAndNoninteractiveModesDoNotRefreshOrStart() async {
        for (testing, complete) in [(false, false), (true, false), (true, true)] {
            await PermissionLaunchRecovery.run(testing: testing, onboardingComplete: complete,
                refresh: { XCTFail("Must not probe TCC"); return [] },
                start: { XCTFail("Must not show consent UI") })
        }
    }
}

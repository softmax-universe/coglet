import XCTest
@testable import SoftmaxCore

final class PermissionTests: XCTestCase {
    func testMicrophoneAuthorizationMappingIncludingUnknown() {
        XCTAssertEqual(PermissionStatus.microphone(rawValue: 0), .notDetermined)
        XCTAssertEqual(PermissionStatus.microphone(rawValue: 1), .restricted)
        XCTAssertEqual(PermissionStatus.microphone(rawValue: 2), .denied)
        XCTAssertEqual(PermissionStatus.microphone(rawValue: 3), .granted)
        XCTAssertEqual(PermissionStatus.microphone(rawValue: -1), .unknown)
        XCTAssertEqual(PermissionStatus.microphone(rawValue: 99), .unknown)
    }

    func testInputMonitoringDoesNotInventDenial() {
        XCTAssertEqual(PermissionStatus.inputMonitoring(granted: true), .granted)
        XCTAssertEqual(PermissionStatus.inputMonitoring(granted: false), .notGranted)
    }

    func testInputMonitoringSettingsRequestsBeforeOpeningForEveryNonGrantedStatus() {
        for status in PermissionStatus.allCases where status != .granted {
            var effects: [String] = []
            InputMonitoringSettings.open(status: status,
                requestAccess: { effects.append("request") },
                openSettings: { effects.append("open") })
            XCTAssertEqual(effects, ["request", "open"], "status: \(status)")
        }
    }

    func testInputMonitoringSettingsSkipsRequestWhenGrantedButStillOpens() {
        var effects: [String] = []
        InputMonitoringSettings.open(status: .granted,
            requestAccess: { effects.append("request") },
            openSettings: { effects.append("open") })
        XCTAssertEqual(effects, ["open"])
    }

    func testCaptureReadinessRequiresBothPermissions() {
        for mic in PermissionStatus.allCases {
            for input in PermissionStatus.allCases {
                let permissions = PermissionSnapshot(microphone: mic, inputMonitoring: input)
                XCTAssertEqual(permissions.canUseGlobalPushToTalk, mic == .granted && input == .granted)
            }
        }
    }

    func testLoginItemMappingAndUnknown() {
        XCTAssertEqual(LoginItemStatus(serviceRawValue: 0), .disabled)
        XCTAssertEqual(LoginItemStatus(serviceRawValue: 1), .enabled)
        XCTAssertEqual(LoginItemStatus(serviceRawValue: 2), .requiresApproval)
        XCTAssertEqual(LoginItemStatus(serviceRawValue: 3), .unavailable)
        XCTAssertEqual(LoginItemStatus(serviceRawValue: 99), .unknown)
    }

    func testDisplayLabelsAreHumanReadableNeverRawEnumText() {
        XCTAssertEqual(PermissionStatus.granted.displayLabel, "Granted")
        XCTAssertEqual(PermissionStatus.notGranted.displayLabel, "Not granted")
        for status in PermissionStatus.allCases {
            XCTAssertFalse(status.displayLabel.contains("notGranted"), "\(status)")
            XCTAssertFalse(status.displayLabel.contains("notDetermined"), "\(status)")
            XCTAssertNotEqual(status.displayLabel, status.rawValue, "\(status)")
        }
    }

    func testGuidedOrderIsLowestFrictionFirstRelaunchLast() {
        XCTAssertEqual(GuidedPermission.allCases, [.microphone, .accessibility, .inputMonitoring, .screenRecording])
        XCTAssertEqual(GuidedPermissionPlan.next(granted: [], skipped: []), .microphone)
        XCTAssertEqual(GuidedPermissionPlan.next(granted: [.microphone], skipped: []), .accessibility)
        XCTAssertEqual(GuidedPermissionPlan.next(granted: [.microphone, .accessibility], skipped: []), .inputMonitoring)
        XCTAssertEqual(GuidedPermissionPlan.next(
            granted: [.microphone, .accessibility, .inputMonitoring], skipped: []), .screenRecording)
    }

    func testGuidedPlanStepsPastGrantedAndSkippedAndFinishes() {
        // User enabled Accessibility only: next is Input Monitoring, not Accessibility again.
        XCTAssertEqual(GuidedPermissionPlan.next(granted: [.accessibility], skipped: [.microphone]), .inputMonitoring)
        XCTAssertEqual(GuidedPermissionPlan.next(
            granted: [.microphone, .accessibility, .inputMonitoring], skipped: [.screenRecording]), nil)
        XCTAssertNil(GuidedPermissionPlan.next(granted: Set(GuidedPermission.allCases), skipped: []))
    }

    func testDeniedAndRestrictedMicrophoneGuidanceNeverPromisesPrompt() {
        XCTAssertTrue(GuidedPermissionPlan.banner(step: .microphone, microphone: .denied).contains("Microphone settings"))
        XCTAssertTrue(GuidedPermissionPlan.banner(step: .microphone, microphone: .restricted).contains("administrator"))
        XCTAssertFalse(GuidedPermissionPlan.banner(step: .microphone, microphone: .denied).contains("Click Allow"))
    }

    func testGuidedBannerAndPanes() {
        XCTAssertEqual(GuidedPermissionPlan.banner(step: .accessibility),
                       "Step 2 of 4 · Toggle Softmax ON in Accessibility")
        XCTAssertEqual(GuidedPermission.allCases.map(\.privacyPane), [
            "Privacy_Microphone", "Privacy_Accessibility", "Privacy_ListenEvent", "Privacy_ScreenCapture"])
        XCTAssertEqual(GuidedPermission.allCases.filter(\.mayNeedRelaunch), [.inputMonitoring, .screenRecording])
        XCTAssertEqual(GuidedPermission.allCases.filter(\.supportsDragToSettings), [.accessibility, .inputMonitoring, .screenRecording])
    }
}

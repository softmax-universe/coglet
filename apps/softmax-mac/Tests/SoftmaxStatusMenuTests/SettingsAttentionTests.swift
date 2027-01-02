import SoftmaxCore
import SoftmaxRuntime
import XCTest
@testable import Softmax

@MainActor
final class SettingsAttentionTests: XCTestCase {
    private func healthy() -> SettingsAttention.Inputs {
        var inputs = SettingsAttention.Inputs()
        inputs.microphone = .granted
        inputs.inputMonitoring = .granted
        inputs.accessibilityGranted = true
        inputs.screenRecordingGranted = true
        return inputs
    }

    private func first(_ change: (inout SettingsAttention.Inputs) -> Void) -> SettingsAttention? {
        var inputs = healthy()
        change(&inputs)
        return SettingsAttention.resolve(inputs).first
    }

    func testHealthyNeedsNothing() {
        XCTAssertEqual(SettingsAttention.resolve(healthy()), [])
    }

    func testEachConditionNamesItsProblemAndPlace() {
        let cases: [((inout SettingsAttention.Inputs) -> Void, String, Bool)] = [
            ({ $0.runtimeFailed = true }, "Runtime stopped — Open Connections…", true),
            ({ $0.runtimeNeeded = true }, "Runtime not ready — Open Connections…", false),
            ({ $0.routerError = "Could not contact the hub." }, "Router offline — Open Connections…", true),
            ({ $0.routerOffline = true }, "Router offline — Open Connections…", false),
            ({ $0.cogentSignedOut = true }, "Cogent signed out — Open Connections…", true),
            ({ $0.cogentRefused = true }, "Cogent access refused — Open Connections…", true),
            ({ $0.message = VoiceNotices.runtime }, "Runtime rejected the request — Open Connections…", true),
            ({ $0.message = ShellModel.routerReconnectionFailure }, "Router reconnection failed — Open Connections…", true),
            ({ $0.message = "Launch at login: not permitted" }, "Launch at login failed — Open General…", true),
            ({ $0.voiceFailure = VoiceNotices.provider }, "Voice failed — Open Voice Settings…", true),
            ({ $0.voiceNotice = "Text only is in use." }, "Voice fallback — Open Voice Settings…", false),
            ({ $0.microphone = .denied }, "Microphone access needed — Open Permissions…", true),
            ({ $0.accessibilityGranted = false }, "Permissions missing — Open Permissions…", false),
            ({ $0.googleExpired = true }, "Google sign-in expired — Open Plugins…", true),
            ({ $0.failedAccounts = ["Slack"] }, "Slack connection failed — Open Plugins…", true),
            ({ $0.updateAvailable = true }, "Update available — Open General…", false)
        ]
        for (change, title, urgent) in cases {
            let attention = first(change)
            XCTAssertEqual(attention?.menuTitle, title)
            XCTAssertEqual(attention?.urgent, urgent, title)
        }
    }

    func testPriorityPutsUrgentFirst() {
        var inputs = healthy()
        inputs.routerOffline = true
        inputs.updateAvailable = true
        inputs.googleExpired = true
        inputs.microphone = .denied
        inputs.voiceFailure = VoiceNotices.provider
        inputs.runtimeFailed = true
        XCTAssertEqual(SettingsAttention.resolve(inputs).map(\.section),
                       [.runtime, .audio, .permissions, .accounts, .router, .updates])
    }

    func testMenuRouteSelectsTheNamedTab() {
        let model = ShellModel(testing: true)
        model.message = ShellModel.routerReconnectionFailure
        XCTAssertEqual(model.primaryAttentionTab, .connections)
        XCTAssertEqual(model.attentionReason(for: .connections), ShellModel.routerReconnectionFailure)
        model.routeToAttention()
        XCTAssertEqual(model.selectedTab, .connections)
        XCTAssertFalse(model.googleAccountsRequested)
    }

    func testSendFailureNamesTheCause() {
        XCTAssertTrue(ShellModel.runtimeSendFailure(.stopped).contains("runtime is stopped"))
        XCTAssertTrue(ShellModel.runtimeSendFailure(.error).contains("stopped with an error"))
    }
}

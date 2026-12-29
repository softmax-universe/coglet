import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class SwitchableLauncher: AppLaunching {
    var opens = false
    func installedApps() -> [InstalledApp] {
        [InstalledApp(name: "Safari", bundleID: "com.apple.Safari", path: "/Applications/Safari.app")]
    }
    func isRunning(bundleID: String) -> Bool { false }
    func activate(bundleID: String) -> Bool { false }
    func launch(_ app: InstalledApp) async -> Bool { opens }
}

@MainActor
final class LocalCommandReplyTests: XCTestCase {
    func testWithTextRepliesOffOnlyAFailedLocalCommandShowsItsAnswer() async throws {
        let model = ShellModel(testing: true)
        let launcher = SwitchableLauncher()
        model.appLauncher = launcher
        model.replies.voice = true
        model.replies.text = false
        XCTAssertFalse(model.replies.modes.showsText)
        let presenter = model.replies.presenter

        try await model.deliverConversation("open Safari", source: .voice, generation: model.runtime.generation)
        let failure = "The app was found, but the launch request failed. It may need to be opened manually."
        XCTAssertEqual(model.localReply, failure)
        XCTAssertEqual(presenter.visibleText, failure)

        launcher.opens = true
        try await model.deliverConversation("open Safari", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(model.localReply, "Opening Safari")
        XCTAssertNil(presenter.visibleText, "a confirmation follows the reply choices")
        model.replies.text = true
        XCTAssertEqual(presenter.visibleText, "Opening Safari")
    }
}

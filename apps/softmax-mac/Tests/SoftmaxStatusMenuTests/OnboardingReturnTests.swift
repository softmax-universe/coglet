import AppKit
import XCTest
@testable import Softmax

final class OnboardingReturnTests: XCTestCase {
    @MainActor
    func testClosedWelcomeWindowReturnsAtItsStepUntilSetupIsFinished() throws {
        let application = NSApplication.shared
        let model = ShellModel(testing: true)
        let delegate = AppDelegate(model: model)
        let earlier = application.windows
        delegate.showOnboarding()
        let welcome = try XCTUnwrap(application.windows.first { window in
            window.identifier?.rawValue == "softmax.onboarding" && !earlier.contains { $0 === window }
        })
        defer {
            welcome.close()
            model.faceHost.setVisible(false)
            for window in application.windows where !earlier.contains(where: { $0 === window }) {
                window.orderOut(nil)
            }
        }
        model.onboardingStep = 1

        // The menu bar item calls `summonCoglet`; the command list calls `showConversation`.
        let routes: [(String, () -> Void)] = [
            ("reopen", { _ = delegate.applicationShouldHandleReopen(application, hasVisibleWindows: false) }),
            ("reopen with a panel up", { _ = delegate.applicationShouldHandleReopen(application, hasVisibleWindows: true) }),
            ("menu bar", { delegate.summonCoglet() }),
            ("command list", { delegate.showConversation() }),
        ]
        for (name, route) in routes {
            welcome.close()
            XCTAssertFalse(welcome.isVisible, name)
            route()
            XCTAssertTrue(welcome.isVisible, name)
            XCTAssertEqual(model.onboardingStep, 1, name)
        }

        model.finishOnboarding()
        for (name, route) in routes {
            welcome.close()
            route()
            XCTAssertFalse(welcome.isVisible, "after Finish: \(name)")
        }
    }
}

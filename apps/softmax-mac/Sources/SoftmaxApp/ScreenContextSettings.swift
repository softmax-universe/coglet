import SwiftUI
import SoftmaxAppSurface

/// The router's `context.now` (ADR-0063). The router asks for it before it plans a request.
@MainActor
extension ShellModel {
    static let screenContextCapability = "context.now"

    /// Follows the switch in Settings. Off forgets what was noted, here and in Chrome.
    func setSharesScreenContext(_ on: Bool) {
        guard !testing else { return }
        browserService.setSharesAttention(on)
        reconcileScreenContext()
    }
    func reconcileScreenContext() {
        guard !testing, !headlessRoomHost else { return }
        if browserService.store.sharesAttention { screenContext.start() } else { screenContext.stop() }
    }
    func screenContextFacts() async -> [String: Any] {
        guard screenContext.isRunning else { return ["error": "Unavailable"] }
        let browser = await browserService.attention()
        // It may have been turned off while Chrome was answering.
        guard screenContext.isRunning else { return ["error": "Unavailable"] }
        var facts = screenContext.facts(browser: browser, browserBundleID: browserService.connectedBundleID)
        if let latest = macHooks.monitor.latest() {
            var watch: [String: Any] = ["active": true, "changed_regions": latest.regions]
            if let seconds = latest.secondsAgo { watch["seconds_ago"] = seconds }
            facts["screen_watch"] = watch
        }
        return facts
    }
}

struct ScreenContextSettings: View {
    let model: ShellModel
    @State private var on = true

    var body: some View {
        SettingsRow(title: "Know what I'm looking at",
            subtitle: "Each request tells Softmax the app and site in front, what covers the page, that something is selected, and your clicks from the last 5 minutes. Passwords, private windows and blocked sites are left out. Turning this off forgets the clicks.") {
            LocalSettingsSwitch("Know what I'm looking at", isOn: Binding(
                get: { on },
                set: { on = $0; model.setSharesScreenContext($0) }))
                .labelsHidden()
                .toggleStyle(.switch)
                .localOnlySetting(id: "settings.privacy.screen_context.toggle", registry: model.appControls, route: "privacy",
                    role: "toggle", label: "Know what I'm looking at", verbs: ["toggle"], failure: model.appControlFailure)
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .onAppear { on = model.browserService.store.sharesAttention }
    }
}

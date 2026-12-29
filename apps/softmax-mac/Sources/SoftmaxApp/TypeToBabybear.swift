import AppKit

extension AppDelegate {
    /// A nonactivating chat panel may be visible while setup still owns typing.
    func restoreOnboardingPriority(_ window: NSWindow) {
        NSApp.activate(ignoringOtherApps: true)
        orbOverlay.orderConversationBehind(window)
        window.makeKeyAndOrderFront(nil)
    }

    /// Keep the existing draft and use whichever Babybear anchor is enabled.
    func typeToBabybear() {
        // Open before showConversation restores unfinished setup as the key window.
        showConversation(typing: true)
        invalidateAppControlSnapshots()
    }
}

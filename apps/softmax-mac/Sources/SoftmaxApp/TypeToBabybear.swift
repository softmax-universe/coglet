import AppKit

extension AppDelegate {
    /// Keep the existing draft and use whichever Babybear anchor is enabled.
    func typeToBabybear() {
        showConversation()
        orbOverlay.showChat(voice: false, typing: true)
        invalidateAppControlSnapshots()
    }
}

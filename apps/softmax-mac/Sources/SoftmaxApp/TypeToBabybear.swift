import AppKit

extension AppDelegate {
    /// Keep the existing draft and use whichever Babybear anchor is enabled.
    func typeToBabybear() {
        // Open before showConversation restores unfinished setup as the key window.
        showConversation(typing: true)
        invalidateAppControlSnapshots()
    }
}

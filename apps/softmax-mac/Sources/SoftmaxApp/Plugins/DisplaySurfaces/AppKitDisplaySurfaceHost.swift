import AppKit
import SoftmaxCore
import SwiftUI

/// One regular, resizable window per surface. Registered with `SoftmaxWindowExclusionRegistry`
/// so screen capture excludes it like every other Softmax window. Not part of `appWindows`.
@MainActor final class AppKitDisplaySurfaceWindow: NSObject, DisplaySurfaceWindow, NSWindowDelegate {
    private(set) var window: NSWindow?
    private let id: SurfaceID
    private let onClosed: @MainActor (SurfaceID) -> Void
    private var sourceSession: SourceSurfaceSession?
    private var mapSession: MapSurfaceSession?
    private let player: (any MoviePlayerHandle)?
    var onWindowClosed: (() -> Void)?
    private var closing = false

    init(id: SurfaceID, content: DisplayContent, title: String, policy: DisplayURLPolicy,
         after previous: NSWindow?, onClosed: @escaping @MainActor (SurfaceID) -> Void) {
        self.id = id
        self.onClosed = onClosed
        let root: AnyView
        switch content {
        case .code, .diff, .log:
            let session = SourceSurfaceSession(content: content)
            sourceSession = session
            root = AnyView(SoftmaxWindowRoot { SourceSurfaceView(session: session) }); player = nil
        case .map(let map):
            let session = MapSurfaceSession(map: map)
            mapSession = session
            root = AnyView(SoftmaxWindowRoot { MapSurfaceView(session: session) }); player = nil
        case .image(let url):
            root = AnyView(ImageSurfaceView(url: url, policy: policy)); player = nil
        case .movie(let url):
            let session = MoviePlayerSession(url: url)
            root = AnyView(MovieSurfaceView(session: session)); player = session
        case .text(let text):
            root = AnyView(SoftmaxWindowRoot { TextSurfaceView(text: text, isTable: false) }); player = nil
        case .table(let text):
            root = AnyView(SoftmaxWindowRoot { TextSurfaceView(text: text, isTable: true) }); player = nil
        case .web(let url):
            root = AnyView(WebSurfaceView(url: url, policy: policy)); player = nil
        }
        super.init()
        let win = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 640),
                           styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        win.title = title
        win.isReleasedWhenClosed = false
        win.contentMinSize = NSSize(width: 320, height: 240)
        win.delegate = self
        let host = SoftmaxHostingView(rootView: root)
        host.setAccessibilityLabel(title)
        win.contentView = host
        win.center()
        if let previous {
            // Step down and right from the newest open surface so it stays visible.
            // A zero point asks for the next position without moving `previous`.
            _ = win.cascadeTopLeft(from: previous.cascadeTopLeft(from: .zero))
        }
        SoftmaxWindowExclusionRegistry.shared.register(win)
        window = win
    }

    func updateLog(_ log: DisplayLog) -> Bool {
        guard !closing, let sourceSession, case .log = sourceSession.content else { return false }
        sourceSession.content = .log(log)
        return true
    }

    func configureDiffReview(_ handler: @escaping @MainActor (Int, Bool) -> Void) {
        sourceSession?.onDecision = handler
    }

    func updateMap(_ map: DisplayMap) -> Bool {
        guard !closing, let mapSession else { return false }
        mapSession.update(map)
        return true
    }

    func close() {
        guard !closing else { return }
        closing = true
        sourceSession?.release(); sourceSession = nil
        mapSession?.release(); mapSession = nil
        player?.stopAndRelease()
        guard let win = window else { return }
        window = nil
        SoftmaxWindowExclusionRegistry.shared.unregister(win)
        win.delegate = nil
        win.contentView = nil // tears down the web view / player view
        win.close()
        onWindowClosed?()
    }

    func windowWillClose(_ notification: Notification) {
        guard !closing else { return }
        // The window is already in its close sequence: release resources only, never re-enter win.close().
        closing = true
        sourceSession?.release(); sourceSession = nil
        mapSession?.release(); mapSession = nil
        player?.stopAndRelease()
        if let win = window {
            window = nil
            SoftmaxWindowExclusionRegistry.shared.unregister(win)
            win.delegate = nil
            win.contentView = nil
        }
        onClosed(id) // the manager drops its record; its follow-up close() is a no-op
        onWindowClosed?()
    }
}

@MainActor final class AppKitDisplaySurfaceHost: DisplaySurfaceHost {
    /// The manager's current policy is read at window creation so user-chosen folders apply to navigations.
    var policyProvider: () -> DisplayURLPolicy = { .standard() }

    /// Lifecycle facts only; AppDelegate owns activation policy and the main menu.
    var onWindowsChanged: (() -> Void)?
    var hasOpenWindows: Bool { opened.contains { $0.window != nil } }

    /// Oldest first. A closed surface has no window and is dropped on the next open.
    private var opened: [AppKitDisplaySurfaceWindow] = []

    func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                    onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
        opened.removeAll { $0.window == nil }
        let surface = AppKitDisplaySurfaceWindow(id: id, content: content, title: title, policy: policyProvider(),
                                                 after: opened.last?.window, onClosed: onClosed)
        surface.onWindowClosed = { [weak self] in self?.onWindowsChanged?() }
        opened.append(surface)
        // Promote and install the menu before asking AppKit to make this window key.
        onWindowsChanged?()
        NSApp.activate(ignoringOtherApps: true)
        surface.window?.makeKeyAndOrderFront(nil)
        return surface
    }
}

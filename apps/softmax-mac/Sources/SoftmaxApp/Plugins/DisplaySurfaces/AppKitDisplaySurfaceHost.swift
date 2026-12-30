import AppKit
import SoftmaxCore
import SwiftUI

/// One regular, resizable window per surface. Registered with `SoftmaxWindowExclusionRegistry`
/// so screen capture excludes it like every other Softmax window. Not part of `appWindows`.
@MainActor final class AppKitDisplaySurfaceWindow: NSObject, DisplaySurfaceWindow, NSWindowDelegate {
    private(set) var window: NSWindow?
    private let id: SurfaceID
    private let onClosed: @MainActor (SurfaceID) -> Void
    private var mapSession: MapSurfaceSession?
    private let player: (any MoviePlayerHandle)?
    var onWindowClosed: (() -> Void)?
    private var closing = false
    private var widgetModel: LiveWidgetModel?
    private var edgeObserver: NSObjectProtocol?
    private(set) var edgeIndex = 0

    func updateWidget(_ widget: DisplayWidget) -> Bool {
        guard !closing, let widgetModel else { return false }
        widgetModel.value = widget
        return true
    }

    private func pinToEdge() {
        guard let window, let screen = window.screen ?? NSScreen.main else { return }
        window.setFrame(WorkspaceSurfaceLayout.frame(size: window.frame.size, visible: screen.visibleFrame,
                                                     index: edgeIndex), display: true)
    }

    func windowDidEndLiveResize(_ notification: Notification) {
        if window?.level == .floating { pinToEdge() }
    }

    private func stopObserving() {
        if let edgeObserver { NotificationCenter.default.removeObserver(edgeObserver) }
        edgeObserver = nil
        widgetModel = nil
    }

    init(id: SurfaceID, content: DisplayContent, title: String, policy: DisplayURLPolicy,
         after previous: NSWindow?, edgeIndex: Int = 0, onClosed: @escaping @MainActor (SurfaceID) -> Void) {
        self.id = id
        self.onClosed = onClosed
        let root: AnyView
        switch content {
<<<<<<< 2ce7a9ff55fcd5d3986f61d6b17349504a97078a
        case .shelf(let urls):
            root = AnyView(SoftmaxWindowRoot { FileStagingShelfView(urls: urls, policy: policy) }); player = nil
        case .widget(let value):
            let model = LiveWidgetModel(value)
            widgetModel = model
            root = AnyView(SoftmaxWindowRoot { LiveWidgetSurfaceView(model: model) }); player = nil
=======
        case .map(let map):
            let session = MapSurfaceSession(map: map)
            mapSession = session
            root = AnyView(SoftmaxWindowRoot { MapSurfaceView(session: session) }); player = nil
>>>>>>> b9b2104045a7bb52298c038e4dd53a49a9f3567c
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
        let compact = content.kindName == "widget" || content.kindName == "shelf"
        let win = NSWindow(contentRect: NSRect(x: 0, y: 0, width: compact ? 340 : 960, height: compact ? 360 : 640),
                           styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        win.title = title
        win.isReleasedWhenClosed = false
        win.contentMinSize = NSSize(width: compact ? 280 : 320, height: compact ? 160 : 240)
        if compact {
            win.level = .floating
            win.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        }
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
        self.edgeIndex = edgeIndex
        if compact {
            pinToEdge()
            edgeObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in self?.pinToEdge() }
            }
        }
    }

    func updateMap(_ map: DisplayMap) -> Bool {
        guard !closing, let mapSession else { return false }
        mapSession.update(map)
        return true
    }

    func close() {
        guard !closing else { return }
        closing = true
<<<<<<< 2ce7a9ff55fcd5d3986f61d6b17349504a97078a
        stopObserving()
=======
        mapSession?.release(); mapSession = nil
>>>>>>> b9b2104045a7bb52298c038e4dd53a49a9f3567c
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
<<<<<<< 2ce7a9ff55fcd5d3986f61d6b17349504a97078a
        stopObserving()
=======
        mapSession?.release(); mapSession = nil
>>>>>>> b9b2104045a7bb52298c038e4dd53a49a9f3567c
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
        // The lowest slot no open compact window holds: closing an older one must not stack the next on a survivor.
        let taken = Set(opened.filter { $0.window?.level == .floating }.map { $0.edgeIndex })
        var slot = 0
        while taken.contains(slot) { slot += 1 }
        let surface = AppKitDisplaySurfaceWindow(id: id, content: content, title: title, policy: policyProvider(),
                                                 after: opened.last?.window, edgeIndex: slot, onClosed: onClosed)
        surface.onWindowClosed = { [weak self] in self?.onWindowsChanged?() }
        opened.append(surface)
        // Promote and install the menu before asking AppKit to make this window key.
        onWindowsChanged?()
        if content.kindName == "widget" || content.kindName == "shelf" {
            // Front order follows slot order, so a cascaded window never hides an earlier one's title bar.
            for compact in opened.sorted(by: { $0.edgeIndex < $1.edgeIndex }) {
                guard let window = compact.window, window.level == .floating, !window.isMiniaturized else { continue }
                window.orderFrontRegardless()
            }
        } else {
            NSApp.activate(ignoringOtherApps: true)
            surface.window?.makeKeyAndOrderFront(nil)
        }
        return surface
    }
}

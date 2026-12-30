import AppKit
import SoftmaxCore
import SwiftUI

/// One regular, resizable window per surface. Registered with `SoftmaxWindowExclusionRegistry`
/// so screen capture excludes it like every other Softmax window. Not part of `appWindows`.
@MainActor final class AppKitDisplaySurfaceWindow: NSObject, DisplaySurfaceWindow, NSWindowDelegate {
    private(set) var window: NSWindow?
    private let id: SurfaceID
    private let onClosed: @MainActor (SurfaceID) -> Void
    private var presentationModel: DisplayPresentationViewModel?
    private var presentationSession: (any DisplayPresentationSession)?
    private var sourceSession: SourceSurfaceSession?
    private(set) var pdfSession: PDFSurfaceSession?
    private var mapSession: MapSurfaceSession?
    private var sceneSession: Scene3DSession?
    private(set) var audioSession: AudioSurfaceSession?
    private(set) var liveSession: LiveStreamSession?
    private let player: (any MoviePlayerHandle)?
    var onWindowClosed: (() -> Void)?
    var onPlacementChanged: (() -> Void)?
    private var liveWindowBox: LiveStreamWindowBox?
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
        if window?.level == .floating { onPlacementChanged?() }
    }

    func windowDidChangeScreen(_ notification: Notification) {
        if window?.level == .floating { onPlacementChanged?() }
    }

    private func stopObserving() {
        if let edgeObserver { NotificationCenter.default.removeObserver(edgeObserver) }
        edgeObserver = nil
        widgetModel = nil
    }

    init(id: SurfaceID, content: DisplayContent, title: String, policy: DisplayURLPolicy,
<<<<<<< 8e99ee4869ce9aa06fdb21367788dbc7ceae34a9
         after previous: NSWindow?, preparedPDF: PDFSurfaceSession? = nil, liveRegistration: LiveStreamRegistration? = nil, edgeIndex: Int = 0, onClosed: @escaping @MainActor (SurfaceID) -> Void) {
        self.id = id
        self.onClosed = onClosed
        let root: AnyView
        switch content {
        case .pdf(let url):
            let session = preparedPDF ?? PDFSurfaceSession(url: url, policy: policy)
            pdfSession = session
            root = AnyView(SoftmaxWindowRoot { PDFSurfaceView(session: session) }); player = nil
        case .liveStream(let stream):
            let session = LiveStreamSession(source: stream, policy: policy,
                companion: liveRegistration?.surface == stream ? liveRegistration?.makeCompanion() : nil)
            liveSession = session
            // WindowBox is weak: SwiftUI closures must not keep a closed NSWindow alive.
            let box = LiveStreamWindowBox()
            liveWindowBox = box
            root = AnyView(SoftmaxWindowRoot {
                LiveStreamSurfaceView(session: session,
                    end: { session.end(); box.window?.performClose(nil) },
                    pictureInPicture: { box.toggleFloating() },
                    fullscreen: { box.window?.toggleFullScreen(nil) })
            }); player = nil
        case .code, .diff, .log:
            let session = SourceSurfaceSession(content: content)
            sourceSession = session
            root = AnyView(SoftmaxWindowRoot { SourceSurfaceView(session: session) }); player = nil
        case .shelf(let urls):
            root = AnyView(SoftmaxWindowRoot { FileStagingShelfView(urls: urls, policy: policy) }); player = nil
        case .widget(let value):
            let model = LiveWidgetModel(value)
            widgetModel = model
            root = AnyView(SoftmaxWindowRoot { LiveWidgetSurfaceView(model: model) }); player = nil
        case .map(let map):
            let session = MapSurfaceSession(map: map)
            mapSession = session
            root = AnyView(SoftmaxWindowRoot { MapSurfaceView(session: session) }); player = nil
        case .scene3d(let scene):
            let session = Scene3DSession(scene: scene)
            sceneSession = session
            root = AnyView(SoftmaxWindowRoot { Scene3DSurfaceView(session: session) }); player = nil
        case .audio(let audio):
            let session = AudioSurfaceSession(audio: audio, policy: policy)
            audioSession = session
            root = AnyView(SoftmaxWindowRoot { AudioSurfaceView(session: session) }); player = nil
        case .imageCollection(let collection):
            root = AnyView(ImageSurfaceView(collection: collection, policy: policy)); player = nil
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
=======
         surfaceRegistry: DisplaySurfaceRegistry? = nil, after previous: NSWindow?, liveRegistration: LiveStreamRegistration? = nil, edgeIndex: Int = 0, onClosed: @escaping @MainActor (SurfaceID) -> Void) {
        self.id = id
        self.onClosed = onClosed
        let root: AnyView
        if let builtIn = BuiltInDisplayViews.factories[content.kindName]?(content, policy) {
            root = builtIn.view; player = builtIn.player
        } else {
            switch content {
            case .presentation(let value):
                // Manager admission resolved this exact kind before window creation.
                if let definition = try? surfaceRegistry?.definition(for: value.kind) {
                    let session = definition.makeSession(value)
                    presentationSession = session
                    let model = DisplayPresentationViewModel(session.view)
                    presentationModel = model
                    root = AnyView(SoftmaxWindowRoot { DisplayPresentationView(model: model) })
                } else {
                    root = AnyView(SoftmaxWindowRoot { Text("Presentation unavailable") })
                }
                player = nil
            case .liveStream(let stream):
                let session = LiveStreamSession(source: stream, policy: policy,
                    companion: liveRegistration?.surface == stream ? liveRegistration?.makeCompanion() : nil)
                liveSession = session
                // WindowBox is weak: SwiftUI closures must not keep a closed NSWindow alive.
                let box = LiveStreamWindowBox()
                liveWindowBox = box
                root = AnyView(SoftmaxWindowRoot {
                    LiveStreamSurfaceView(session: session,
                        end: { session.end(); box.window?.performClose(nil) },
                        pictureInPicture: { box.toggleFloating() },
                        fullscreen: { box.window?.toggleFullScreen(nil) })
                }); player = nil
            case .code, .diff, .log:
                let session = SourceSurfaceSession(content: content)
                sourceSession = session
                root = AnyView(SoftmaxWindowRoot { SourceSurfaceView(session: session) }); player = nil
            case .shelf(let urls):
                root = AnyView(SoftmaxWindowRoot { FileStagingShelfView(urls: urls, policy: policy) }); player = nil
            case .widget(let value):
                let model = LiveWidgetModel(value)
                widgetModel = model
                root = AnyView(SoftmaxWindowRoot { LiveWidgetSurfaceView(model: model) }); player = nil
            case .map(let map):
                let session = MapSurfaceSession(map: map)
                mapSession = session
                root = AnyView(SoftmaxWindowRoot { MapSurfaceView(session: session) }); player = nil
            case .scene3d(let scene):
                let session = Scene3DSession(scene: scene)
                sceneSession = session
                root = AnyView(SoftmaxWindowRoot { Scene3DSurfaceView(session: session) }); player = nil
            case .audio(let audio):
                let session = AudioSurfaceSession(audio: audio, policy: policy)
                audioSession = session
                root = AnyView(SoftmaxWindowRoot { AudioSurfaceView(session: session) }); player = nil
            case .image, .imageCollection, .movie, .text, .table, .web:
                preconditionFailure("Missing built-in display factory")
            }
>>>>>>> c2d3e670ecb88ce067b064d6eddca2e14f0ecad2
        }
        super.init()
        let compact = content.kindName == "widget" || content.kindName == "shelf"
        let win = NSWindow(contentRect: NSRect(x: 0, y: 0, width: compact ? 340 : 960, height: compact ? 360 : 640),
                           styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        win.title = title
        win.isReleasedWhenClosed = false
        win.contentMinSize = NSSize(width: compact ? 280 : 320, height: compact ? 160 : content.kindName == "pdf" ? 480 : 240)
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
        liveWindowBox?.window = win
        self.edgeIndex = edgeIndex
        if compact {
            pinToEdge()
            edgeObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in self?.onPlacementChanged?() }
            }
        }
    }

<<<<<<< 8e99ee4869ce9aa06fdb21367788dbc7ceae34a9
    func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState? {
        guard !closing else { return nil }
        return pdfSession?.apply(update)
    }

    func pdfState() -> DisplayPDFState? { closing ? nil : pdfSession?.snapshot() }

=======
    func updatePresentation(_ presentation: DisplayPresentation) -> Bool {
        guard !closing else { return false }
        guard let session = presentationSession, session.update(presentation) else { return false }
        presentationModel?.view = session.view
        return true
    }

>>>>>>> c2d3e670ecb88ce067b064d6eddca2e14f0ecad2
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

    var sceneParts: [String]? { sceneSession.flatMap { $0.failure == nil ? $0.parts : nil } }

    func updateScene(_ scene: DisplayScene3D) -> Bool {
        guard !closing, let sceneSession else { return false }
        return sceneSession.update(scene)
    }

    func seekAudio(seconds: Double, span: Int?) -> Bool {
        guard !closing, let audioSession else { return false }
        return audioSession.seek(to: seconds, span: span)
    }

    func close() {
        guard !closing else { return }
        closing = true
        stopObserving()
        presentationSession?.close(); presentationSession = nil; presentationModel = nil
        sourceSession?.release(); sourceSession = nil
        mapSession?.release(); mapSession = nil
        pdfSession?.release(); pdfSession = nil
        sceneSession?.release(); sceneSession = nil
        audioSession?.stopAndRelease(); audioSession = nil
        player?.stopAndRelease()
        liveSession?.end(); liveSession = nil
        liveWindowBox = nil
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
        stopObserving()
        presentationSession?.close(); presentationSession = nil; presentationModel = nil
        sourceSession?.release(); sourceSession = nil
        mapSession?.release(); mapSession = nil
        pdfSession?.release(); pdfSession = nil
        sceneSession?.release(); sceneSession = nil
        audioSession?.stopAndRelease(); audioSession = nil
        player?.stopAndRelease()
        liveSession?.end(); liveSession = nil
        liveWindowBox = nil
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
    var surfaceRegistry: DisplaySurfaceRegistry?
    var liveRegistrationProvider: (String) -> LiveStreamRegistration? = { _ in nil }
    var policyProvider: () -> DisplayURLPolicy = { .standard() }

    /// Lifecycle facts only; AppDelegate owns activation policy and the main menu.
    var onWindowsChanged: (() -> Void)?
    var hasOpenWindows: Bool { opened.contains { $0.window != nil } }

    /// Oldest first. A closed surface has no window and is dropped on the next open.
    private var opened: [AppKitDisplaySurfaceWindow] = []
    private var reflowing = false

    /// All windows on a screen share cell geometry; resizing one must reposition its neighbors too.
    func reflowCompactWindows() {
        guard !reflowing else { return }
        reflowing = true
        defer { reflowing = false }
        let compact = opened.filter { $0.window?.level == .floating }
            .sorted { $0.edgeIndex < $1.edgeIndex }
        let groups = Dictionary(grouping: compact) { surface in
            (surface.window?.screen ?? NSScreen.main).map { ObjectIdentifier($0) }
        }
        for group in groups.values {
            guard let screen = group.first?.window?.screen ?? NSScreen.main else { continue }
            let cell = NSSize(width: group.compactMap { $0.window?.frame.width }.max() ?? 340,
                              height: group.compactMap { $0.window?.frame.height }.max() ?? 360)
            for surface in group {
                guard let window = surface.window else { continue }
                window.setFrame(WorkspaceSurfaceLayout.frame(size: window.frame.size, visible: screen.visibleFrame,
                    index: surface.edgeIndex, slotSize: cell), display: true)
                // Later cascade layers sit below earlier title bars and in front of their content.
                if !window.isMiniaturized { window.orderFrontRegardless() }
            }
        }
    }

    func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                    onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
        makeWindow(id: id, content: content, title: title, preparedPDF: nil, onClosed: onClosed)
    }

    func preparePDF(url: URL, policy: DisplayURLPolicy, update: DisplayPDFUpdate) throws -> any DisplayPreparedPDF {
        let session = PDFSurfaceSession(url: url, policy: policy)
        guard session.apply(update) != nil else { session.release(); throw DisplaySurfaceError.invalidPDF }
        return session
    }

    func makePDFWindow(id: SurfaceID, content: DisplayContent, title: String, prepared: any DisplayPreparedPDF,
                       onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
        // This host only produces PDFSurfaceSession in preparePDF; preserve that same snapshot.
        makeWindow(id: id, content: content, title: title, preparedPDF: prepared as? PDFSurfaceSession, onClosed: onClosed)
    }

    private func makeWindow(id: SurfaceID, content: DisplayContent, title: String, preparedPDF: PDFSurfaceSession?,
                            onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
        opened.removeAll { $0.window == nil }
        // The lowest slot no open compact window holds: closing an older one must not stack the next on a survivor.
        let taken = Set(opened.filter { $0.window?.level == .floating }.map { $0.edgeIndex })
        var slot = 0
        while taken.contains(slot) { slot += 1 }
        let surface = AppKitDisplaySurfaceWindow(id: id, content: content, title: title, policy: policyProvider(),
<<<<<<< 8e99ee4869ce9aa06fdb21367788dbc7ceae34a9
                                                 after: opened.last?.window, preparedPDF: preparedPDF, liveRegistration: {
=======
                                                 surfaceRegistry: surfaceRegistry, after: opened.last?.window, liveRegistration: {
>>>>>>> c2d3e670ecb88ce067b064d6eddca2e14f0ecad2
            if case .liveStream(let stream) = content { return liveRegistrationProvider(stream.id) }
            return nil
        }(), edgeIndex: slot, onClosed: onClosed)
        surface.onPlacementChanged = { [weak self] in self?.reflowCompactWindows() }
        surface.onWindowClosed = { [weak self] in
            self?.reflowCompactWindows()
            self?.onWindowsChanged?()
        }
        opened.append(surface)
        // Promote and install the menu before asking AppKit to make this window key.
        onWindowsChanged?()
        if content.kindName == "widget" || content.kindName == "shelf" {
            reflowCompactWindows()
        } else {
            NSApp.activate(ignoringOtherApps: true)
            surface.window?.makeKeyAndOrderFront(nil)
        }
        return surface
    }
}

/// Uses .normal windows even while floating, so compact shelf reflow never moves a live drop-in.
@MainActor private final class LiveStreamWindowBox {
    weak var window: NSWindow?
    private var savedFrame: NSRect?
    func toggleFloating() {
        guard let window else { return }
        if let savedFrame {
            window.level = .normal
            window.setFrame(savedFrame, display: true)
            self.savedFrame = nil
        } else {
            savedFrame = window.frame
            window.level = NSWindow.Level(rawValue: NSWindow.Level.floating.rawValue + 1)
            window.setContentSize(NSSize(width: 480, height: 320))
        }
    }
}

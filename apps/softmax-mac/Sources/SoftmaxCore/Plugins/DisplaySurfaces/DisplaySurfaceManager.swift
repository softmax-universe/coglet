import Foundation

public typealias SurfaceID = UUID

public struct DisplaySurfaceInfo: Equatable, Sendable, Identifiable {
    public let id: SurfaceID
    public let title: String
    public let content: DisplayContent
}

public enum DisplaySurfaceError: Error, Equatable, Sendable {
    case invalidPDF
    case invalidImageEdit
    case invalidImage
    case invalidAudio
    case invalidMap
    case invalidScene
    case unreadableScene
    case invalidText
    case pluginDisabled
    case rejected(DisplayURLRejection)
}

/// One open surface window. The AppKit implementation lives in the app target; tests inject a fake.
@MainActor public protocol DisplaySurfaceWindow: AnyObject {
    /// Closes the window and releases everything it holds (movie player, web view). Idempotent.
    func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState?
    func finishPDFSearch() async -> DisplayPDFState?
    func pdfState() -> DisplayPDFState?
    func updateUI(_ state: DisplayUIState) -> Bool
    func configureUIEvents(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void)
    func close()
    func updatePresentation(_ presentation: DisplayPresentation) -> Bool
    func updateLog(_ log: DisplayLog) -> Bool
    func configureDiffReview(_ handler: @escaping @MainActor (Int, Bool) -> Void)
    var whiteboardSession: WhiteboardSession? { get }
    func updateWidget(_ widget: DisplayWidget) -> Bool
    func updateImageEdit(_ recipe: DisplayImageEdit) -> Bool
    func updateMap(_ map: DisplayMap) -> Bool
    func updateScene(_ scene: DisplayScene3D) -> Bool
    /// The named parts of the scene shown, or nil when there is none or its model could not be read.
    var sceneParts: [String]? { get }
    /// Seeks an audio window; `span` pins the highlight to one transcript entry.
    func seekAudio(seconds: Double, span: Int?) -> Bool
}

extension DisplaySurfaceWindow {
    public func updateUI(_ state: DisplayUIState) -> Bool { false }
    public func configureUIEvents(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void) {}
    public func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState? { nil }
    public func finishPDFSearch() async -> DisplayPDFState? { pdfState() }
    public func pdfState() -> DisplayPDFState? { nil }
    public func updatePresentation(_ presentation: DisplayPresentation) -> Bool { false }
    public func updateLog(_ log: DisplayLog) -> Bool { false }
    public func configureDiffReview(_ handler: @escaping @MainActor (Int, Bool) -> Void) {}
    public var whiteboardSession: WhiteboardSession? { nil }
    public func updateWidget(_ widget: DisplayWidget) -> Bool { false }
    public func updateImageEdit(_ recipe: DisplayImageEdit) -> Bool { false }
    public func updateMap(_ map: DisplayMap) -> Bool { false }
    public func updateScene(_ scene: DisplayScene3D) -> Bool { false }
    public var sceneParts: [String]? { nil }
    public func seekAudio(seconds: Double, span: Int?) -> Bool { false }
}

/// Prepared, unpresented PDF snapshot. Admission and the initial update precede eviction.
@MainActor public protocol DisplayPreparedPDF: AnyObject {
    func snapshot() -> DisplayPDFState?
    func dispose()
}

/// Creates windows for validated content. `onClosed` must be called when the *user* closes the window.
@MainActor public protocol DisplaySurfaceHost: AnyObject {
    func preparePDF(url: URL, policy: DisplayURLPolicy, update: DisplayPDFUpdate) async throws -> any DisplayPreparedPDF
    func makePDFWindow(id: SurfaceID, content: DisplayContent, title: String, prepared: any DisplayPreparedPDF,
                       onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow
    func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                    onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow
}

extension DisplaySurfaceHost {
    public func preparePDF(url: URL, policy: DisplayURLPolicy, update: DisplayPDFUpdate) async throws -> any DisplayPreparedPDF {
        throw DisplaySurfaceError.invalidPDF
    }
    public func makePDFWindow(id: SurfaceID, content: DisplayContent, title: String, prepared: any DisplayPreparedPDF,
                              onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
        makeWindow(id: id, content: content, title: title, onClosed: onClosed)
    }
}

/// Owns the display-surface windows. At most `maxSurfaces` are open; the oldest is closed first.
/// `open` is refused while the plugin is disabled and disabling closes every surface.
@MainActor public final class DisplaySurfaceManager: ObservableObject {
    public nonisolated static let pluginID = "display-surfaces"
    public static let maxSurfaces = 8

    @Published public internal(set) var surfaces: [DisplaySurfaceInfo] = []
    public private(set) var isEnabled: Bool
    /// Set by the app; `display.annotate_screen` is unavailable without one.
    public var annotationHost: (any ScreenAnnotationHosting)?
    public let surfaceRegistry = DisplaySurfaceRegistry()
    public private(set) var policy: DisplayURLPolicy

    public var onUIEvent: (@MainActor (SurfaceID, DisplayUIEvent) -> Void)?
    public private(set) var liveStreams: [String: LiveStreamRegistration] = [:]

    /// Replace/revoke only after retiring every window tied to the previous registration.
    public func registerLiveStream(_ registration: LiveStreamRegistration) throws {
        try registration.surface.validate(policy: policy)
        unregisterLiveStream(registration.surface.id)
        liveStreams[registration.surface.id] = registration
    }

    public func unregisterLiveStream(_ sourceID: String) {
        for info in surfaces {
            if case .liveStream(let stream) = info.content, stream.id == sourceID { close(info.id) }
        }
        liveStreams.removeValue(forKey: sourceID)
    }

    private var preparationEpoch = UUID()

    private var decisions: [SurfaceID: [Int: Bool]] = [:]

    private let host: any DisplaySurfaceHost
    var windows: [SurfaceID: any DisplaySurfaceWindow] = [:]
    var whiteboards: [SurfaceID: WhiteboardSession] = [:]

    public init(host: any DisplaySurfaceHost, policy: DisplayURLPolicy = .standard(), isEnabled: Bool = true) {
        self.host = host
        self.policy = policy
        self.isEnabled = isEnabled
    }

    public func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        if !enabled { closeAll(); annotationHost?.clear() }
    }

    /// Grants `file://` access to a folder or file the user picked in an open panel.
    public func allowUserChosen(_ url: URL) { policy = policy.allowing(userChosen: url) }

    /// Validates `content`, opens a window and returns its id. Evicts the oldest surface beyond the cap.
    @discardableResult
    public func open(_ content: DisplayContent, title: String? = nil, pdfUpdate: DisplayPDFUpdate = .init()) throws -> SurfaceID {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        try validate(content)
        let id = SurfaceID()
        let resolved = Self.title(title, for: content)
        let onClosed: @MainActor (SurfaceID) -> Void = { [weak self] closed in self?.windowClosedByUser(closed) }
        let window: any DisplaySurfaceWindow
        if case .pdf = content {
            // PDF callers must use openAsync: never fall back to synchronous decoding.
            throw DisplaySurfaceError.invalidPDF
        } else {
            window = host.makeWindow(id: id, content: content, title: resolved, onClosed: onClosed)
        }
        // Scene decoding can fail even after URL admission. Commit capacity eviction only once
        // the replacement is ready; failure must leave every existing surface untouched.
        if case .scene3d = content, window.sceneParts == nil {
            window.close()
            throw DisplaySurfaceError.unreadableScene
        }
        while surfaces.count >= Self.maxSurfaces, let oldest = surfaces.first { close(oldest.id) }
        windows[id] = window
        if case .whiteboard(let board) = content {
            whiteboards[id] = windows[id]?.whiteboardSession ?? WhiteboardSession(board)
        }
        surfaces.append(DisplaySurfaceInfo(id: id, title: resolved, content: content))
        if case .diff(let diff) = content, diff.review {
            windows[id]?.configureDiffReview { [weak self] hunk, approved in
                guard let self, self.isEnabled, self.windows[id] != nil,
                      diff.hunks.indices.contains(hunk), self.decisions[id]?[hunk] == nil else { return }
                self.decisions[id, default: [:]][hunk] = approved
            }
        }
        if case .liveUI = content {
            windows[id]?.configureUIEvents { [weak self] event in
                guard let self, self.isEnabled, self.windows[id] != nil else { return }
                self.onUIEvent?(id, event)
            }
        }
        return id
    }

    /// Preparation may suspend; close-all/disable and task cancellation retire its publication.
    @discardableResult
    public func openAsync(_ content: DisplayContent, title: String? = nil,
                          pdfUpdate: DisplayPDFUpdate = .init(), replacing: SurfaceID? = nil) async throws -> SurfaceID {
        guard case .pdf(let url) = content else { return try open(content, title: title) }
        try validate(content)
        try pdfUpdate.validate()
        try Task.checkCancellation()
        guard replacing.map({ windows[$0] != nil }) ?? true else { throw CancellationError() }
        let epoch = preparationEpoch
        let prepared = try await host.preparePDF(url: url, policy: policy, update: pdfUpdate)
        var published = false
        defer { if !published { prepared.dispose() } }
        try Task.checkCancellation()
        guard isEnabled, epoch == preparationEpoch,
              replacing.map({ windows[$0] != nil }) ?? true else { throw CancellationError() }
        guard prepared.snapshot() != nil else { throw DisplaySurfaceError.invalidPDF }
        let id = SurfaceID(), resolved = Self.title(title, for: content)
        let window = host.makePDFWindow(id: id, content: content, title: resolved, prepared: prepared) { [weak self] in
            self?.windowClosedByUser($0)
        }
        if let replacing { close(replacing) }
        while surfaces.count >= Self.maxSurfaces, let oldest = surfaces.first { close(oldest.id) }
        windows[id] = window
        surfaces.append(DisplaySurfaceInfo(id: id, title: resolved, content: content))
        published = true
        // The window now owns the session. Do not dispose it on success.
        return id
    }

    /// Shared admission check, also used before an agent replaces an existing window.
    func validate(_ content: DisplayContent) throws {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        if let url = content.url {
            if case .failure(let rejection) = policy.validate(url) { throw DisplaySurfaceError.rejected(rejection) }
        }
        switch content {
        case .pdf(let url):
            guard url.isFileURL else { throw DisplaySurfaceError.invalidPDF }
        case .presentation(let value):
            if !value.text.isEmpty { try DisplayTextPolicy.validate(value.text) }
            try surfaceRegistry.definition(for: value.kind).validate(value)
        case .liveStream(let stream):
            try stream.validate(policy: policy)
            guard liveStreams[stream.id]?.surface == stream else { throw LiveStreamError.denied }
        case .imageCollection(let collection): try collection.validate(policy: policy)
        case .code(let code): try code.validate()
        case .diff(let diff): try diff.validate()
        case .widget(let widget): try widget.validate()
        case .shelf(let urls):
            guard (1...32).contains(urls.count) else { throw DisplaySurfaceError.invalidText }
            for url in urls {
                guard url.isFileURL else { throw DisplaySurfaceError.invalidText }
                if case .failure(let rejection) = policy.validate(url) { throw DisplaySurfaceError.rejected(rejection) }
            }
        case .liveUI(let ui): try ui.validate()
        case .imageEditor(_, let recipe): try recipe.validate()
        case .map(let map): try map.validate()
        case .scene3d(let scene):
            try scene.validate()
            if let url = scene.modelURL, case .failure(let rejection) = policy.validate(url) {
                throw DisplaySurfaceError.rejected(rejection)
            }
        case .audio(let audio): try audio.validate()
        case .whiteboard(let board): try board.validate()
        case .text(let text): try DisplayTextPolicy.validate(text)
        case .table(let text): _ = try DisplayTextPolicy.tableRows(text)
        default: break
        }
    }

    public func appendLog(_ id: SurfaceID, text: String) throws -> Bool {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .log(var log) = surfaces[index].content else { return false }
        try log.append(text)
        guard windows[id]?.updateLog(log) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .log(log))
        return true
    }

    /// Decisions remain queryable until close, bounded by the 100-hunk admission cap.
    public func diffDecisions(_ id: SurfaceID) -> [Int: Bool]? {
        guard isEnabled, let info = surfaces.first(where: { $0.id == id }),
              case .diff(let diff) = info.content, diff.review else { return nil }
        return decisions[id] ?? [:]
    }

    /// Updates only an existing map; validation precedes any visible change.
    public func updateMap(_ id: SurfaceID, map: DisplayMap) throws -> Bool {
        try validate(.map(map))
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .map = surfaces[index].content,
              windows[id]?.updateMap(map) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .map(map))
        return true
    }

    public func updateImageEdit(_ id: SurfaceID, recipe: DisplayImageEdit) throws -> Bool {
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .imageEditor(let url, _) = surfaces[index].content else { return false }
        try validate(.imageEditor(url, recipe))
        guard windows[id]?.updateImageEdit(recipe) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .imageEditor(url, recipe))
        return true
    }

    /// Only an open audio window, and only a transcript entry it has.
    public func seekAudio(_ id: SurfaceID, seconds: Double, span: Int?) throws -> Bool {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        guard seconds.isFinite, (0...3600).contains(seconds),
              let info = surfaces.first(where: { $0.id == id }), case .audio(let audio) = info.content,
              span.map({ audio.transcript.indices.contains($0) }) ?? true else { return false }
        return windows[id]?.seekAudio(seconds: seconds, span: span) == true
    }

    /// Convenience for typed-string callers (menu item, voice commands): picks image/movie/web by the
    /// URL's extension unless `kind` is given, validating with the same policy.
    @discardableResult
    public func open(urlString: String, kind: String? = nil, title: String? = nil) throws -> SurfaceID {
        switch policy.validate(urlString) {
        case .failure(let rejection): throw DisplaySurfaceError.rejected(rejection)
        case .success(let url): return try open(Self.content(for: url, kind: kind), title: title)
        }
    }

    @discardableResult
    public func openAsync(urlString: String, kind: String? = nil, title: String? = nil) async throws -> SurfaceID {
        switch policy.validate(urlString) {
        case .failure(let rejection): throw DisplaySurfaceError.rejected(rejection)
        case .success(let url): return try await openAsync(Self.content(for: url, kind: kind), title: title)
        }
    }

    @discardableResult
    public func close(_ id: SurfaceID) -> Bool {
        guard let index = surfaces.firstIndex(where: { $0.id == id }) else { return false }
        decisions.removeValue(forKey: id)
        surfaces.remove(at: index)
        whiteboards.removeValue(forKey: id)?.release()
        windows.removeValue(forKey: id)?.close()
        return true
    }

    public func closeAll() {
        preparationEpoch = UUID()
        for info in surfaces { close(info.id) }
    }

    public func list() -> [DisplaySurfaceInfo] { surfaces }

    private func windowClosedByUser(_ id: SurfaceID) {
        guard let index = surfaces.firstIndex(where: { $0.id == id }) else { return }
        decisions.removeValue(forKey: id)
        surfaces.remove(at: index)
        // The window is already closing; still release its resources (idempotent).
        whiteboards.removeValue(forKey: id)?.release()
        windows.removeValue(forKey: id)?.close()
    }

    static func title(_ title: String?, for content: DisplayContent) -> String {
        if let title, !title.isEmpty { return title }
        if case .presentation(let value) = content { return value.kind }
        if case .liveStream(let stream) = content { return stream.title }
        if case .widget(let widget) = content { return widget.title }
        if case .shelf = content { return "File shelf" }
        if case .map = content { return "Map" }
        if case .scene3d = content { return "3D scene" }
        if case .code = content { return "Code" }
        if case .diff = content { return "Diff" }
        if case .log = content { return "Terminal Output" }
        if case .whiteboard = content { return "Whiteboard" }
        guard let url = content.url else { return content.kindName == "table" ? "Table" : "Text" }
        return url.isFileURL ? url.lastPathComponent : (url.host ?? url.absoluteString)
    }

    static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "heic", "tiff", "tif", "bmp", "webp", "svg"]
    static let movieExtensions: Set<String> = ["mp4", "m4v", "mov", "m3u8", "mp3", "m4a", "wav"]
    /// Audio without an explicit kind gets the waveform window; `kind: "movie"` still plays it as before.
    static let audioExtensions: Set<String> = ["mp3", "m4a", "wav", "aac", "aif", "aiff", "caf"]

    static func content(for url: URL, kind: String?) -> DisplayContent {
        switch kind?.lowercased() {
        case "pdf": return .pdf(url)
        case "image": return .image(url)
        case "movie": return .movie(url)
        case "web": return .web(url)
        default: break
        }
        let ext = url.pathExtension.lowercased()
        if ext == "pdf" { return .pdf(url) }
        if imageExtensions.contains(ext) { return .image(url) }
        if audioExtensions.contains(ext) { return .audio(DisplayAudio(url: url)) }
        if movieExtensions.contains(ext) { return .movie(url) }
        return .web(url)
    }
}

/// Built-in plugin wrapper: disabling closes every surface and refuses `open`.
@MainActor public final class DisplaySurfacesPlugin: SoftmaxPlugin {
    public nonisolated static let descriptor = PluginDescriptor(
        id: DisplaySurfaceManager.pluginID, name: "Display surfaces",
        summary: "Show media, audio timelines, pages, text, tables, maps, 3D scenes, file shelves, live cards, code, diffs and log tails in native Softmax windows.", kinds: [.surface])
    public var descriptor: PluginDescriptor { Self.descriptor }
    public let manager: DisplaySurfaceManager

    public init(manager: DisplaySurfaceManager) { self.manager = manager }

    public func activate() { manager.setEnabled(true) }
    public func deactivate() { manager.setEnabled(false) }
}

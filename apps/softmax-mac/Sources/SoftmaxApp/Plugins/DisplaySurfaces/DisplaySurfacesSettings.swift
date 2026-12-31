import AppKit
import SoftmaxCore
import SwiftUI
import UniformTypeIdentifiers

/// Developer entry for manually exercising display surfaces (Settings → Connections & Advanced →
/// Advanced & Developer). Voice/agent entry points call `ShellModel.displaySurfaces` directly.
struct DisplaySurfacesSettings: View {
    @ObservedObject var model: ShellModel
    @ObservedObject private var manager: DisplaySurfaceManager
    @State private var failure: String?
    private let errorFrameChanged: ((CGRect) -> Void)?
    private let layoutFrameChanged: ((String, CGRect) -> Void)?
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.colorScheme) private var scheme

    /// `failure` and `errorFrameChanged` are for layout tests.
    init(model: ShellModel, failure: String? = nil, errorFrameChanged: ((CGRect) -> Void)? = nil,
         layoutFrameChanged: ((String, CGRect) -> Void)? = nil) {
        self.model = model
        _manager = ObservedObject(wrappedValue: model.displaySurfaces)
        _failure = State(initialValue: failure)
        self.errorFrameChanged = errorFrameChanged
        self.layoutFrameChanged = layoutFrameChanged
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            SettingsRow(title: "Display surfaces",
                        subtitle: manager.isEnabled
                            ? "\(manager.surfaces.count) open (max \(DisplaySurfaceManager.maxSurfaces))."
                            : "Turn on the Display surfaces plugin in Settings → Plugins.") {
                HStack(spacing: 8) {
                    Button("Open URL in Surface…") { promptForURL() }
                        .disabled(!manager.isEnabled)
                        .localOnlySetting(id: "settings.connections.display_surface_open_url", registry: model.appControls,
                            route: "connectedapps", role: "button", label: "Open URL in Surface…",
                            failure: model.appControlFailure)
                    Button("Open File in Surface…") { chooseFile() }
                        .disabled(!manager.isEnabled)
                        .localOnlySetting(id: "settings.connections.display_surface_open_file", registry: model.appControls,
                            route: "connectedapps", role: "button", label: "Open File in Surface…",
                            failure: model.appControlFailure)
                }
            }
            if let failure { SettingsErrorLine(text: failure, frameChanged: errorFrameChanged) }
        }
    }

    /// The URL field has the keyboard when the prompt opens, so typing and pasting work at once.
    static func urlPrompt() -> (alert: NSAlert, field: NSTextField) {
        let alert = NSAlert()
        alert.messageText = "Open URL in Surface"
        alert.informativeText = "https:// pages, images, movies and audio; http:// only for localhost. For local PDFs, use Open File in Surface."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 360, height: 24))
        field.placeholderString = "https://example.com"
        alert.accessoryView = field
        alert.addButton(withTitle: "Open"); alert.addButton(withTitle: "Cancel")
        // Lay out first: a later layout pass would choose the alert's own first responder.
        alert.layout()
        alert.window.initialFirstResponder = field
        return (alert, field)
    }

    private func promptForURL() {
        let (alert, field) = Self.urlPrompt()
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        open { try await model.displaySurfaces.openAsync(urlString: field.stringValue) }
    }

    /// Keep the picker restricted to one supported file, never a directory or arbitrary data.
    static func filePanel() -> NSOpenPanel {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
        panel.allowsOtherFileTypes = false
        panel.allowedContentTypes = [.image, .movie, .audio, .html, .pdf]
        return panel
    }

    /// Called only for a confirmed panel selection. Grant the selected file, not its parent folder;
    /// the manager still validates the URL and prepares PDFs asynchronously before publication.
    static func openChosenFile(_ url: URL, manager: DisplaySurfaceManager) async throws -> SurfaceID {
        manager.allowUserChosen(url)
        return try await manager.openAsync(urlString: url.absoluteString)
    }

    private func chooseFile() {
        let panel = Self.filePanel()
        guard panel.runModal() == .OK, let url = panel.url else { return }
        open { try await Self.openChosenFile(url, manager: model.displaySurfaces) }
    }

    private func open(_ action: @escaping @MainActor () async throws -> SurfaceID) {
        Task { @MainActor in
            do { _ = try await action(); failure = nil }
            catch DisplaySurfaceError.pluginDisabled { failure = "Display surfaces are turned off." }
            catch DisplaySurfaceError.rejected { failure = "That URL is not allowed." }
            catch { failure = "Unable to open the surface." }
        }
    }
}

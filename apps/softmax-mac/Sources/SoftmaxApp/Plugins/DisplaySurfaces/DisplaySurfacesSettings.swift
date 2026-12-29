import AppKit
import SoftmaxCore
import SwiftUI
import UniformTypeIdentifiers

/// Developer entry for manually exercising display surfaces (Settings → Connections & Advanced →
/// Advanced & Developer). Voice/agent entry points call `ShellModel.displaySurfaces` directly.
struct DisplaySurfacesSettings: View {
    @ObservedObject var model: ShellModel
    @ObservedObject private var manager: DisplaySurfaceManager
    @Environment(\.softmaxTextScale) private var textScale
    @State private var failure: String?
    private let errorFrameChanged: ((CGRect) -> Void)?

    /// `failure` and `errorFrameChanged` are for layout tests.
    init(model: ShellModel, failure: String? = nil, errorFrameChanged: ((CGRect) -> Void)? = nil) {
        self.model = model
        _manager = ObservedObject(wrappedValue: model.displaySurfaces)
        _failure = State(initialValue: failure)
        self.errorFrameChanged = errorFrameChanged
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            SettingsRow(title: "Display surfaces",
                        subtitle: manager.isEnabled
                            ? "\(manager.surfaces.count) open (max \(DisplaySurfaceManager.maxSurfaces))."
                            : "Turn on the Display surfaces plugin in Settings → Plugins.") {
                // Side by side, the larger buttons would leave the title no width.
                let buttons = textScale > 1 ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 8))
                    : AnyLayout(HStackLayout(spacing: 8))
                buttons {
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
        alert.informativeText = "https:// pages, images and movies; http:// only for localhost."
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
        open { try model.displaySurfaces.open(urlString: field.stringValue) }
    }

    /// A file picked in the open panel is user-chosen, so its folder becomes an allowed `file://` root.
    private func chooseFile() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.image, .movie, .audio, .html]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.displaySurfaces.allowUserChosen(url)
        open { try model.displaySurfaces.open(urlString: url.absoluteString) }
    }

    private func open(_ action: () throws -> SurfaceID) {
        do { _ = try action(); failure = nil }
        catch DisplaySurfaceError.pluginDisabled { failure = "Display surfaces are turned off." }
        catch DisplaySurfaceError.rejected { failure = "That URL is not allowed." }
        catch { failure = "Unable to open the surface." }
    }
}

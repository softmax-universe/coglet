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

    /// Optional failure and geometry observations support native layout tests.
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
            // Unlike SettingsRow, this section must accept the Form's real proposal.
            // Measure complete labels first, then move actions below wrapping copy.
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 16) {
                    heading.fixedSize(horizontal: true, vertical: true)
                    Spacer(minLength: 12)
                    actions
                }
                VStack(alignment: .leading, spacing: 12) {
                    heading
                    actions
                }
            }
            .padding(.vertical, 3)
            if let failure { SettingsErrorLine(text: failure, frameChanged: errorFrameChanged) }
        }
    }

    private var heading: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("Display surfaces")
                .font(.system(size: SettingsTypography.labelSize * scale, weight: .medium))
                .foregroundStyle(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
                .fixedSize(horizontal: false, vertical: true)
                .modifier(DisplaySurfaceTextPixelAlignment())
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                    layoutFrameChanged?("title", $0)
                }
            Text(manager.isEnabled
                ? "\(manager.surfaces.count) open (max \(DisplaySurfaceManager.maxSurfaces))."
                : "Turn on the Display surfaces plugin in Settings → Plugins.")
                .font(.system(size: SettingsTypography.subtitleSize * scale, weight: SettingsTypography.secondaryWeight))
                .foregroundStyle(SettingsTypography.secondaryInk(scheme))
                .fixedSize(horizontal: false, vertical: true)
                .modifier(DisplaySurfaceTextPixelAlignment())
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                    layoutFrameChanged?("status", $0)
                }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var actions: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { urlButton; fileButton }
            VStack(alignment: .leading, spacing: 8) { urlButton; fileButton }
        }
    }

    private var urlButton: some View {
        Button(action: promptForURL) { actionLabel("Open URL in Surface…", id: "urlLabel") }
            .fixedSize()
            .disabled(!manager.isEnabled)
            .localOnlySetting(id: "settings.connections.display_surface_open_url", registry: model.appControls,
                route: "connectedapps", role: "button", label: "Open URL in Surface…",
                failure: model.appControlFailure)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                layoutFrameChanged?("url", $0)
            }
    }

    private var fileButton: some View {
        Button(action: chooseFile) { actionLabel("Open File in Surface…", id: "fileLabel") }
            .fixedSize()
            .disabled(!manager.isEnabled)
            .localOnlySetting(id: "settings.connections.display_surface_open_file", registry: model.appControls,
                route: "connectedapps", role: "button", label: "Open File in Surface…",
                failure: model.appControlFailure)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                layoutFrameChanged?("file", $0)
            }
    }

    private func actionLabel(_ label: String, id: String) -> some View {
        Text(label)
            .fixedSize()
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                layoutFrameChanged?(id, $0)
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

/// Match SettingsRow's whole-backing-pixel text placement without changing the
/// shared row. ViewThatFits can center the heading on a half point at 1x.
private struct DisplaySurfaceTextPixelAlignment: ViewModifier {
    @Environment(\.displayScale) private var displayScale
    @State private var correction = CGSize.zero

    func body(content: Content) -> some View {
        content
            .offset(correction)
            .onGeometryChange(for: CGPoint.self) { $0.frame(in: .global).origin } action: { origin in
                correction = CGSize(
                    width: (origin.x * displayScale).rounded() / displayScale - origin.x,
                    height: (origin.y * displayScale).rounded() / displayScale - origin.y)
            }
    }
}

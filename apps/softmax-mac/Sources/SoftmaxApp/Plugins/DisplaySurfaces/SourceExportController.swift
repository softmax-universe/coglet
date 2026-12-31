import AppKit
import SwiftUI

/// One export belongs to one source session and its actual hosting window.
@MainActor final class SourceExportController: NSObject, ObservableObject {
    typealias Presenter = @MainActor (NSSavePanel, NSWindow, @escaping @MainActor (URL?) -> Void) -> Void
    typealias Writer = @Sendable (String, URL) throws -> Void

    @Published private(set) var pending = false
    @Published private(set) var error: String?
    private weak var window: NSWindow?
    private var panel: NSSavePanel?
    private var generation = UUID()
    private var accepting = false
    private var retired = false
    private let present: Presenter
    private let write: Writer
    private(set) var operation: Task<Void, Never>?

    init(present: @escaping Presenter = { panel, window, completion in
        panel.beginSheetModal(for: window) { response in
            completion(response == .OK ? panel.url : nil)
        }
    }, write: @escaping Writer = { text, url in
        try text.write(to: url, atomically: true, encoding: .utf8)
    }) {
        self.present = present
        self.write = write
        super.init()
    }

    func attach(_ window: NSWindow?) {
        guard !retired, self.window !== window else { return }
        invalidate()
        NotificationCenter.default.removeObserver(self)
        self.window = window
        if let window {
            NotificationCenter.default.addObserver(self, selector: #selector(windowClosed),
                name: NSWindow.willCloseNotification, object: window)
        }
    }

    @objc private func windowClosed() { retire() }

    func retire() {
        retired = true
        invalidate()
        NotificationCenter.default.removeObserver(self)
        window = nil
    }

    private func invalidate() {
        // Fence callbacks before ending the sheet (which may call back immediately).
        generation = UUID()
        accepting = false
        let oldPanel = panel
        panel = nil
        pending = false
        error = nil
        if let oldPanel {
            oldPanel.cancel(nil)
            if let parent = oldPanel.sheetParent { parent.endSheet(oldPanel, returnCode: .cancel) }
            oldPanel.orderOut(nil)
        }
    }

    func export(text: String) {
        guard !retired, !pending, let window else { return }
        let token = UUID()
        generation = token
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "display.txt"
        self.panel = panel
        pending = true
        accepting = true
        error = nil
        // String is a value snapshot, including the terminal tail at invocation.
        present(panel, window) { [weak self] url in
            guard let self, self.generation == token, self.accepting, !self.retired else { return }
            self.accepting = false
            self.panel = nil
            guard let url else { self.pending = false; return }
            let write = self.write
            self.operation = Task { [weak self] in
                // Never run destination I/O on the main actor, even for a local file.
                let succeeded = await Task.detached(priority: .userInitiated) {
                    do { try write(text, url); return true } catch { return false }
                }.value
                guard let self, self.generation == token, !self.retired else { return }
                self.pending = false
                self.error = succeeded ? nil : "The content could not be exported. Choose another location."
            }
        }
    }
}

/// Resolves only this view's window, never NSApp.keyWindow or another surface.
struct SourceExportWindow: NSViewRepresentable {
    let controller: SourceExportController
    final class Probe: NSView {
        weak var controller: SourceExportController?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            controller?.attach(window)
        }
    }
    func makeNSView(context: Context) -> Probe {
        let view = Probe()
        view.controller = controller
        return view
    }
    func updateNSView(_ view: Probe, context: Context) {
        if view.controller !== controller {
            view.controller?.attach(nil)
            view.controller = controller
        }
        controller.attach(view.window)
    }
    static func dismantleNSView(_ view: Probe, coordinator: ()) {
        view.controller?.attach(nil)
        view.controller = nil
    }
}

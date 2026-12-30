import AppKit
import SoftmaxCore
import SwiftUI

/// One regular, resizable window per surface. Registered with `SoftmaxWindowExclusionRegistry`
/// so screen capture excludes it like every other Softmax window. Not part of `appWindows`.
@MainActor final class AppKitDisplaySurfaceWindow: NSObject, DisplaySurfaceWindow, NSWindowDelegate {
    private(set) var window: NSWindow?
    private let id: SurfaceID
    private let onClosed: @MainActor (SurfaceID) -> Void
    private var imageSession: ImageEditorSession?
    private var presentationModel: DisplayPresentationViewModel?
    private var presentationSession: (any DisplayPresentationSession)?
    private var sourceSession: SourceSurfaceSession?

    func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState? {
        guard !closing else { return nil }
        return pdfSession?.apply(update)
    }

    func pdfState() -> DisplayPDFState? { closing ? nil : pdfSession?.snapshot() }

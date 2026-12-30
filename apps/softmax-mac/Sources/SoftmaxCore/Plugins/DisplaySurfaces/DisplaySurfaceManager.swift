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
    func pdfState() -> DisplayPDFState?
    func close()
    func updateUI(_ state: DisplayUIState) -> Bool
    func configureUIEvents(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void)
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

    public func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState? { nil }
    public func pdfState() -> DisplayPDFState? { nil }

import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

// S3b native 2D sketch engine (`overlay.sketch`, `marks_v1` and the validated output of
// `script_v1`). No JavaScript runs in this file or in Softmax.app: the isolated
// `SoftmaxOverlayWorker` evaluates `Resources/Overlay/draw-engine.js` + `draw-native.js` and
// returns a closed marks document, which `OverlaySketchDocument.decode…` re-validates here
// with ONE strict validator (the helper is never trusted).
//
// Coordinate system: a 10000x10000 integer "milli" canvas, origin top-left, mapped onto the
// sketch bounds. Widths and text sizes are milli of the SHORTER canvas side. No floats on the wire.

// Implementation is split by responsibility in this module:
// - OverlaySketchMarks: vocabulary, mark validation and edit-space transforms.
// - OverlaySketchDocument: document/edit wire types, strict decoding and canonical JSON.
// - OverlaySketchModel: transactional edits, reveal state and bounded undo.
// - OverlaySketchGeometry: canvas mapping, reveal timing and stroke outlines.
// - OverlaySketchLayerSurface: AppKit/Core Animation rendering and layer-backed factory.
// Swift module-wide declarations keep existing public and test-imported names unchanged.

// MARK: - Surface + runtime

/// Renders sketch state. `OverlaySketchLayerSurface` is the CALayer implementation; tests inject fakes.
@MainActor
public protocol OverlaySketchSurface: AnyObject {
    /// Reconciles the surface to `marks` (rebuilding changed marks) and shows exactly the revealed parts.
    func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>)
    /// Shows `markIDs` (in order), animating the stroke/fade-in when `animated`. Returns seconds animated.
    func reveal(markIDs: [String], animated: Bool) -> TimeInterval
    /// Plays the reverse of `reveal` for `markIDs` (last mark first, each stroke un-drawing back to
    /// its start) and detaches them so the next `sync` does not resurrect them. Returns seconds animated.
    /// Called BEFORE the `sync` that reflects the erase; marks that are not visible are dropped instantly.
    func erase(markIDs: [String], animated: Bool) -> TimeInterval
    func removeAll()
}

extension OverlaySketchSurface {
    /// Surfaces without an erase animation just let the following `sync` drop the marks.
    public func erase(markIDs: [String], animated: Bool) -> TimeInterval { 0 }
}

/// Native 2D sketch engine: validated `marks_v1` data in, native CALayers out, live transactional edits.
///
/// Typical flow (adapter side): `load(marksV1:)` or `load(scriptOutput:)` -> `partIDs` is the
/// `overlay.sketch` result; pace with `revealNext()` (stroke boundaries), `pause()` / `resume()`;
/// `apply(_:)` for `overlay.edit`; `clear()` for `overlay.clear` / Escape.
@MainActor
public final class OverlaySketchRuntime {
    public let surface: (any OverlaySketchSurface)?
    public private(set) var isPaused: Bool = false
    private var model = OverlaySketchModel()

    public init(surface: (any OverlaySketchSurface)? = nil) {
        self.surface = surface
    }

    // MARK: State

    public var document: OverlaySketchDocument { model.document }
    public var marks: [OverlaySketchMark] { model.document.marks }
    public var partIDs: [String] { model.document.partIDs }
    public var partCount: Int { partIDs.count }
    public var markCount: Int { model.document.marks.count }
    public var revealedPartIDs: [String] { partIDs.filter { model.revealedParts.contains($0) } }
    public var isFullyRevealed: Bool { model.isFullyRevealed }
    public var undoDepth: Int { model.undoDepth }

    // MARK: Decoding

    /// Same validator for `marks_v1` sources and helper output.
    public static func decodeScriptOutput(_ data: Data) throws -> OverlaySketchDocument {
        try OverlaySketchDocument.decodeScriptOutput(data)
    }

    public static func decodeScriptOutput(_ text: String) throws -> OverlaySketchDocument {
        try OverlaySketchDocument.decodeScriptOutput(text)
    }

    // MARK: Load / clear

    /// Replaces the sketch from a `marks_v1` source. Nothing changes if validation throws.
    @discardableResult
    public func load(marksV1 source: String) throws -> [String] {
        load(document: try OverlaySketchDocument.decode(source: source))
    }

    /// Replaces the sketch from raw helper output (`__overlayRun` result). Nothing changes on throw.
    @discardableResult
    public func load(scriptOutput data: Data) throws -> [String] {
        load(document: try OverlaySketchDocument.decodeScriptOutput(data))
    }

    @discardableResult
    public func load(document: OverlaySketchDocument) -> [String] {
        model.replace(with: document)
        isPaused = false
        surface?.sync(marks: model.document.marks, revealedPartIDs: [])
        return model.document.partIDs
    }

    /// Removes every layer and resets ids, undo history and the paused flag (`overlay.clear`).
    public func clear() {
        model.reset()
        isPaused = false
        surface?.removeAll()
    }

    /// Re-syncs the surface (e.g. after the canvas was resized or Reduce Motion changed).
    public func refresh() {
        surface?.sync(marks: model.document.marks, revealedPartIDs: model.revealedParts)
    }

    // MARK: Reveal / pause

    /// Reveals the next unrevealed part at a stroke boundary. Nil when paused or fully revealed.
    @discardableResult
    public func revealNext() -> OverlaySketchReveal? {
        guard !isPaused, let part = model.firstUnrevealedPart else { return nil }
        return reveal(part: part)
    }

    /// Reveals every unrevealed part up to and including `partID`. Empty while paused.
    @discardableResult
    public func reveal(throughPart partID: String) throws -> [OverlaySketchReveal] {
        let ids = model.document.partIDs
        guard let target = ids.firstIndex(of: partID) else {
            throw OverlayError.notFound("no part \(partID)")
        }
        guard !isPaused else { return [] }
        return ids[...target].filter { !model.revealedParts.contains($0) }.map { reveal(part: $0) }
    }

    /// Reveals exactly the listed parts that are still hidden (document order), leaving every other
    /// hidden part hidden. Empty while paused. This is what per-part speech pacing drives.
    @discardableResult
    public func reveal(parts partIDs: [String]) -> [OverlaySketchReveal] {
        guard !isPaused else { return [] }
        let wanted = Set(partIDs)
        return model.document.partIDs
            .filter { wanted.contains($0) && !model.revealedParts.contains($0) }
            .map { reveal(part: $0) }
    }

    /// Parts that exist but are not revealed yet, document order.
    public var unrevealedPartIDs: [String] { partIDs.filter { !model.revealedParts.contains($0) } }

    /// Reveals everything that is still hidden. Empty while paused.
    @discardableResult
    public func revealAll() -> [OverlaySketchReveal] {
        guard !isPaused else { return [] }
        return model.document.partIDs.filter { !model.revealedParts.contains($0) }.map { reveal(part: $0) }
    }

    private func reveal(part: String) -> OverlaySketchReveal {
        let ids = model.document.markIDs(inPart: part)
        model.markRevealed(part)
        let duration = surface?.reveal(markIDs: ids, animated: true) ?? 0
        return OverlaySketchReveal(partID: part, markIDs: ids, duration: duration)
    }

    /// Holds drawing at the current stroke boundary; already-drawn marks stay. In-flight strokes finish.
    public func pause() { isPaused = true }

    public func resume() { isPaused = false }

    // MARK: Edits

    /// Applies one `overlay.edit` transactionally: on throw nothing (state, undo stack, layers) changed.
    /// A successful edit resumes a paused sketch. New parts from `add` / `highlight` start hidden —
    /// call `revealNext()` / `revealAll()`; `redraw` hides the target part again so it replays.
    /// `erase` of a visible part plays the reverse draw (`OverlaySketchEditResult.eraseDuration`).
    @discardableResult
    public func apply(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        let erasedMarkIDs: [String] = {
            guard edit.op == .erase, let part = edit.targetPart, model.revealedParts.contains(part) else { return [] }
            return model.document.markIDs(inPart: part)
        }()
        var result = try model.apply(edit)
        isPaused = false
        if !erasedMarkIDs.isEmpty {
            result.eraseDuration = surface?.erase(markIDs: erasedMarkIDs, animated: true) ?? 0
        }
        surface?.sync(marks: model.document.marks, revealedPartIDs: model.revealedParts)
        return result
    }

    @discardableResult
    public func undo() throws -> OverlaySketchEditResult {
        try apply(OverlaySketchEdit(op: .undo))
    }
}

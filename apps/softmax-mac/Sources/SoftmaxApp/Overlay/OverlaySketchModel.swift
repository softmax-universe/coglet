import Foundation

// MARK: - Pure model (document + reveal state + bounded undo). Atomic by value semantics.

struct OverlaySketchModel: Equatable, Sendable {
    struct Snapshot: Equatable, Sendable {
        var document: OverlaySketchDocument
        var revealed: Set<String>
    }

    private(set) var document: OverlaySketchDocument = .empty
    private(set) var revealedParts: Set<String> = []
    private(set) var undoStack: [Snapshot] = []

    var undoDepth: Int { undoStack.count }

    mutating func replace(with newDocument: OverlaySketchDocument) {
        document = newDocument
        revealedParts = []
        undoStack = []
    }

    mutating func reset() {
        replace(with: .empty)
    }

    var firstUnrevealedPart: String? {
        document.partIDs.first { !revealedParts.contains($0) }
    }

    var isFullyRevealed: Bool { firstUnrevealedPart == nil }

    mutating func markRevealed(_ partID: String) {
        if document.partIDs.contains(partID) { revealedParts.insert(partID) }
    }

    /// Applies one edit all-or-nothing: on any throw `self` is unchanged.
    mutating func apply(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        var next = self
        let result = try next.applyUnchecked(edit)
        self = next
        return result
    }

    // MARK: Internals

    private struct Params {
        private var values: [String: OverlaySketchParamValue] = [:]

        init(_ params: [OverlaySketchParam], allowed: Set<String>) throws {
            guard params.count <= OverlaySketchLimits.maxEditParams else {
                throw OverlayError.invalidArgument("params has more than \(OverlaySketchLimits.maxEditParams) entries")
            }
            for param in params {
                guard allowed.contains(param.name) else {
                    throw OverlayError.invalidArgument("unknown param \"\(param.name)\" for this op")
                }
                guard values[param.name] == nil else {
                    throw OverlayError.invalidArgument("duplicate param \"\(param.name)\"")
                }
                values[param.name] = param.value
            }
        }

        func int(_ name: String, in range: ClosedRange<Int>) throws -> Int? {
            guard let value = values[name] else { return nil }
            guard case .int(let n) = value, range.contains(n) else {
                throw OverlayError.invalidArgument("param \"\(name)\" must be an integer \(range.lowerBound)...\(range.upperBound)")
            }
            return n
        }

        func tone(_ name: String) throws -> OverlayToneToken? {
            guard let value = values[name] else { return nil }
            guard case .string(let s) = value, let tone = OverlayToneToken(rawValue: s) else {
                throw OverlayError.invalidArgument("param \"\(name)\" must be a closed overlay tone")
            }
            return tone
        }
    }

    private mutating func applyUnchecked(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        let beforeParts = document.partIDs
        let before = Snapshot(document: document, revealed: revealedParts)

        if edit.op == .undo {
            _ = try Params(edit.params, allowed: [])
            guard edit.targetPart == nil, edit.marks == nil else {
                throw OverlayError.invalidArgument("undo takes no target or marks")
            }
            guard let snapshot = undoStack.popLast() else {
                throw OverlayError.notFound("nothing to undo")
            }
            document = snapshot.document
            revealedParts = snapshot.revealed
            return result(beforeParts: beforeParts)
        }

        if edit.marks != nil && edit.op != .add && edit.op != .redraw {
            throw OverlayError.invalidArgument("\(edit.op.rawValue) takes no marks")
        }
        let targetPart = try resolveTarget(edit.targetPart)

        switch edit.op {
        case .recolor:
            let params = try Params(edit.params, allowed: ["tone"])
            guard let tone = try params.tone("tone") else {
                throw OverlayError.invalidArgument("recolor needs a \"tone\" param")
            }
            try mutateTargets(part: targetPart) { $0.tone = tone }

        case .move:
            let params = try Params(edit.params, allowed: ["dx", "dy"])
            let dx = try params.int("dx", in: -10_000...10_000)
            let dy = try params.int("dy", in: -10_000...10_000)
            guard dx != nil || dy != nil else {
                throw OverlayError.invalidArgument("move needs \"dx\" and/or \"dy\"")
            }
            guard let extent = unionExtent(part: targetPart) else {
                throw OverlayError.notFound("nothing to move")
            }
            let canvas = OverlaySketchLimits.canvas
            // Clamp the delta so the moved marks stay on the canvas (shape is preserved).
            let moveX = max(-extent.minX, min(canvas - extent.maxX, dx ?? 0))
            let moveY = max(-extent.minY, min(canvas - extent.maxY, dy ?? 0))
            translate(part: targetPart, dx: moveX, dy: moveY)

        case .scale:
            let params = try Params(edit.params, allowed: ["factor_milli"])
            guard let factor = try params.int("factor_milli", in: 100...10_000) else {
                throw OverlayError.invalidArgument("scale needs a \"factor_milli\" param (1000 = 1x)")
            }
            try scale(part: targetPart, factor: factor)

        case .erase:
            _ = try Params(edit.params, allowed: [])
            guard let part = targetPart else {
                throw OverlayError.invalidArgument("erase needs a target_part")
            }
            document.marks.removeAll { $0.partID == part }
            revealedParts.remove(part)

        case .reverse:
            _ = try Params(edit.params, allowed: [])
            var changed = false
            for index in document.marks.indices where targetPart == nil || document.marks[index].partID == targetPart {
                if let reversed = document.marks[index].reversedDirection() {
                    document.marks[index] = reversed
                    changed = true
                }
            }
            guard changed else {
                throw OverlayError.invalidArgument("reverse found no stroke, line, arrow or polygon in the target")
            }

        case .redraw:
            _ = try Params(edit.params, allowed: [])
            if let replacement = edit.marks {
                guard let part = targetPart else {
                    throw OverlayError.invalidArgument("redraw with marks needs a target_part")
                }
                try replaceMarks(ofPart: part, with: replacement)
                revealedParts.remove(part)
            } else if let part = targetPart {
                revealedParts.remove(part)   // replay the reveal of one part
            } else {
                revealedParts = []           // replay the whole sketch
            }

        case .add:
            _ = try Params(edit.params, allowed: [])
            guard targetPart == nil else {
                throw OverlayError.invalidArgument("add takes no target_part")
            }
            guard let addition = edit.marks, !addition.marks.isEmpty else {
                throw OverlayError.invalidArgument("add needs marks")
            }
            try appendMarks(addition)

        case .highlight:
            let params = try Params(edit.params, allowed: ["tone", "padding"])
            guard let part = targetPart else {
                throw OverlayError.invalidArgument("highlight needs a target_part")
            }
            let tone = try params.tone("tone") ?? .amber
            let padding = try params.int("padding", in: 0...2_000) ?? 200
            try insertHighlight(behind: part, tone: tone, padding: padding)

        case .undo:
            break // handled above
        }

        try validateInvariants()
        undoStack.append(before)
        if undoStack.count > OverlaySketchLimits.maxUndoDepth {
            undoStack.removeFirst(undoStack.count - OverlaySketchLimits.maxUndoDepth)
        }
        return result(beforeParts: beforeParts)
    }

    private func result(beforeParts: [String]) -> OverlaySketchEditResult {
        let afterParts = document.partIDs
        let beforeSet = Set(beforeParts)
        let afterSet = Set(afterParts)
        return OverlaySketchEditResult(
            partIDs: afterParts,
            addedPartIDs: afterParts.filter { !beforeSet.contains($0) },
            removedPartIDs: beforeParts.filter { !afterSet.contains($0) },
            undoDepth: undoStack.count
        )
    }

    private func resolveTarget(_ target: String?) throws -> String? {
        guard let target else { return nil }
        guard OverlaySketchMark.isValidID(target, prefix: "p") else {
            throw OverlayError.invalidArgument("target_part must look like \"p1\"")
        }
        guard document.marks.contains(where: { $0.partID == target }) else {
            throw OverlayError.notFound("no part \(target)")
        }
        return target
    }

    private func isTargeted(_ mark: OverlaySketchMark, _ part: String?) -> Bool {
        part == nil || mark.partID == part
    }

    private mutating func mutateTargets(part: String?, _ body: (inout OverlaySketchMark) -> Void) throws {
        var any = false
        for index in document.marks.indices where isTargeted(document.marks[index], part) {
            body(&document.marks[index])
            any = true
        }
        guard any else { throw OverlayError.notFound("nothing to edit") }
    }

    private func unionExtent(part: String?) -> OverlaySketchExtent? {
        var result: OverlaySketchExtent?
        for mark in document.marks where isTargeted(mark, part) {
            result = result.map { $0.union(mark.extent) } ?? mark.extent
        }
        return result
    }

    private mutating func translate(part: String?, dx: Int, dy: Int) {
        for index in document.marks.indices where isTargeted(document.marks[index], part) {
            document.marks[index] = document.marks[index].transformed(
                point: { OverlaySketchPoint($0.x + dx, $0.y + dy) },
                box: { OverlaySketchBox(x: $0.x + dx, y: $0.y + dy, w: $0.w, h: $0.h) },
                length: { $0 }
            )
        }
    }

    /// Half away from zero integer division (`divisor > 0`).
    private static func roundedDivide(_ numerator: Int, _ divisor: Int) -> Int {
        let quotient = numerator / divisor
        let remainder = numerator % divisor
        if abs(remainder) * 2 >= divisor { return quotient + (numerator < 0 ? -1 : 1) }
        return quotient
    }

    private mutating func scale(part: String?, factor: Int) throws {
        guard let extent = unionExtent(part: part) else { throw OverlayError.notFound("nothing to scale") }
        let cx = (extent.minX + extent.maxX) / 2
        let cy = (extent.minY + extent.maxY) / 2
        func scaled(_ value: Int, about center: Int) -> Int {
            center + OverlaySketchModel.roundedDivide((value - center) * factor, 1_000)
        }
        let scaledMarks: [(Int, OverlaySketchMark)] = document.marks.indices.compactMap { index in
            guard isTargeted(document.marks[index], part) else { return nil }
            let mark = document.marks[index].transformed(
                point: { OverlaySketchPoint(scaled($0.x, about: cx), scaled($0.y, about: cy)) },
                box: {
                    OverlaySketchBox(
                        x: scaled($0.x, about: cx),
                        y: scaled($0.y, about: cy),
                        w: max(1, OverlaySketchModel.roundedDivide($0.w * factor, 1_000)),
                        h: max(1, OverlaySketchModel.roundedDivide($0.h * factor, 1_000))
                    )
                },
                length: { OverlaySketchModel.roundedDivide($0 * factor, 1_000) }
            )
            return (index, mark)
        }
        var scaledExtent: OverlaySketchExtent?
        for (_, mark) in scaledMarks {
            scaledExtent = scaledExtent.map { $0.union(mark.extent) } ?? mark.extent
        }
        guard let newExtent = scaledExtent else { throw OverlayError.notFound("nothing to scale") }
        let canvas = OverlaySketchLimits.canvas
        guard newExtent.width <= canvas, newExtent.height <= canvas else {
            throw OverlayError.invalidArgument("scale would exceed the canvas")
        }
        // Keep the scaled marks on the canvas by sliding them back in.
        let shiftX = newExtent.minX < 0 ? -newExtent.minX : (newExtent.maxX > canvas ? canvas - newExtent.maxX : 0)
        let shiftY = newExtent.minY < 0 ? -newExtent.minY : (newExtent.maxY > canvas ? canvas - newExtent.maxY : 0)
        for (index, mark) in scaledMarks {
            document.marks[index] = mark.transformed(
                point: { OverlaySketchPoint($0.x + shiftX, $0.y + shiftY) },
                box: { OverlaySketchBox(x: $0.x + shiftX, y: $0.y + shiftY, w: $0.w, h: $0.h) },
                length: { $0 }
            )
        }
    }

    private mutating func allocateMarkID() throws -> String {
        guard document.nextMarkIndex < OverlaySketchLimits.maxIDCounter else {
            throw OverlayError.resourceExhausted("sketch mark id space exhausted")
        }
        defer { document.nextMarkIndex += 1 }
        return "m\(document.nextMarkIndex)"
    }

    private mutating func allocatePartID() throws -> String {
        guard document.nextPartIndex < OverlaySketchLimits.maxIDCounter else {
            throw OverlayError.resourceExhausted("sketch part id space exhausted")
        }
        defer { document.nextPartIndex += 1 }
        return "p\(document.nextPartIndex)"
    }

    /// Re-ids helper/marks_v1 marks with this document's counters; `forcedPart` puts all in one part.
    private mutating func reIDed(_ addition: OverlaySketchDocument, forcedPart: String?) throws -> [OverlaySketchMark] {
        var partMap: [String: String] = [:]
        var out: [OverlaySketchMark] = []
        for mark in addition.marks {
            var copy = mark
            copy.id = try allocateMarkID()
            if let forcedPart {
                copy.partID = forcedPart
            } else if let mapped = partMap[mark.partID] {
                copy.partID = mapped
            } else {
                let fresh = try allocatePartID()
                partMap[mark.partID] = fresh
                copy.partID = fresh
            }
            out.append(copy)
        }
        return out
    }

    private mutating func appendMarks(_ addition: OverlaySketchDocument) throws {
        document.marks.append(contentsOf: try reIDed(addition, forcedPart: nil))
    }

    private mutating func replaceMarks(ofPart part: String, with replacement: OverlaySketchDocument) throws {
        guard !replacement.marks.isEmpty else {
            throw OverlayError.invalidArgument("redraw marks must not be empty")
        }
        guard let firstIndex = document.marks.firstIndex(where: { $0.partID == part }) else {
            throw OverlayError.notFound("no part \(part)")
        }
        let fresh = try reIDed(replacement, forcedPart: part)
        document.marks.removeAll { $0.partID == part }
        document.marks.insert(contentsOf: fresh, at: min(firstIndex, document.marks.count))
    }

    private mutating func insertHighlight(behind part: String, tone: OverlayToneToken, padding: Int) throws {
        guard let extent = unionExtent(part: part),
              let firstIndex = document.marks.firstIndex(where: { $0.partID == part }) else {
            throw OverlayError.notFound("no part \(part)")
        }
        let canvas = OverlaySketchLimits.canvas
        var x0 = max(0, extent.minX - padding)
        var y0 = max(0, extent.minY - padding)
        var x1 = min(canvas, extent.maxX + padding)
        var y1 = min(canvas, extent.maxY + padding)
        // A flat target (zero width/height, no padding) still gets a 1-milli-thick wash.
        if x1 <= x0 { x1 = min(canvas, x0 + 1); x0 = x1 - 1 }
        if y1 <= y0 { y1 = min(canvas, y0 + 1); y0 = y1 - 1 }
        let box = OverlaySketchBox(x: x0, y: y0, w: max(1, x1 - x0), h: max(1, y1 - y0))
        let mark = OverlaySketchMark(
            id: try allocateMarkID(),
            partID: try allocatePartID(),
            tone: tone,
            content: .wash(shape: .rect, box: box, alpha: 28)
        )
        document.marks.insert(mark, at: firstIndex)   // behind the target part
    }

    private func validateInvariants() throws {
        guard document.marks.count <= OverlaySketchLimits.maxMarks else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxMarks) marks")
        }
        guard document.partIDs.count <= OverlaySketchLimits.maxParts else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxParts) parts")
        }
        guard document.totalPointCount <= OverlaySketchLimits.maxTotalPoints else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxTotalPoints) points")
        }
        var seenMarkIDs = Set<String>()
        for mark in document.marks {
            guard seenMarkIDs.insert(mark.id).inserted else {
                throw OverlayError.invalidArgument("duplicate mark id \(mark.id)")
            }
            try mark.validate()
        }
    }
}


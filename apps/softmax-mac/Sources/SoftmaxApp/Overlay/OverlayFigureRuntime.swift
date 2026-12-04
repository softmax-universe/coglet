import Foundation
import simd

/// Closed figure part as admitted on the wire (`part_id` is caller-supplied, never rewritten).
public struct OverlayFigureSpec: Equatable, Sendable {
    public var partID: String
    public var kind: String
    public var params: [OverlaySketchParam]

    public init(partID: String, kind: String, params: [OverlaySketchParam] = []) {
        self.partID = partID
        self.kind = kind
        self.params = params
    }
}

/// Live 3D part: original helper geometry plus in-place appearance/transform.
public struct OverlayFigurePartState: Equatable, Sendable {
    public var spec: OverlayFigureSpec
    public var geometry: OverlayThreePart
    public var tone: OverlayToneToken
    public var highlighted: Bool
    public var visible: Bool
    public var dx: Int
    public var dy: Int
    public var dz: Int
    public var scaleMilli: Int

    public var partID: String { spec.partID }

    public init(
        spec: OverlayFigureSpec,
        geometry: OverlayThreePart,
        tone: OverlayToneToken = .mint,
        highlighted: Bool = false,
        visible: Bool = true,
        dx: Int = 0,
        dy: Int = 0,
        dz: Int = 0,
        scaleMilli: Int = 1_000
    ) {
        self.spec = spec
        self.geometry = geometry
        self.tone = tone
        self.highlighted = highlighted
        self.visible = visible
        self.dx = dx
        self.dy = dy
        self.dz = dz
        self.scaleMilli = scaleMilli
    }

    public var translation: SIMD3<Float> {
        SIMD3(Float(dx) / 10_000, Float(dy) / 10_000, Float(dz) / 10_000)
    }

    public var scale: Float { Float(scaleMilli) / 1_000 }
}

public struct OverlayFigureEdit: Equatable, Sendable {
    public var op: OverlaySketchEditOp
    public var targetPart: String?
    public var params: [OverlaySketchParam]
    /// Helper-built part(s) for `add` / geometry `redraw`. Nil for native-only ops.
    public var added: [OverlayFigurePartState]

    public init(
        op: OverlaySketchEditOp,
        targetPart: String? = nil,
        params: [OverlaySketchParam] = [],
        added: [OverlayFigurePartState] = []
    ) {
        self.op = op
        self.targetPart = targetPart
        self.params = params
        self.added = added
    }
}

/// Pure transactional figure document. GPU / helper are applied by the runtime after success.
struct OverlayFigureModel: Equatable, Sendable {
    private(set) var parts: [OverlayFigurePartState] = []
    private(set) var undoStack: [[OverlayFigurePartState]] = []

    var undoDepth: Int { undoStack.count }
    var partIDs: [String] { parts.filter(\.visible).map(\.partID) }
    var visibleCount: Int { parts.filter(\.visible).count }

    mutating func replace(with newParts: [OverlayFigurePartState]) throws {
        try OverlayThreeKernel.validate(OverlayThreeScene(parts: newParts.filter(\.visible).map(\.geometry)))
        var ids = Set<String>()
        for part in newParts {
            guard ids.insert(part.partID).inserted else {
                throw OverlayError.invalidArgument("duplicate figure part_id")
            }
        }
        parts = newParts
        undoStack = []
    }

    mutating func apply(_ edit: OverlayFigureEdit) throws -> OverlaySketchEditResult {
        var next = self
        let result = try next.applyUnchecked(edit)
        self = next
        return result
    }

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

    private mutating func applyUnchecked(_ edit: OverlayFigureEdit) throws -> OverlaySketchEditResult {
        let beforeParts = partIDs
        let before = parts
        if edit.op == .reverse {
            throw OverlayError.invalidArgument("reverse is not a figure edit")
        }
        if edit.op == .undo {
            _ = try Params(edit.params, allowed: [])
            guard edit.targetPart == nil, edit.added.isEmpty else {
                throw OverlayError.invalidArgument("undo takes no target or geometry")
            }
            guard let snapshot = undoStack.popLast() else {
                throw OverlayError.notFound("nothing to undo")
            }
            parts = snapshot
            return result(beforeParts: beforeParts)
        }
        if !edit.added.isEmpty && edit.op != .add && edit.op != .redraw {
            throw OverlayError.invalidArgument("\(edit.op.rawValue) takes no geometry")
        }
        switch edit.op {
        case .recolor:
            let params = try Params(edit.params, allowed: ["tone"])
            guard let tone = try params.tone("tone") else {
                throw OverlayError.invalidArgument("recolor needs a \"tone\" param")
            }
            try mutate(target: edit.targetPart) { $0.tone = tone }
        case .move:
            let params = try Params(edit.params, allowed: ["dx", "dy", "dz"])
            let dx = try params.int("dx", in: -10_000...10_000)
            let dy = try params.int("dy", in: -10_000...10_000)
            let dz = try params.int("dz", in: -10_000...10_000)
            guard dx != nil || dy != nil || dz != nil else {
                throw OverlayError.invalidArgument("move needs \"dx\", \"dy\", and/or \"dz\"")
            }
            try mutate(target: edit.targetPart) {
                $0.dx = Self.clamp($0.dx + (dx ?? 0))
                $0.dy = Self.clamp($0.dy + (dy ?? 0))
                $0.dz = Self.clamp($0.dz + (dz ?? 0))
            }
        case .scale:
            let params = try Params(edit.params, allowed: ["factor_milli"])
            guard let factor = try params.int("factor_milli", in: 100...10_000) else {
                throw OverlayError.invalidArgument("scale needs \"factor_milli\"")
            }
            try mutate(target: edit.targetPart) {
                let next = Int((Double($0.scaleMilli) * Double(factor) / 1_000.0).rounded())
                guard (100...10_000).contains(next) else {
                    throw OverlayError.invalidArgument("scale would leave the part bounds")
                }
                $0.scaleMilli = next
            }
        case .erase:
            _ = try Params(edit.params, allowed: [])
            guard let target = edit.targetPart else {
                throw OverlayError.invalidArgument("erase needs a target_part")
            }
            guard let index = parts.firstIndex(where: { $0.partID == target && $0.visible }) else {
                throw OverlayError.notFound("figure part not found")
            }
            parts.remove(at: index) // undo retains the bounded previous snapshot, not hidden live geometry
        case .highlight:
            let params = try Params(edit.params, allowed: ["tone"])
            guard let target = edit.targetPart else {
                throw OverlayError.invalidArgument("highlight needs a target_part")
            }
            if let tone = try params.tone("tone") {
                try mutate(target: target) { $0.tone = tone; $0.highlighted = true }
            } else {
                try mutate(target: target) { $0.highlighted = true }
            }
        case .add:
            _ = try Params(edit.params, allowed: [])
            guard edit.targetPart == nil else {
                throw OverlayError.invalidArgument("add takes no target_part")
            }
            guard !edit.added.isEmpty else {
                throw OverlayError.invalidArgument("add needs geometry")
            }
            let existing = Set(parts.filter(\.visible).map(\.partID))
            for part in edit.added {
                guard !existing.contains(part.partID), !parts.contains(where: { $0.partID == part.partID && $0.visible }) else {
                    throw OverlayError.invalidArgument("add would reuse a live part_id")
                }
                if let hidden = parts.firstIndex(where: { $0.partID == part.partID && !$0.visible }) {
                    parts[hidden] = part
                } else {
                    parts.append(part)
                }
            }
            if visibleCount > OverlayThreeKernel.maximumParts {
                throw OverlayError.resourceExhausted("32 parts per scene")
            }
            try OverlayThreeKernel.validate(OverlayThreeScene(parts: parts.filter(\.visible).map(\.geometry)))
        case .redraw:
            _ = try Params(edit.params, allowed: [])
            if edit.added.isEmpty {
                try mutate(target: edit.targetPart) {
                    $0.dx = 0; $0.dy = 0; $0.dz = 0
                    $0.scaleMilli = 1_000
                    $0.highlighted = false
                }
            } else {
                guard let target = edit.targetPart, edit.added.count == 1 else {
                    throw OverlayError.invalidArgument("redraw of geometry needs one target_part")
                }
                guard let index = parts.firstIndex(where: { $0.partID == target && $0.visible }) else {
                    throw OverlayError.notFound("figure part not found")
                }
                var replacement = edit.added[0]
                replacement.spec.partID = target
                replacement.geometry = OverlayThreePart(
                    part_id: target,
                    primitive: replacement.geometry.primitive,
                    vertex_count: replacement.geometry.vertex_count,
                    index_count: replacement.geometry.index_count,
                    positions: replacement.geometry.positions,
                    normals: replacement.geometry.normals,
                    uvs: replacement.geometry.uvs,
                    indices: replacement.geometry.indices,
                    label: replacement.geometry.label
                )
                parts[index] = replacement
                try OverlayThreeKernel.validate(OverlayThreeScene(parts: parts.filter(\.visible).map(\.geometry)))
            }
        case .undo, .reverse:
            break
        }
        undoStack.append(before)
        if undoStack.count > OverlaySketchLimits.maxUndoDepth {
            undoStack.removeFirst(undoStack.count - OverlaySketchLimits.maxUndoDepth)
        }
        return result(beforeParts: beforeParts)
    }

    private mutating func mutate(target: String?, _ body: (inout OverlayFigurePartState) throws -> Void) throws {
        let ids: [String]
        if let target {
            guard parts.contains(where: { $0.partID == target && $0.visible }) else {
                throw OverlayError.notFound("figure part not found")
            }
            ids = [target]
        } else {
            ids = parts.filter(\.visible).map(\.partID)
            guard !ids.isEmpty else { throw OverlayError.notFound("nothing to edit") }
        }
        for id in ids {
            guard let index = parts.firstIndex(where: { $0.partID == id }) else { continue }
            try body(&parts[index])
        }
    }

    private static func clamp(_ value: Int) -> Int { min(10_000, max(-10_000, value)) }

    private func result(beforeParts: [String]) -> OverlaySketchEditResult {
        let after = partIDs
        let beforeSet = Set(beforeParts)
        let afterSet = Set(after)
        return OverlaySketchEditResult(
            partIDs: after,
            addedPartIDs: after.filter { !beforeSet.contains($0) },
            removedPartIDs: beforeParts.filter { !afterSet.contains($0) },
            undoDepth: undoStack.count
        )
    }
}

/// Owns the transactional figure document and pushes appearance into a reused Metal stage.
@MainActor
public final class OverlayFigureRuntime {
    private var model = OverlayFigureModel()
    public private(set) var stage: OverlayMetalStageView?

    public var partIDs: [String] { model.partIDs }
    public var undoDepth: Int { model.undoDepth }
    public var parts: [OverlayFigurePartState] { model.parts }

    public init() {}

    @discardableResult
    public func load(scene: OverlayThreeScene, specs: [OverlayFigureSpec]) throws -> [String] {
        guard scene.parts.count == specs.count else {
            throw OverlayError.invalidArgument("figure specs must match geometry parts")
        }
        let states: [OverlayFigurePartState] = try zip(specs, scene.parts).map { spec, geometry in
            guard spec.partID == geometry.part_id else {
                throw OverlayError.invalidArgument("figure spec/geometry part_id mismatch")
            }
            return OverlayFigurePartState(spec: spec, geometry: geometry)
        }
        try model.replace(with: states)
        return model.partIDs
    }

    public func attach(_ stage: OverlayMetalStageView) throws {
        try stage.apply(model.parts)
        self.stage = stage
    }

    public func apply(_ edit: OverlayFigureEdit) throws -> OverlaySketchEditResult {
        var candidate = model
        let result = try candidate.apply(edit)
        try stage?.apply(candidate.parts)
        model = candidate
        return result
    }

    public func clear() {
        model = OverlayFigureModel()
        stage = nil
    }
}

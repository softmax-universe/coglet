import AppKit
import Foundation

public enum OverlayOperationResult: Sendable {
    case state(OverlayStateSnapshot)
    case parts(id: String, partIDs: [String])
    case succeeded
}

/// Closed, float-free decoder shared by both procedural entry points.
private enum ProceduralWire {
    static func map(_ value: OverlayWireValue, keys: Set<String>) throws -> [String: OverlayWireValue] {
        guard case .map(let values) = value, Set(values.keys).isSubset(of: keys) else {
            throw OverlayError.invalidArgument("unknown field or non-map overlay payload")
        }
        return values
    }
    static func string(_ v: OverlayWireValue?) throws -> String {
        guard case .string(let text)? = v else { throw OverlayError.invalidArgument("expected string") }
        return text
    }
    static func uint(_ v: OverlayWireValue?) throws -> UInt64 {
        switch v {
        case .uint(let n)?: return n
        case .int(let n)? where n >= 0: return UInt64(n)
        default: throw OverlayError.invalidArgument("expected unsigned integer, floats forbidden")
        }
    }
    static func bool(_ v: OverlayWireValue?) throws -> Bool {
        guard case .bool(let b)? = v else { throw OverlayError.invalidArgument("expected bool") }
        return b
    }
    static func params(_ v: OverlayWireValue, limit: Int) throws -> [[String: Any]] {
        guard case .array(let values) = v, values.count <= limit else {
            throw OverlayError.invalidArgument("bounded typed params required")
        }
        var names = Set<String>()
        return try values.map { value in
            let dict = try map(value, keys: ["name", "value"])
            let name = try string(dict["name"])
            guard (1...32).contains(name.utf8.count), names.insert(name).inserted, let value = dict["value"] else {
                throw OverlayError.invalidArgument("invalid or duplicate parameter name")
            }
            let native: Any
            switch value {
            case .null: native = NSNull()
            case .bool(let b): native = b
            case .string(let s) where s.utf8.count <= 256: native = s
            case .int(let i) where i >= -2_147_483_648 && i <= 2_147_483_647: native = i
            case .uint(let i) where i <= 2_147_483_647: native = i
            default: throw OverlayError.invalidArgument("invalid typed parameter value")
            }
            return ["name": name, "value": native]
        }
    }
    static func figure(_ value: OverlayWireValue) throws -> (json: String, specs: [OverlayFigureSpec]) {
        guard case .array(let parts) = value, !parts.isEmpty else { throw OverlayError.invalidArgument("parts required") }
        guard parts.count <= 32 else { throw OverlayError.resourceExhausted("32 parts per scene") }
        let kinds: Set<String> = ["box", "sphere", "cylinder", "cone", "torus", "extrude", "lathe", "tube", "grid", "axes", "label"]
        var ids = Set<String>()
        var specs: [OverlayFigureSpec] = []
        let result: [[String: Any]] = try parts.map {
            let p = try map($0, keys: ["part_id", "kind", "params"])
            let id = try string(p["part_id"]), kind = try string(p["kind"])
            try OverlayValidation.validateID(id, field: "part_id")
            guard kinds.contains(kind), ids.insert(id).inserted, let params = p["params"] else {
                throw OverlayError.invalidArgument("invalid geometry part")
            }
            let native = try self.params(params, limit: 32)
            specs.append(OverlayFigureSpec(partID: id, kind: kind, params: try OverlaySketchParam.parse(wire: params, limit: 32)))
            return ["part_id": id, "kind": kind, "params": native]
        }
        let json = String(decoding: try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys]), as: UTF8.self)
        return (json, specs)
    }
}

extension OverlayAdapter {
    /// Single async entry a runtime router calls for EVERY `overlay.*` operation. Script/figure builds
    /// suspend (the main actor stays free for instant Escape); everything else forwards to
    /// `handleWireOperation` with the caller's pending-action hooks. No result may install after a
    /// clear, ownership release or replacement invalidates its ticket.
    public func performOverlayOperation(
        _ operation: String,
        payload: OverlayWireValue,
        owner: String,
        actionID: String? = nil,
        completion: (@MainActor (OverlayActionOutcome) -> Void)? = nil
    ) async throws -> OverlayOperationResult {
        if operation == "overlay.edit" { return try await editOverlay(payload, owner: owner) }
        guard operation == "overlay.sketch" || operation == "overlay.figure" else {
            if let state = try handleWireOperation(operation, payload: payload, owner: owner,
                                                   actionID: actionID, completion: completion) { return .state(state) }
            return .succeeded
        }
        let isFigure = operation == "overlay.figure"
        let allowed: Set<String> = isFigure
            ? ["id", "display_id", "bounds_milli", "title", "parts", "interactive", "pace_stream", "say_index"]
            : ["id", "display_id", "bounds_milli", "format", "source", "pace_stream", "say_index", "sound_cues"]
        let values = try ProceduralWire.map(payload, keys: allowed)
        let id = try ProceduralWire.string(values["id"])
        try OverlayValidation.validateID(id, field: "id")
        let displayID = try ProceduralWire.uint(values["display_id"])
        guard let boundsValue = values["bounds_milli"] else { throw OverlayError.invalidArgument("bounds_milli required") }
        let bounds = try OverlayValidation.decodeRectMilli(boundsValue)
        let stream = try values["pace_stream"].map { try ProceduralWire.string($0) }
        if let stream { try OverlayValidation.validateStreamID(stream) }
        let sayIndex = try values["say_index"].map { try ProceduralWire.uint($0) }
        if let sayIndex { try OverlayValidation.validateSayIndex(sayIndex) }
        if let title = values["title"] { try OverlayValidation.validateLabel(ProceduralWire.string(title), field: "title") }
        try enforceOwnership(owner: owner)
        try ensureCapacityForItem(id: id)
        guard buildTickets[id] == nil, buildTickets.count < 2 else {
            throw OverlayError.resourceExhausted("overlay builds already in flight")
        }
        if isFigure { try ensureStageCapacity(id: id) }
        guard let display = windowManager.descriptor(for: displayID) else { throw OverlayError.notFound("display") }
        let ticket = beginBuild(id: id, kind: isFigure ? .figure : .sketch)
        syncEscapeMonitorAndVisibility()
        defer {
            endBuild(id: id, ticket: ticket)
            syncEscapeMonitorAndVisibility()
        }
        let scene: OverlayThreeScene?
        let document: OverlaySketchDocument?
        var figureSpecs: [OverlayFigureSpec] = []
        var cues = false
        var interactive = false
        if isFigure {
            interactive = try ProceduralWire.bool(values["interactive"])
            guard let parts = values["parts"] else { throw OverlayError.invalidArgument("parts required") }
            let decoded = try ProceduralWire.figure(parts)
            guard let workerSupervisor else { throw OverlayError.unsupported("overlay helper unavailable") }
            let data = try await workerSupervisor.build(.figure, input: decoded.json)
            scene = try OverlayThreeKernel.decode(data); document = nil
            figureSpecs = decoded.specs
        } else {
            let format = try ProceduralWire.string(values["format"])
            let source = try ProceduralWire.string(values["source"])
            guard !source.isEmpty, source.utf8.count <= 32_768 else { throw OverlayError.invalidArgument("source byte length") }
            cues = try ProceduralWire.bool(values["sound_cues"])
            switch format {
            case "marks_v1": document = try OverlaySketchDocument.decode(source: source)
            case "script_v1":
                guard let workerSupervisor else { throw OverlayError.unsupported("overlay helper unavailable") }
                document = try OverlaySketchDocument.decodeScriptOutput(await workerSupervisor.build(.sketch, input: source))
            default: throw OverlayError.invalidArgument("unknown sketch format")
            }
            scene = nil
        }
        guard buildTickets[id] == ticket, currentOwner == owner else { throw CancellationError() }
        try ensureCapacityForItem(id: id) // capacity may have changed during async build
        let frame = CGRect(x: CGFloat(bounds.x) * display.frame.width / 10_000,
                           y: CGFloat(bounds.y) * display.frame.height / 10_000,
                           width: CGFloat(min(bounds.w, 10_000 - bounds.x)) * display.frame.width / 10_000,
                           height: CGFloat(min(bounds.h, 10_000 - bounds.y)) * display.frame.height / 10_000)
        guard frame.width > 0, frame.height > 0 else { throw OverlayError.invalidArgument("empty clamped bounds") }
        let panel = try windowManager.ensurePanel(for: displayID, show: true)
        let partIDs: [String]
        if let scene {
            // Reject mismatched helper output before changing any installed view.
            let runtime = OverlayFigureRuntime()
            try runtime.load(scene: scene, specs: figureSpecs)
            // Same-id install reuses the live MTKView (never a third physical stage).
            let previousStage = metalStages.stage(for: id)
            let stage = try metalStages.install(id: id, scene: scene, frame: frame, interactive: interactive)
            if let previousStage, previousStage !== stage { detachStage(previousStage) }
            if stage.superview != nil { unparentStage(stage) }
            cleanupPreviousKindIfChanged(id: id, newKind: .figure)
            speechPacer.clear(id: id)
            let title = try values["title"].map { try ProceduralWire.string($0) } ?? "Figure"
            let card = OverlayFigureCardView(frame: frame, stage: stage, title: title)
            card.isHidden = stream != nil
            card.onClose = { [weak self] in self?.removeSingleItem(id: id, emitDismissedReason: .userClose) }
            card.onMove = { [weak self] moved in
                guard let self, let old = self.proceduralItems[id] else { return }
                let rect = OverlayDisplayRect(displayID: displayID,
                    x: Int64((display.frame.origin.x + moved.minX).rounded()),
                    y: Int64((display.frame.origin.y + moved.minY).rounded()),
                    width: UInt64(max(1, moved.width.rounded())), height: UInt64(max(1, moved.height.rounded())),
                    scaleMilli: display.scaleMilli)
                self.proceduralItems[id] = OverlayItemSummary(id: id, kind: .figure, displayID: displayID,
                                                              bounds: rect, partCount: old.partCount)
            }
            panel.canvasView.addSubview(card)
            panel.canvasView.registerInteractiveView(card)
            interactiveStageDisplays[id] = displayID
            try runtime.attach(stage)
            figures[id] = runtime
            partIDs = runtime.partIDs
        } else if let document {
            let runtime = OverlaySketchRuntime.layerBacked(canvasSize: frame.size)
            partIDs = runtime.load(document: document)
            cleanupPreviousKindIfChanged(id: id, newKind: .sketch)
            teardownSketch(id) // same-kind replacement
            speechPacer.clear(id: id)
            sketches[id] = runtime
            if cues { soundCueSketches.insert(id) }
            runtime.rootLayer?.frame = frame
            runtime.rootLayer?.masksToBounds = true
            if let layer = runtime.rootLayer { panel.canvasView.layer?.addSublayer(layer) }
        } else { throw OverlayError.invalidArgument("empty helper output") }
        proceduralItems[id] = OverlayItemSummary(id: id, kind: isFigure ? .figure : .sketch, displayID: displayID,
                                                bounds: bounds.displayRect(in: display), partCount: UInt64(partIDs.count))
        recordLiveItem(id: id, kind: isFigure ? .figure : .sketch)
        reconcileInteractiveCounts()
        if let stream {
            if isFigure {
                _ = speechPacer.register(overlayID: id, paceStream: stream, sayIndex: sayIndex)
            } else {
                // One beat per part (`say_index + k`); the first parts may release synchronously and
                // draw (and cue) right here, never earlier than their beat.
                speechPacer.registerParts(overlayID: id, paceStream: stream, sayIndex: sayIndex, partIDs: partIDs)
            }
        } else if !isFigure {
            revealSketchParts(id: id, parts: nil)
        }
        syncEscapeMonitorAndVisibility()
        return .parts(id: id, partIDs: partIDs)
    }

    public func editOverlay(_ payload: OverlayWireValue, owner: String) async throws -> OverlayOperationResult {
        let values = try ProceduralWire.map(payload, keys: ["id", "op", "target_part", "params"])
        let id = try ProceduralWire.string(values["id"])
        try OverlayValidation.validateID(id, field: "id")
        if sketches[id] != nil { return try editSketch(payload, owner: owner) }
        if figures[id] != nil { return try await editFigure(values, id: id, owner: owner) }
        throw OverlayError.notFound("live sketch or figure not found")
    }

    public func editSketch(_ payload: OverlayWireValue, owner: String) throws -> OverlayOperationResult {
        let values = try ProceduralWire.map(payload, keys: ["id", "op", "target_part", "params"])
        let id = try ProceduralWire.string(values["id"])
        try OverlayValidation.validateID(id, field: "id")
        try enforceOwnership(owner: owner)
        guard let runtime = sketches[id] else { throw OverlayError.notFound("live sketch not found") }
        let name = try ProceduralWire.string(values["op"])
        guard name != "reverse", let op = OverlaySketchEditOp(rawValue: name), let params = values["params"] else {
            throw OverlayError.invalidArgument("unknown edit operation or missing params")
        }
        let target = try values["target_part"].map { try ProceduralWire.string($0) }
        if let target { try OverlayValidation.validateID(target, field: "target_part") }
        var decoded = try OverlaySketchParam.parse(wire: params)
        var marks: OverlaySketchDocument?
        if op == .add || op == .redraw {
            if let index = decoded.firstIndex(where: { $0.name == "source" }), case .string(let source) = decoded[index].value {
                marks = try OverlaySketchDocument.decode(source: source)
                decoded.remove(at: index)
            }
        }
        let result = try runtime.apply(OverlaySketchEdit(op: op, targetPart: target, params: decoded, marks: marks))
        // An edit resumes drawing (spec: until `overlay.resume`, `overlay.edit` or `overlay.clear`).
        if speechPacer.isPaused { speechPacer.resume(id: nil) } else { speechPacer.resume(id: id) }
        // Erased parts no longer wait for a beat; parts still waiting for theirs stay hidden. Everything
        // else the edit left hidden (added/highlighted/redrawn parts) is a live action and draws now.
        speechPacer.dropParts(overlayID: id, partIDs: result.removedPartIDs)
        let waiting = Set(speechPacer.pendingPartIDs(for: id))
        let revealed = runtime.reveal(parts: runtime.unrevealedPartIDs.filter { !waiting.contains($0) })
        emitDrawingCue(id: id, revealed: !revealed.isEmpty)
        return .parts(id: id, partIDs: result.partIDs)
    }

    func editFigure(_ values: [String: OverlayWireValue], id: String, owner: String) async throws -> OverlayOperationResult {
        try enforceOwnership(owner: owner)
        guard let runtime = figures[id] else { throw OverlayError.notFound("live figure not found") }
        let name = try ProceduralWire.string(values["op"])
        guard name != "reverse", let op = OverlaySketchEditOp(rawValue: name), let params = values["params"] else {
            throw OverlayError.invalidArgument("unknown edit operation or missing params")
        }
        let target = try values["target_part"].map { try ProceduralWire.string($0) }
        if let target { try OverlayValidation.validateID(target, field: "target_part") }
        var decoded = try OverlaySketchParam.parse(wire: params)
        var added: [OverlayFigurePartState] = []
        if op == .add || op == .redraw, let index = decoded.firstIndex(where: { $0.name == "source" }),
           case .string(let source) = decoded[index].value {
            decoded.remove(at: index)
            let wire = try OverlayWireValue.parseJSON(source)
            let decodedParts = try ProceduralWire.figure(wire)
            guard let workerSupervisor else { throw OverlayError.unsupported("overlay helper unavailable") }
            let ticket = beginBuild(id: id, kind: .figure)
            defer { endBuild(id: id, ticket: ticket) }
            let data = try await workerSupervisor.build(.figure, input: decodedParts.json)
            guard buildTickets[id] == ticket, currentOwner == owner, figures[id] === runtime else {
                throw CancellationError()
            }
            let scene = try OverlayThreeKernel.decode(data)
            guard scene.parts.count == decodedParts.specs.count else {
                throw OverlayError.invalidArgument("figure spec/geometry part count mismatch")
            }
            added = try zip(decodedParts.specs, scene.parts).map { spec, geometry in
                guard spec.partID == geometry.part_id else {
                    throw OverlayError.invalidArgument("figure spec/geometry part_id mismatch")
                }
                return OverlayFigurePartState(spec: spec, geometry: geometry)
            }
        }
        let result = try runtime.apply(OverlayFigureEdit(op: op, targetPart: target, params: decoded, added: added))
        if speechPacer.isPaused { speechPacer.resume(id: nil) } else { speechPacer.resume(id: id) }
        if let summary = proceduralItems[id] {
            proceduralItems[id] = OverlayItemSummary(id: summary.id, kind: .figure, displayID: summary.displayID,
                                                     bounds: summary.bounds, partCount: UInt64(result.partIDs.count))
        }
        return .parts(id: id, partIDs: result.partIDs)
    }

    /// Reveals `parts` (or every hidden part when nil) of a live sketch and plays the opt-in drawing
    /// cue only when something actually became visible, i.e. strictly after the reveal it accompanies.
    func revealSketchParts(id: String, parts: [String]?) {
        guard let runtime = sketches[id] else { return }
        let revealed = parts.map { runtime.reveal(parts: $0) } ?? runtime.revealAll()
        emitDrawingCue(id: id, revealed: !revealed.isEmpty)
    }

    func emitDrawingCue(id: String, revealed: Bool) {
        guard revealed, soundCueSketches.contains(id), !drawingCueReduceMotion() else { return }
        onDrawingCue?()
    }

    func teardownSketch(_ id: String) {
        sketches[id]?.rootLayer?.removeFromSuperlayer()
        sketches.removeValue(forKey: id)?.clear()
        soundCueSketches.remove(id)
    }

    /// Unregisters the stage from hit testing, clears its GPU resources and removes the view
    /// (the store only clears; the view would otherwise stay mounted on the canvas).
    func detachStage(_ stage: OverlayMetalStageView) {
        unparentStage(stage)
        stage.clear()
    }

    /// Reparent without releasing GPU resources so same-id replacement can reuse the MTKView.
    func unparentStage(_ stage: OverlayMetalStageView) {
        if let card = stage.superview as? OverlayFigureCardView {
            (card.superview as? OverlayCanvasView)?.unregisterInteractiveView(card)
            card.onClose = nil; card.onMove = nil
            stage.removeFromSuperview()
            card.removeFromSuperview()
        } else {
            (stage.superview as? OverlayCanvasView)?.unregisterInteractiveView(stage)
            stage.removeFromSuperview()
        }
    }

    func teardownStage(_ id: String) {
        interactiveStageDisplays[id] = nil
        figures.removeValue(forKey: id)?.clear()
        guard let stage = metalStages.stage(for: id) else { return }
        detachStage(stage)
        metalStages.clear(id: id)
    }

    func clearProceduralItem(_ id: String) {
        buildTickets[id] = nil
        buildKinds[id] = nil
        teardownSketch(id)
        teardownStage(id)
        proceduralItems[id] = nil
        reconcileInteractiveCounts()
    }
    func pauseSketches(id: String?) {
        for (key, runtime) in sketches where id == nil || id == key { runtime.pause() }
    }
    func resumeSketches(id: String?) {
        for (key, runtime) in sketches where id == nil || id == key { runtime.resume() }
    }
}

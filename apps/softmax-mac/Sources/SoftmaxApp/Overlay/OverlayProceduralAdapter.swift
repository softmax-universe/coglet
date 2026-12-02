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
    static func figure(_ value: OverlayWireValue) throws -> String {
        guard case .array(let parts) = value, !parts.isEmpty else { throw OverlayError.invalidArgument("parts required") }
        guard parts.count <= 32 else { throw OverlayError.resourceExhausted("32 parts per scene") }
        let kinds: Set<String> = ["box", "sphere", "cylinder", "cone", "torus", "extrude", "lathe", "tube", "grid", "axes", "label"]
        var ids = Set<String>()
        let result: [[String: Any]] = try parts.map {
            let p = try map($0, keys: ["part_id", "kind", "params"])
            let id = try string(p["part_id"]), kind = try string(p["kind"])
            try OverlayValidation.validateID(id, field: "part_id")
            guard kinds.contains(kind), ids.insert(id).inserted, let params = p["params"] else {
                throw OverlayError.invalidArgument("invalid geometry part")
            }
            return ["part_id": id, "kind": kind, "params": try self.params(params, limit: 32)]
        }
        return String(decoding: try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys]), as: UTF8.self)
    }
}

extension OverlayAdapter {
    /// Async entry for script/figure builds. The main actor remains available for instant Escape.
    /// No result may install after a clear, ownership release or replacement invalidates its ticket.
    public func performOverlayOperation(_ operation: String, payload: OverlayWireValue, owner: String) async throws -> OverlayOperationResult {
        if operation == "overlay.edit" { return try editSketch(payload, owner: owner) }
        guard operation == "overlay.sketch" || operation == "overlay.figure" else {
            if let state = try handleWireOperation(operation, payload: payload, owner: owner) { return .state(state) }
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
        guard let display = windowManager.descriptor(for: displayID) else { throw OverlayError.notFound("display") }
        let ticket = UUID()
        buildTickets[id] = ticket
        syncEscapeMonitorAndVisibility()
        defer {
            if buildTickets[id] == ticket { buildTickets[id] = nil }
            syncEscapeMonitorAndVisibility()
        }
        let scene: OverlayThreeScene?
        let document: OverlaySketchDocument?
        var cues = false
        var interactive = false
        if isFigure {
            interactive = try ProceduralWire.bool(values["interactive"])
            guard let parts = values["parts"] else { throw OverlayError.invalidArgument("parts required") }
            let source = try ProceduralWire.figure(parts)
            guard let workerSupervisor else { throw OverlayError.unsupported("overlay helper unavailable") }
            let data = try await workerSupervisor.build(.figure, input: source)
            scene = try OverlayThreeKernel.decode(data); document = nil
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
            // Store replacement validates/allocates first, so a failed new stage preserves the old.
            let stage = try metalStages.install(id: id, scene: scene, frame: frame, interactive: interactive)
            cleanupPreviousKindIfChanged(id: id, newKind: .figure)
            stage.isHidden = stream != nil
            panel.canvasView.addSubview(stage)
            partIDs = scene.parts.map(\.part_id)
            windowManager.setInteractiveCardCount(interactive ? 1 : 0, for: displayID)
        } else if let document {
            let runtime = OverlaySketchRuntime.layerBacked(canvasSize: frame.size)
            partIDs = runtime.load(document: document)
            cleanupPreviousKindIfChanged(id: id, newKind: .sketch)
            sketches[id]?.rootLayer?.removeFromSuperlayer()
            sketches[id]?.clear()
            sketches[id] = runtime
            runtime.rootLayer?.frame = frame
            runtime.rootLayer?.masksToBounds = true
            if let layer = runtime.rootLayer { panel.canvasView.layer?.addSublayer(layer) }
            if stream == nil { runtime.revealAll() }
            if cues && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion { onDrawingCue?() }
        } else { throw OverlayError.invalidArgument("empty helper output") }
        proceduralItems[id] = OverlayItemSummary(id: id, kind: isFigure ? .figure : .sketch, displayID: displayID,
                                                bounds: bounds.displayRect(in: display), partCount: UInt64(partIDs.count))
        recordLiveItem(id: id, kind: isFigure ? .figure : .sketch)
        if let stream { _ = speechPacer.register(overlayID: id, paceStream: stream, sayIndex: sayIndex) }
        syncEscapeMonitorAndVisibility()
        return .parts(id: id, partIDs: partIDs)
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
        speechPacer.resume(id: id)
        runtime.revealAll()
        return .parts(id: id, partIDs: result.partIDs)
    }

    func clearProceduralItem(_ id: String) {
        buildTickets[id] = nil
        sketches[id]?.rootLayer?.removeFromSuperlayer()
        sketches.removeValue(forKey: id)?.clear()
        metalStages.clear(id: id)
        proceduralItems[id] = nil
    }
    func pauseSketches(id: String?) {
        for (key, runtime) in sketches where id == nil || id == key { runtime.pause() }
    }
    func resumeSketches(id: String?) {
        for (key, runtime) in sketches where id == nil || id == key { runtime.resume() }
    }
}

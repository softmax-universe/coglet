import AppKit
import MetalKit
import XCTest
@testable import SoftmaxOverlay

final class OverlayThreeTests: XCTestCase {
    private func triangle(id: String = "p1", vertices: Int = 3, indices: [UInt32] = [0, 1, 2],
                          positions: [Float] = [0,0,0, 1,0,0, 0,1,0],
                          normals: [Float] = [0,0,1, 0,0,1, 0,0,1],
                          uvs: [Float] = [0,0, 1,0, 0,1], header: Int? = nil,
                          primitive: String = "triangles") -> OverlayThreePart {
        OverlayThreePart(part_id: id, primitive: primitive, vertex_count: vertices,
                         index_count: header ?? indices.count, positions: positions,
                         normals: normals, uvs: uvs, indices: indices)
    }

    func testTypedBuffersDecodeAndValidate() throws {
        let scene = OverlayThreeScene(parts: [triangle()])
        let encoded = try JSONEncoder().encode(scene)
        XCTAssertEqual(try OverlayThreeKernel.decode(encoded), scene)
    }

    func testHostileHeadersLengthsPrimitivesAndIndicesRejected() {
        let bad = [triangle(vertices: Int.max), triangle(vertices: -1), triangle(vertices: 120_001),
                   triangle(indices: [0,1,3]), triangle(indices: [0,1,UInt32.max]),
                   triangle(header: Int.max), triangle(header: 720_001),
                   triangle(positions: [0,0,0]), triangle(normals: []), triangle(uvs: []),
                   triangle(indices: [0,1]), triangle(primitive: "patch"), triangle(id: "")]
        for part in bad {
            XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [part])))
        }
    }

    func testNonfiniteAndUnrepresentableBuffersRejected() {
        for value in [Float.nan, .infinity, -.infinity, .greatestFiniteMagnitude] {
            XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [
                triangle(positions: [value,0,0, 1,0,0, 0,1,0])
            ])))
            XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [
                triangle(normals: [value,0,1, 0,0,1, 0,0,1])
            ])))
        }
        XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [triangle(uvs: [.nan,0,1,0,0,1])])))
        let negativeIndex = #"{"parts":[{"part_id":"p1","primitive":"triangles","vertex_count":3,"index_count":3,"positions":[0,0,0,1,0,0,0,1,0],"normals":[0,0,1,0,0,1,0,0,1],"uvs":[0,0,1,0,0,1],"indices":[-1,1,2]}]}"#
        XCTAssertThrowsError(try OverlayThreeKernel.decode(Data(negativeIndex.utf8)))
    }

    func testSceneAndVertexCapsAtBoundary() throws {
        let parts = (0..<32).map { triangle(id: "p\($0)") }
        try OverlayThreeKernel.validate(OverlayThreeScene(parts: parts))
        XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: parts + [triangle(id: "extra")])))
        XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [triangle(), triangle()])))
        XCTAssertThrowsError(try OverlayThreeKernel.validate(OverlayThreeScene(parts: [])))
        let cap = OverlayThreePart(part_id: "cap", vertex_count: 120_000, index_count: 3,
                                   positions: Array(repeating: 0, count: 360_000),
                                   normals: Array(repeating: 0, count: 360_000),
                                   uvs: Array(repeating: 0, count: 240_000), indices: [0,1,119_999])
        try OverlayThreeKernel.validate(OverlayThreeScene(parts: [cap]))
    }

    @MainActor
    func testTwoStageCapTransactionalReplacementAndDeterministicClear() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let store = OverlayMetalStageStore()
        let scene = OverlayThreeScene(parts: [triangle()])
        let frame = CGRect(x: 0, y: 0, width: 320, height: 240)
        let first = try store.install(id: "one", scene: scene, frame: frame)
        _ = try store.install(id: "two", scene: scene, frame: frame)
        XCTAssertEqual(first.allocatedBufferCount, 4)
        XCTAssertThrowsError(try store.install(id: "three", scene: scene, frame: frame))
        XCTAssertEqual(store.count, 2)
        XCTAssertThrowsError(try store.install(id: "one", scene: OverlayThreeScene(parts: []), frame: frame))
        XCTAssertTrue(store.stage(for: "one") === first)
        XCTAssertFalse(first.isCleared, "failed replacement must not tear down the live stage")
        let replaced = try store.install(id: "one", scene: scene, frame: frame)
        XCTAssertTrue(replaced === first, "same-id replacement reuses the MTKView so a third stage is never allocated")
        XCTAssertFalse(first.isCleared)
        XCTAssertEqual(store.count, 2)
        XCTAssertEqual(first.allocatedBufferCount, 4)
        let second = try XCTUnwrap(store.stage(for: "two"))
        // Exercise a submitted draw if a drawable is available before testing the drain.
        second.draw(in: second)
        store.clear()
        store.clear()
        XCTAssertEqual(store.count, 0)
        XCTAssertTrue(second.isCleared)
        XCTAssertNil(second.device)
        XCTAssertNil(second.delegate)
        XCTAssertEqual(second.allocatedBufferCount, 0)
    }

    @MainActor
    func testFloatingCardTitleAndEscapeClearReleaseMetal() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let adapter = OverlayAdapter()
        defer { adapter.shutdown() }
        let stage = try adapter.metalStages.install(id: "figure", scene: OverlayThreeScene(parts: [triangle()]),
                                                   frame: CGRect(x: 0, y: 0, width: 320, height: 240))
        let card = OverlayFigureCardView(frame: CGRect(x: 20, y: 30, width: 320, height: 240), stage: stage, title: "Native diagram")
        XCTAssertEqual(card.title, "Native diagram")
        XCTAssertTrue(stage.superview === card)
        XCTAssertLessThan(stage.frame.height, card.frame.height)
        try adapter.acquireExclusiveResource(owner: "face")
        adapter.recordLiveItem(id: "figure", kind: .figure)
        XCTAssertTrue(adapter.triggerEscapeKillSwitch())
        XCTAssertEqual(adapter.metalStages.count, 0)
        XCTAssertTrue(stage.isCleared)
        XCTAssertNil(stage.device)
        XCTAssertNil(stage.superview)
        XCTAssertNil(card.superview)
        let second = try adapter.metalStages.install(id: "again", scene: OverlayThreeScene(parts: [triangle()]), frame: card.frame)
        adapter.recordLiveItem(id: "again", kind: .figure)
        try adapter.clear(OverlayTargetPayload(), owner: "face")
        XCTAssertTrue(second.isCleared)
        XCTAssertEqual(adapter.metalStages.count, 0)
    }

    func testFigureEditsPreserveWirePartIDsAndUndo() throws {
        let a = triangle(id: "limb")
        let b = triangle(id: "torso", positions: [2,0,0, 3,0,0, 2,1,0])
        var model = OverlayFigureModel()
        try model.replace(with: [
            OverlayFigurePartState(spec: OverlayFigureSpec(partID: "limb", kind: "box"), geometry: a),
            OverlayFigurePartState(spec: OverlayFigureSpec(partID: "torso", kind: "box"), geometry: b)
        ])
        XCTAssertEqual(model.partIDs, ["limb", "torso"])
        _ = try model.apply(OverlayFigureEdit(op: .recolor, targetPart: "limb", params: [.string("tone", "coral")]))
        XCTAssertEqual(model.parts[0].tone, .coral)
        XCTAssertEqual(model.parts[1].tone, .mint)
        _ = try model.apply(OverlayFigureEdit(op: .move, targetPart: "torso", params: [.int("dx", 500), .int("dz", -200)]))
        XCTAssertEqual(model.parts[1].dx, 500)
        XCTAssertEqual(model.parts[1].dz, -200)
        _ = try model.apply(OverlayFigureEdit(op: .scale, targetPart: "limb", params: [.int("factor_milli", 2_000)]))
        XCTAssertEqual(model.parts[0].scaleMilli, 2_000)
        _ = try model.apply(OverlayFigureEdit(op: .highlight, targetPart: "torso"))
        XCTAssertTrue(model.parts[1].highlighted)
        let erased = try model.apply(OverlayFigureEdit(op: .erase, targetPart: "limb"))
        XCTAssertEqual(erased.partIDs, ["torso"])
        XCTAssertEqual(erased.removedPartIDs, ["limb"])
        XCTAssertEqual(model.partIDs, ["torso"])
        _ = try model.apply(OverlayFigureEdit(op: .undo))
        XCTAssertEqual(model.partIDs, ["limb", "torso"])
        XCTAssertEqual(model.parts[0].tone, .coral)
        XCTAssertEqual(model.undoDepth, 4)
        XCTAssertThrowsError(try model.apply(OverlayFigureEdit(op: .reverse, targetPart: "limb")))
        XCTAssertThrowsError(try model.apply(OverlayFigureEdit(op: .erase)))
        XCTAssertThrowsError(try model.apply(OverlayFigureEdit(op: .recolor, targetPart: "missing", params: [.string("tone", "sky")])))
        let extra = OverlayFigurePartState(spec: OverlayFigureSpec(partID: "head", kind: "sphere"), geometry: triangle(id: "head"))
        let added = try model.apply(OverlayFigureEdit(op: .add, added: [extra]))
        XCTAssertEqual(added.addedPartIDs, ["head"])
        XCTAssertEqual(model.partIDs, ["limb", "torso", "head"])
        _ = try model.apply(OverlayFigureEdit(op: .redraw, targetPart: "head"))
        XCTAssertEqual(model.parts[2].scaleMilli, 1_000)
        XCTAssertFalse(model.parts[2].highlighted)
    }

    @MainActor
    func testFigureRuntimeEditsReuseTheSameMetalStage() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let geometry = triangle(id: "axis")
        let scene = OverlayThreeScene(parts: [geometry])
        let stage = try OverlayMetalStageView(frame: CGRect(x: 0, y: 0, width: 200, height: 160), scene: scene)
        let runtime = OverlayFigureRuntime()
        try runtime.load(scene: scene, specs: [OverlayFigureSpec(partID: "axis", kind: "axes")])
        try runtime.attach(stage)
        XCTAssertEqual(runtime.partIDs, ["axis"])
        _ = try runtime.apply(OverlayFigureEdit(op: .recolor, targetPart: "axis", params: [.string("tone", "amber")]))
        _ = try runtime.apply(OverlayFigureEdit(op: .move, params: [.int("dy", -250)]))
        XCTAssertEqual(runtime.parts[0].tone, .amber)
        XCTAssertEqual(runtime.parts[0].dy, -250)
        XCTAssertFalse(stage.isCleared)
        XCTAssertEqual(stage.allocatedBufferCount, 4)
        _ = try runtime.apply(OverlayFigureEdit(op: .erase, targetPart: "axis"))
        XCTAssertEqual(runtime.partIDs, [])
        _ = try runtime.apply(OverlayFigureEdit(op: .undo))
        XCTAssertEqual(runtime.partIDs, ["axis"])
        XCTAssertTrue(runtime.stage === stage)
        stage.clear()
        XCTAssertTrue(stage.isCleared)
    }

    @MainActor
    func testAdapterFigureEditUndoAndEscape() async throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let adapter = OverlayAdapter()
        defer { adapter.shutdown() }
        let scene = OverlayThreeScene(parts: [triangle(id: "axis")])
        let stage = try adapter.metalStages.install(id: "fig", scene: scene,
                                                   frame: CGRect(x: 0, y: 0, width: 200, height: 160))
        let runtime = OverlayFigureRuntime()
        try runtime.load(scene: scene, specs: [OverlayFigureSpec(partID: "axis", kind: "axes")])
        try runtime.attach(stage)
        adapter.figures["fig"] = runtime
        adapter.recordLiveItem(id: "fig", kind: .figure)
        let recolor = try OverlayWireValue.parseJSON(#"{"id":"fig","op":"recolor","target_part":"axis","params":[{"name":"tone","value":"coral"}]}"#)
        _ = try await adapter.editOverlay(recolor, owner: "face")
        XCTAssertEqual(runtime.parts[0].tone, .coral)
        XCTAssertEqual(runtime.partIDs, ["axis"])
        _ = try await adapter.editOverlay(try OverlayWireValue.parseJSON(#"{"id":"fig","op":"undo","params":[]}"#), owner: "face")
        XCTAssertEqual(runtime.parts[0].tone, .mint)
        XCTAssertTrue(adapter.triggerEscapeKillSwitch())
        XCTAssertTrue(adapter.figures.isEmpty)
        XCTAssertTrue(stage.isCleared)
        XCTAssertEqual(adapter.metalStages.count, 0)
    }

    func testEraseAddCyclesRetainOnlyBoundedLiveFigureGeometry() throws {
        var model = OverlayFigureModel()
        try model.replace(with: [OverlayFigurePartState(spec: OverlayFigureSpec(partID: "start", kind: "box"),
                                                       geometry: triangle(id: "start"))])
        for i in 0..<40 {
            let id = model.partIDs[0]
            _ = try model.apply(OverlayFigureEdit(op: .erase, targetPart: id))
            let next = "part\(i)"
            _ = try model.apply(OverlayFigureEdit(op: .add, added: [
                OverlayFigurePartState(spec: OverlayFigureSpec(partID: next, kind: "box"), geometry: triangle(id: next))
            ]))
            XCTAssertEqual(model.parts.count, 1, "erased parts belong to bounded undo snapshots only")
            XCTAssertLessThanOrEqual(model.undoDepth, 32)
        }
    }

    @MainActor
    func testEqualTopologyRedrawUndoAndUploadFailureAreTransactional() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let original = triangle()
        let changed = triangle(positions: [0,0,0, 2,0,0, 0,1,0])
        let spec = OverlayFigureSpec(partID: "p1", kind: "box")
        let stage = try OverlayMetalStageView(frame: CGRect(x: 0, y: 0, width: 200, height: 160),
                                             scene: OverlayThreeScene(parts: [original]))
        defer { stage.clear() }
        let runtime = OverlayFigureRuntime()
        try runtime.load(scene: OverlayThreeScene(parts: [original]), specs: [spec])
        try runtime.attach(stage)
        let redraw = OverlayFigureEdit(op: .redraw, targetPart: "p1",
                                      added: [OverlayFigurePartState(spec: spec, geometry: changed)])
        stage.rejectNextUpload = true
        XCTAssertThrowsError(try runtime.apply(redraw))
        XCTAssertEqual(runtime.parts[0].geometry, original)
        XCTAssertEqual(runtime.undoDepth, 0)
        XCTAssertEqual(stage.renderedGeometry, [original])
        _ = try runtime.apply(redraw)
        XCTAssertEqual(stage.renderedGeometry, [changed], "same counts are not geometry identity")
        _ = try runtime.apply(OverlayFigureEdit(op: .undo))
        XCTAssertEqual(stage.renderedGeometry, [original])
        _ = try runtime.apply(OverlayFigureEdit(op: .erase, targetPart: "p1"))
        XCTAssertEqual(stage.allocatedBufferCount, 0)
        _ = try runtime.apply(OverlayFigureEdit(op: .undo))
        XCTAssertEqual(stage.renderedGeometry, [original])
    }

    @MainActor
    func testLabelEditsFollowPartStateAndEraseUndo() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let t = triangle()
        let part = OverlayThreePart(part_id: "p1", vertex_count: t.vertex_count, index_count: t.index_count,
                                   positions: t.positions, normals: t.normals, uvs: t.uvs,
                                   indices: t.indices, label: "native label")
        let stage = try OverlayMetalStageView(frame: CGRect(x: 0, y: 0, width: 200, height: 160),
                                             scene: OverlayThreeScene(parts: [part]))
        defer { stage.clear() }
        var state = OverlayFigurePartState(spec: OverlayFigureSpec(partID: "p1", kind: "label"), geometry: part)
        state.tone = .coral; state.scaleMilli = 2000; state.dx = 500; state.highlighted = true
        try stage.apply([state])
        let label = try XCTUnwrap(stage.renderedLabelLayers.first)
        XCTAssertEqual(label.fontSize, 26)
        XCTAssertGreaterThan(label.shadowOpacity, 0)
        XCTAssertFalse(label.isHidden)
        state.visible = false
        try stage.apply([state])
        XCTAssertTrue(label.isHidden)
        state.visible = true
        try stage.apply([state])
        XCTAssertFalse(label.isHidden)
    }

    @MainActor
    func testSynchronousReplacementInvalidatesPendingBuildEvenWithoutLiveItem() throws {
        let adapter = OverlayAdapter()
        defer { adapter.shutdown() }
        for id in ["same", "other"] {
            let ticket = adapter.beginBuild(id: id, kind: .figure)
            XCTAssertNotNil(adapter.buildTickets[id])
            adapter.cleanupPreviousKindIfChanged(id: id, newKind: .point)
            XCTAssertNil(adapter.buildTickets[id])
            XCTAssertNil(adapter.buildKinds[id], "replacing a build must release its stage reservation")
            // The suspended old build finishes after replacement, with a stale ticket.
            adapter.endBuild(id: id, ticket: ticket)
        }
        XCTAssertTrue(adapter.buildKinds.isEmpty)
        XCTAssertNoThrow(try adapter.ensureStageCapacity(id: "next"))
        let newTicket = adapter.beginBuild(id: "same", kind: .figure)
        adapter.endBuild(id: "same", ticket: UUID())
        XCTAssertEqual(adapter.buildTickets["same"], newTicket, "a stale completion cannot drain a newer build")
        XCTAssertEqual(adapter.buildKinds["same"], .figure)
    }

    @MainActor
    func testFloatingCardTitleDragFollowsPointerInFlippedCanvas() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("Metal GPU unavailable") }
        let canvas = OverlayCanvasView(frame: CGRect(x: 0, y: 0, width: 800, height: 600))
        let window = NSWindow(contentRect: canvas.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = canvas
        defer { window.close() }
        let stage = try OverlayMetalStageView(frame: CGRect(x: 0, y: 0, width: 200, height: 160),
                                             scene: OverlayThreeScene(parts: [triangle()]))
        defer { stage.clear() }
        let card = OverlayFigureCardView(frame: CGRect(x: 100, y: 150, width: 200, height: 160),
                                         stage: stage, title: "Drag")
        canvas.addSubview(card)
        var moved: CGRect?
        card.onMove = { moved = $0 }
        let start = card.convert(CGPoint(x: 50, y: 150), to: nil)
        func event(_ type: NSEvent.EventType, _ point: CGPoint) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0,
                                             windowNumber: window.windowNumber, context: nil,
                                             eventNumber: 0, clickCount: 1, pressure: 1))
        }
        card.mouseDown(with: try event(.leftMouseDown, start))
        // Up in unflipped window coordinates means decreasing canvas Y.
        card.mouseDragged(with: try event(.leftMouseDragged, CGPoint(x: start.x + 20, y: start.y + 40)))
        XCTAssertEqual(card.frame.origin.x, 120, accuracy: 0.01)
        XCTAssertEqual(card.frame.origin.y, 110, accuracy: 0.01)
        XCTAssertEqual(moved, card.frame)
        card.mouseDragged(with: try event(.leftMouseDragged, CGPoint(x: start.x - 10, y: start.y - 30)))
        XCTAssertEqual(card.frame.origin.x, 90, accuracy: 0.01)
        XCTAssertEqual(card.frame.origin.y, 180, accuracy: 0.01)
        card.mouseUp(with: try event(.leftMouseUp, start))
        card.mouseDragged(with: try event(.leftMouseDragged, start))
        XCTAssertEqual(card.frame.origin.y, 180, accuracy: 0.01, "released drag must not move the card")
    }

    /// Also runnable on Linux by extracting this raw JS literal and invoking node.
    func testActualPinnedThreeGeometryWithNode() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let resources = root.appendingPathComponent("Resources/Overlay")
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = ["node", "-e", Self.nodeTests, resources.path]
        let output = Pipe()
        process.standardOutput = output
        process.standardError = output
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, String(decoding: data, as: UTF8.self))
    }

    private static let nodeTests = #"""
    const fs=require('fs'),vm=require('vm'),assert=require('assert');
    const root=process.argv[1];
    const context=vm.createContext({});
    vm.runInContext(fs.readFileSync(root+'/three-core.js','utf8'),context);
    vm.runInContext(fs.readFileSync(root+'/three-parts.js','utf8'),context);
    const build=parts=>context.OverlayThree.build(parts);
    const kinds=['box','sphere','cylinder','cone','torus','extrude','lathe','tube','grid','axes','label'];
    let checks=0;
    for(const kind of kinds){
      const p=build([{part_id:kind,kind,params:[]}]).parts[0];
      assert(p.vertex_count>0&&p.vertex_count<=120000);
      assert.equal(p.positions.length,p.vertex_count*3);
      assert.equal(p.normals.length,p.vertex_count*3);
      assert.equal(p.uvs.length,p.vertex_count*2);
      assert.equal(p.indices.length,p.index_count);
      assert(p.positions.concat(p.normals,p.uvs).every(Number.isFinite));
      assert(p.indices.every(i=>Number.isInteger(i)&&i>=0&&i<p.vertex_count));
      assert.equal(p.index_count%(p.primitive==='lines'?2:3),0);
      assert.equal(JSON.stringify(p),JSON.stringify(build([{part_id:kind,kind,params:[]}]).parts[0]));
      checks++;
    }
    const box=build([{part_id:'box',kind:'box',params:[]}]).parts[0];
    assert.equal(box.vertex_count,24);assert.equal(box.index_count,36);
    const part={part_id:'p1',kind:'sphere',params:[]};
    assert.equal(build(Array.from({length:32},(_,i)=>({...part,part_id:'p'+i}))).parts.length,32);
    for(const input of [[],Array(33).fill(part),[part,part],[{...part,recipe_json:'{}'}],
      [{...part,kind:'eval'}],[{...part,params:[{name:'segments',value:2147483647}]}],
      [{...part,params:[{name:'radius',value:NaN}]}],[{...part,params:[{name:'radius',value:{x:1}}]}],
      [{...part,params:[{name:'radius',value:1},{name:'radius',value:2}]}],
      [{...part,params:[{name:'segments',value:'32'}]}],[{...part,params:[{name:'__proto__',value:3}]}],
      [{...part,params:[{name:'radius',value:null}]}],[{...part,params:[{name:'radius',value:1,extra:1}]}]]){
      assert.throws(()=>build(input));checks++;
    }
    const peak=build([{...part,params:[{name:'segments',value:128},{name:'rings',value:128}]}]).parts[0];
    assert(peak.vertex_count<=120000);checks++;
    console.log('PASS '+checks+' geometry/determinism/hostile cases; genuine Three r170, 11 kinds');
    """#
}

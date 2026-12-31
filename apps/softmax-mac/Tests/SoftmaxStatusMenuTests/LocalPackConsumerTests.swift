import XCTest
import SwiftUI
import FaceMac
import SoftmaxCore
import BearKit
@testable import Softmax

@MainActor final class LocalPackConsumerTests: XCTestCase {
    func testActualAssetsControllerBehaviorAndTeardown() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let source = root.appendingPathComponent("export")
        try files.createDirectory(at: source, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        try files.copyItem(at: BearKitResources.folder.appendingPathComponent("01-biscuit.bear"),
                           to: source.appendingPathComponent("biscuit.bear"))
        let manifest = """
        {"version":1,"id":"local","avatars":[{"id":"biscuit","file":"biscuit.bear","profile":"bearkit-1"}],
        "styles":[],"colors":[{"id":"sea","roles":{"main":"#557e90"}}],
        "behaviors":[{"id":"nod","length":1,"loop":true,"keys":{"h_pitch":[[0,0],[0.5,8],[1,0]]}}],
        "outfits":[],"choice":{"avatar":"biscuit","style":"original","colors":"sea","behavior":"nod","outfit":"none"}}
        """
        try Data(manifest.utf8).write(to: source.appendingPathComponent("pack.json"))
        let pack = try LocalAvatarPack.importing(directory: source, bundled: BearKitResources.folder,
                                                parent: root.appendingPathComponent("private"))
        let provider = BundledBearProvider()
        let session = BundledBearSession()
        var input = BearAvatarInput(bear: "bramble", scheme: "panda", behaviour: "idle",
                                    intensity: 1, mouth: 0, still: false, visible: true)
        await session.prepare(pack, input: input, provider: provider)
        let controller = try XCTUnwrap(session.controller)
        XCTAssertEqual(controller.renderer.bearNumber, 1)
        XCTAssertEqual(controller.renderer.schemeName, "pack:sea")
        let scheme = try XCTUnwrap(controller.renderer.assets.schemes["pack:sea"])
        let colors = try XCTUnwrap(scheme.colors)
        XCTAssertEqual(colors["main"], "#557e90")
        XCTAssertEqual(session.stateName, "pack:nod")
        input.still = true
        session.update(input, provider: provider)
        XCTAssertTrue(controller.isStill)
        XCTAssertEqual(session.stateName, "idle", "Reduce Motion never settles into a custom pose")
        input.still = false; input.behaviour = "speaking"; input.mouth = 0.7
        session.update(input, provider: provider)
        XCTAssertEqual(session.stateName, "speaking")
        XCTAssertEqual(controller.voiceLevel?(), 0.7)
        let folder = try XCTUnwrap(session.resources).binding.folder
        session.stop()
        XCTAssertNil(session.controller)
        XCTAssertNil(session.resources)
        XCTAssertNil(controller.voiceLevel)
        XCTAssertFalse(controller.isVisible)
        XCTAssertFalse(files.fileExists(atPath: folder.path))

        // A load cancelled before it starts cannot install a controller or retain a folder.
        let cancelled = Task { @MainActor in await session.prepare(pack, input: input, provider: provider) }
        cancelled.cancel()
        await cancelled.value
        XCTAssertNil(session.controller)
        XCTAssertNil(session.resources)
        session.stop()

        // Non-looping selection uses a one-shot over idle, never a looping base.
        let nonloop = manifest.replacingOccurrences(of: "\"loop\":true", with: "\"loop\":false")
        try Data(nonloop.utf8).write(to: source.appendingPathComponent("pack.json"))
        let once = try LocalAvatarPack.importing(directory: source, bundled: BearKitResources.folder,
                                                parent: root.appendingPathComponent("private"))
        input.behaviour = "idle"
        await session.prepare(once, input: input, provider: provider)
        XCTAssertEqual(session.stateName, "pack:nod")
        XCTAssertEqual(session.controller?.renderer.player.baseName, "idle")
        XCTAssertEqual(session.resources?.binding.loops, false)
        let player = try XCTUnwrap(session.controller).renderer.player
        XCTAssertEqual(player.playing, "pack:nod")
        // Change intensity late in the one-second clip. It must finish on its original timeline.
        for _ in 0..<3 { player.advance(0.25) }
        input.intensity = 0.5
        session.update(input, provider: provider)
        XCTAssertEqual(player.playing, "pack:nod")
        for _ in 0..<2 { player.advance(0.25) }
        XCTAssertNil(player.playing, "Intensity changes must not restart an active one-shot")
        XCTAssertEqual(player.baseName, "idle")
        // The completed one-shot must not play again without leaving idle.
        input.intensity = 0.25
        session.update(input, provider: provider)
        XCTAssertNil(player.playing, "Intensity changes must not replay a completed one-shot")
        XCTAssertEqual(player.baseName, "idle")
        // A genuine re-entry still plays the selected behavior once.
        input.behaviour = "listening"
        session.update(input, provider: provider)
        input.behaviour = "idle"
        session.update(input, provider: provider)
        XCTAssertEqual(player.playing, "pack:nod")
        session.stop()

        // Missing/refused snapshots fall back to exactly the existing bundled selection.
        try files.removeItem(at: pack.directory)
        await session.prepare(pack, input: input, provider: provider)
        XCTAssertEqual(session.controller?.renderer.bearNumber, 7)
        XCTAssertEqual(session.controller?.renderer.schemeName, "panda")
        XCTAssertNil(session.resources)
        session.stop()
    }
}

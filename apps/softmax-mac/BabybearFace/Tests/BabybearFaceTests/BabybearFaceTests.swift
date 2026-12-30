import XCTest
import SwiftUI
import CoreGraphics
import AppKit
@testable import BabybearFace

final class BabybearFaceTests: XCTestCase {
    func testBundledRigHasAnimatedStatesAndReactions() {
        let library = BearLibrary.shared
        for name in ["idle", "listening", "thinking", "speaking", "happy"] {
            XCTAssertEqual(library.resolve(name).name, name)
            XCTAssertTrue(BearFaceRig.pose(library.resolve(name), 0.5, 0.6).isFinite)
        }
        XCTAssertFalse(library.beats.isEmpty)
    }

    func testOneShotReturnsToMoodAndMouthKeepsMoving() {
        let player = BearFacePlayer()
        player.set(state: "happy", now: 0)
        player.beat("yes", now: 0.5)
        _ = player.frame(now: 0.8, level: 0.8)
        XCTAssertTrue(player.inBeat)
        let frame = player.frame(now: 2, level: 0.8)
        XCTAssertFalse(player.inBeat)
        XCTAssertEqual(player.showing, "happy")
        XCTAssertGreaterThan(frame.mo, 0)
    }

    func testDisconnectedFaceWearsHeadwrapLocalFX() {
        XCTAssertTrue(BearFaceRig.localFX.contains("headwrap"))
        let disconnected = BearLibrary.shared.resolve("disconnected")
        XCTAssertTrue(disconnected.fx.contains("headwrap"))
    }

    func testAudioDrivesMouthWithoutProceduralSpeech() {
        let speaking = BearLibrary.shared.resolve("speaking")
        let quiet = BearFaceRig.pose(speaking, 0.5, 0)
        let loud = BearFaceRig.pose(speaking, 0.5, 1)
        XCTAssertGreaterThan(loud.mo, quiet.mo)
        XCTAssertEqual(ClayUniforms(loud).v.count, 10)
    }

    func testAudioMouthSurvivesMoodAndReactionOverlays() {
        for name in ["happy", "sad", "poke", "idle"] {
            let expression = BearLibrary.shared.resolve(name)
            let quiet = BearFaceRig.pose(expression, 0.5, 0)
            let loud = BearFaceRig.pose(expression, 0.5, 1)
            XCTAssertGreaterThan(loud.mo, quiet.mo, name)
            for intensity in [0.0, 0.5, 1.0] {
                let composed = BearFacePresentation.strength(loud, intensity: intensity,
                    library: .shared, time: 0.5, mouthLevel: 1)
                XCTAssertEqual(composed.mo, loud.mo, "\(name) at \(intensity)")
            }
        }
    }

    func testHiddenFaceAndReduceMotionPolicy() {
        XCTAssertFalse(BearFaceView.isVisible(shown: true, scenePhase: .active, luminanceReduced: false, sceneVisibleOverride: false))
        XCTAssertTrue(BearFaceView.isVisible(shown: true, scenePhase: .background, luminanceReduced: false, sceneVisibleOverride: true))
        XCTAssertFalse(BearFaceView.anticsEnabled(visible: true, reduceMotion: true))
    }

    func testClayRendersTransparentPixelsAndDistinctMouthFrames() throws {
        let renderer = try ClayRenderer()
        let expression = BearLibrary.shared.resolve("speaking")
        let quiet = try XCTUnwrap(renderer.image(ClayUniforms(BearFaceRig.pose(expression, 0.5, 0)), pixels: 96))
        let loud = try XCTUnwrap(renderer.image(ClayUniforms(BearFaceRig.pose(expression, 0.5, 1)), pixels: 96))
        let a = try XCTUnwrap(quiet.dataProvider?.data) as Data
        let b = try XCTUnwrap(loud.dataProvider?.data) as Data
        XCTAssertNotEqual(a, b)
        XCTAssertTrue(stride(from: 3, to: a.count, by: 4).contains { a[$0] == 0 })
        XCTAssertTrue(stride(from: 3, to: a.count, by: 4).contains { a[$0] > 0 })
    }

    func testBadgeCopyAndFrameCacheInvalidation() {
        var pose = BearPose()
        let plain = BearShot(pose)
        pose.badge = .minecraft
        let marked = BearShot(pose)
        XCTAssertEqual(marked.badge, .minecraft)
        XCTAssertNotEqual(plain.frameKey(BearPose()), marked.frameKey(pose))
        XCTAssertNotEqual(plain.overlayKey, marked.overlayKey)
        for channel in [\BearPose.hx, \BearPose.hy, \BearPose.yaw, \BearPose.pawX, \BearPose.pawY] {
            var moved = pose
            moved[keyPath: channel] += 8
            XCTAssertNotEqual(marked.overlayKey, BearShot(moved).overlayKey)
        }
        var moved = BearPose(); moved.hx = 8; moved.yaw = 0.5
        XCTAssertEqual(plain.overlayKey, BearShot(moved).overlayKey)
    }

    @MainActor
    private func badgeRaster<V: View>(_ view: V) throws -> [UInt8] {
        _ = NSApplication.shared
        let renderer = ImageRenderer(content: view.frame(width: 360, height: 360))
        renderer.scale = 1
        let image = try XCTUnwrap(renderer.cgImage)
        var bytes = [UInt8](repeating: 0, count: 360 * 360 * 4)
        try bytes.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(data: buffer.baseAddress, width: 360, height: 360,
                bitsPerComponent: 8, bytesPerRow: 360 * 4, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            // CGImage rows already use the rendered image's top-left order.
            context.draw(image, in: CGRect(x: 0, y: 0, width: 360, height: 360))
        }
        return bytes
    }

    @MainActor
    func testRasterRowConvention() throws {
        let image = try badgeRaster(Canvas { context, _ in
            context.fill(Path(CGRect(x: 160, y: 110, width: 40, height: 40)), with: .color(.white))
        })
        XCTAssertGreaterThan(image[(130 * 360 + 180) * 4 + 3], 0)
        XCTAssertEqual(image[(230 * 360 + 180) * 4 + 3], 0)
    }

    private func foreheadDelta(_ a: [UInt8], _ b: [UInt8]) -> Int {
        var changed = 0
        for y in 108..<152 { for x in 155..<205 {
            let i = (y * 360 + x) * 4
            if a[i..<i+4] != b[i..<i+4] { changed += 1 }
        } }
        return changed
    }

    private func assertRasterEqual(_ a: [UInt8], _ b: [UInt8], file: StaticString = #filePath, line: UInt = #line) {
        let differences = zip(a, b).enumerated().filter { $0.element.0 != $0.element.1 }
        let maximum = differences.map { abs(Int($0.element.0) - Int($0.element.1)) }.max() ?? 0
        let samples = differences.prefix(8).map { "\($0.offset):\($0.element.0)->\($0.element.1)" }.joined(separator: ", ")
        // ImageRenderer/Metal can round the same gradient one 8-bit level differently.
        // Preserve exact geometry/coverage and reject any larger color variation.
        XCTAssertEqual(a.count, b.count, file: file, line: line)
        XCTAssertTrue(stride(from: 3, to: min(a.count, b.count), by: 4).allSatisfy { a[$0] == b[$0] },
            "Raster alpha coverage changed", file: file, line: line)
        XCTAssertLessThanOrEqual(maximum, 1, "Raster differs in \(differences.count) channels: \(samples)", file: file, line: line)
    }

    @MainActor
    func testBadgePlushAndClayForeheadPixelsAreDeterministic() throws {
        let plain = BearPose()
        var marked = plain; marked.badge = .minecraft
        func plush(_ pose: BearPose) -> some View {
            Canvas { context, _ in BearFaceRig.drawPlush(context, pose) }
        }
        let a = try badgeRaster(plush(plain))
        let b = try badgeRaster(plush(marked))
        XCTAssertGreaterThan(foreheadDelta(a, b), 300)
        assertRasterEqual(b, try badgeRaster(plush(marked)))
        var cleared = marked; cleared.badge = nil
        assertRasterEqual(a, try badgeRaster(plush(cleared)))
        let clayA = try badgeRaster(ClayBearStill(pose: plain))
        let clayB = try badgeRaster(ClayBearStill(pose: marked))
        XCTAssertGreaterThan(foreheadDelta(clayA, clayB), 300)
        assertRasterEqual(clayB, try badgeRaster(ClayBearStill(pose: marked)))
        assertRasterEqual(clayA, try badgeRaster(ClayBearStill(pose: cleared)))
    }

    @MainActor
    func testStillFrameAndFloatingBearPreserveExplicitAndEnvironmentBadge() throws {
        let plain = BearFaceFrame(expression: "idle", time: 0.5)
        let marked = BearFaceFrame(expression: "idle", time: 0.5, badge: .minecraft)
        let a = try badgeRaster(plain)
        let b = try badgeRaster(marked)
        XCTAssertGreaterThan(foreheadDelta(a, b), 300)
        assertRasterEqual(b, try badgeRaster(plain.environment(\.bearForeheadBadge, .minecraft)))
        assertRasterEqual(b, try badgeRaster(marked.environment(\.bearForeheadBadge,
            BearForeheadBadge(symbol: "A"))))
        let floatingPlain = FloatingBear(expression: "idle", mode: .quiet, renderer: .plush, still: 0.5)
        let floatingBadge = FloatingBear(expression: "idle", mode: .quiet, renderer: .plush, still: 0.5, badge: .minecraft)
        XCTAssertNotEqual(try badgeRaster(floatingPlain), try badgeRaster(floatingBadge))
    }

    @MainActor
    func testClayTintMatchesAdditiveBrightness() throws {
        var tint = BearForm.Tint(); tint.brightness = 0.7
        let filtered = try badgeRaster(Canvas { context, _ in
            var stage = context
            BearFaceRig.addTint(&stage, tint, clay: true)
            stage.fill(Path(CGRect(x: 160, y: 110, width: 40, height: 40)), with: .color(.gray))
        })
        let reference = try badgeRaster(Canvas { context, _ in
            var stage = context; stage.addFilter(.brightness(-0.3))
            stage.fill(Path(CGRect(x: 160, y: 110, width: 40, height: 40)), with: .color(.gray))
        })
        XCTAssertEqual(filtered, reference)
    }

    @MainActor
    func testClayBadgeIsClippedByRaisedPaw() throws {
        var pose = BearPose(); pose.badge = .minecraft
        func overlay(_ pose: BearPose) -> some View {
            Canvas { context, _ in BearFaceRig.drawOverlay(context, pose) }
        }
        let visible = try badgeRaster(overlay(pose))
        pose.paw = 1; pose.pawX = 0; pose.pawY = -144
        let hidden = try badgeRaster(overlay(pose))
        pose.badge = nil
        let empty = try badgeRaster(overlay(pose))
        XCTAssertGreaterThan(foreheadDelta(visible, empty), 300)
        XCTAssertEqual(hidden, empty)
        // A yawed paw centered to the left of the medallion hides only that side.
        pose.badge = .minecraft; pose.yaw = 0.4; pose.pawX = 31
        let partial = try badgeRaster(overlay(pose))
        pose.paw = 0
        let unoccluded = try badgeRaster(overlay(pose))
        XCTAssertNotEqual(partial, unoccluded)
        XCTAssertNotEqual(partial, empty)
    }
}

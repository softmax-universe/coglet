import XCTest
@testable import BearKit

final class BearKitTests: XCTestCase {
    private func asset(_ name: String) -> URL { BearKitResources.folder.appendingPathComponent(name) }

    func testBundledAssetsAndEveryBehaviorAndScheme() throws {
        let bear = try BearModel(url: asset("07-bramble.bear"))
        let props = try BearProps(url: asset("props.bear"))
        let behaviors = try BearBehaviors(url: asset("behaviors.json"))
        let schemes = try BearSchemes(url: asset("schemes.json"))
        XCTAssertEqual(bear.number, 7)
        XCTAssertEqual(bear.name, "Bramble")
        XCTAssertFalse(bear.vertices.isEmpty)
        XCTAssertFalse(bear.texture.isEmpty)
        XCTAssertFalse(props.vertices.isEmpty)
        XCTAssertEqual(behaviors.all.count, 97)
        XCTAssertEqual(Set(behaviors.all.map(\.name)).count, 97)
        let names = Set(behaviors.all.map(\.name))
        for behavior in behaviors.all {
            XCTAssertTrue(behaviors.has(behavior.name), behavior.name)
            let resolved = behaviors.find(behavior.name, bear: bear.number)
            XCTAssertTrue(names.contains(resolved.name), behavior.name)
            let expected = behaviors.f.signatures[behavior.name]?[String(bear.number)] ?? behavior.name
            XCTAssertEqual(resolved.name, expected)
            if let next = behavior.next { XCTAssertTrue(behaviors.has(next), next) }
            for step in behavior.steps ?? [] { XCTAssertTrue(behaviors.has(step.name), step.name) }
        }
        for (alias, target) in behaviors.f.aliases {
            XCTAssertTrue(behaviors.has(target), alias)
            XCTAssertEqual(behaviors.find(alias, bear: 7).name, behaviors.find(target, bear: 7).name)
        }
        XCTAssertEqual(schemes.all.count, 8)
        XCTAssertEqual(Set(schemes.all.map(\.name)).count, 8)
        for scheme in schemes.all {
            XCTAssertEqual(schemes[scheme.name]?.name, scheme.name)
            let palette = Palette(bear.h, scheme)
            XCTAssertEqual(palette.colors.count, bear.h.roles.count)
            XCTAssertTrue(palette.colors.allSatisfy { $0.x.isFinite && $0.y.isFinite && $0.z.isFinite })
        }
        XCTAssertNil(schemes["not-a-scheme"])
        XCTAssertEqual(behaviors.find("not-a-behavior", bear: 7).name, "idle")
    }

    func testLoopingBehaviorPlayedOnceEndsAndBaseResumes() throws {
        let bear = try BearModel(url: asset("07-bramble.bear"))
        let behaviors = try BearBehaviors(url: asset("behaviors.json"))
        func player() -> BearPlayer {
            BearPlayer(behaviors, points: bear.h.points, num: bear.number, skip: Set(bear.h.skipProps))
        }
        let played = player(), idle = player()
        let happy = behaviors.find("happy", bear: bear.number)
        XCTAssertTrue(happy.loop)
        func advance(_ seconds: Double) {
            for _ in 0..<Int(seconds / BearPlayer.dt) { played.stepOnce(); idle.stepOnce() }
        }
        played.play("happy")
        advance(happy.length - 0.1)
        XCTAssertEqual(played.playing, happy.name)
        advance(0.2)
        XCTAssertNil(played.playing)
        advance(10)
        XCTAssertEqual(played.baseName, "idle")
        for (value, expected) in zip(played.values, idle.values) {
            XCTAssertEqual(value, expected, accuracy: 0.01)
        }
    }

    func testDamagedFilesThrow() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("damaged.bear")
        let good = try Data(contentsOf: asset("07-bramble.bear"))
        var badMagic = good; badMagic[0] = 0
        var badPayload = good
        badPayload.replaceSubrange(16..<badPayload.count, with: repeatElement(UInt8(0), count: badPayload.count - 16))
        for data in [Data(), Data(good.prefix(16)), Data(good.dropLast()), badMagic, badPayload] {
            try data.write(to: url)
            XCTAssertThrowsError(try BearModel(url: url))
            XCTAssertThrowsError(try BearProps(url: url))
        }
        try Data("{".utf8).write(to: url)
        XCTAssertThrowsError(try BearBehaviors(url: url))
        XCTAssertThrowsError(try BearSchemes(url: url))
    }
}

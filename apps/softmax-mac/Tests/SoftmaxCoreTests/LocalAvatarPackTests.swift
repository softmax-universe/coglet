import XCTest
import FaceMac
@testable import SoftmaxCore

final class LocalAvatarPackTests: XCTestCase {
    private let bundled = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .appendingPathComponent("../../BearKit/Assets").standardizedFileURL
    private var root: URL!
    private var source: URL { root.appendingPathComponent("export") }
    private var parent: URL { root.appendingPathComponent("private") }
    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: bundled.appendingPathComponent("01-biscuit.bear"),
                                         to: source.appendingPathComponent("biscuit.bear"))
        try Data(Self.manifest.utf8).write(to: source.appendingPathComponent("pack.json"))
    }
    override func tearDownWithError() throws { try FileManager.default.removeItem(at: root) }
    private static let manifest = """
    {"version":1,"id":"local","avatars":[{"id":"biscuit","file":"biscuit.bear","profile":"bearkit-1"}],
    "styles":[],"colors":[{"id":"sea","roles":{"main":"#557e90"}}],
    "behaviors":[{"id":"nod","length":1,"loop":false,"keys":{"h_pitch":[[0,0],[0.5,8],[1,0]]}}],
    "outfits":[],"choice":{"avatar":"biscuit","style":"original","colors":"sea","behavior":"nod","outfit":"none"}}
    """
    func testSnapshotBindingSavedChoiceAndReaderTeardown() throws {
        var pack: LocalAvatarPack? = try LocalAvatarPack.importing(directory: source, bundled: bundled, parent: parent)
        let directory = try XCTUnwrap(pack).directory
        let saved = try XCTUnwrap(pack).selection
        let suite = "LocalAvatarPackTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let prefs = LocalAvatarPackPreferences(defaults: defaults)
        prefs.selection = saved
        XCTAssertEqual(prefs.selection, saved)
        // Mutation/removal of the exported source cannot alter the retained choice.
        try FileManager.default.removeItem(at: source)
        var resources = try XCTUnwrap(pack?.resources(bundled: bundled)) as LocalAvatarPack.Resources?
        let folder = try XCTUnwrap(resources).binding.folder
        XCTAssertEqual(resources?.binding.scheme, "pack:sea")
        XCTAssertEqual(resources?.binding.behavior, "pack:nod")
        XCTAssertEqual(resources?.binding.loops, false)
        XCTAssertEqual(try Data(contentsOf: folder.appendingPathComponent("01-biscuit.bear")),
                       try Data(contentsOf: bundled.appendingPathComponent("01-biscuit.bear")))
        var reader: LocalAvatarPack? = pack
        pack?.retire()
        pack = nil
        XCTAssertTrue(FileManager.default.fileExists(atPath: directory.path))
        XCTAssertNotNil(reader)
        reader = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.path))
        resources = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
        XCTAssertEqual(prefs.selection, saved, "cleanup never rewrites saved components")
    }
    func testMissingSavedComponentsAndAvatar() throws {
        let pack = try LocalAvatarPack.importing(directory: source, bundled: bundled, parent: parent)
        var selection = pack.selection
        selection.choice = .init(avatar: "biscuit", style: "missing", colors: "missing", behavior: "missing", outfit: "missing")
        let restored = LocalAvatarPack(selection: selection, parent: parent)
        let resources = try XCTUnwrap(restored.resources(bundled: bundled))
        XCTAssertEqual(resources.binding.scheme, "original")
        XCTAssertEqual(resources.binding.behavior, "idle")
        XCTAssertEqual(resources.binding.style, "original")
        XCTAssertNil(resources.binding.outfit)
        selection.choice.avatar = "missing"
        XCTAssertNil(try LocalAvatarPack(selection: selection, parent: parent).resources(bundled: bundled))
        XCTAssertEqual(restored.selection.choice.colors, "missing")
    }
    func testRefusalPreservesPreviousSnapshotAndPreferences() throws {
        let pack = try LocalAvatarPack.importing(directory: source, bundled: bundled, parent: parent)
        let original = try Data(contentsOf: pack.directory.appendingPathComponent("pack.json"))
        try Data("foreign geometry".utf8).write(to: source.appendingPathComponent("biscuit.bear"))
        XCTAssertThrowsError(try LocalAvatarPack.importing(directory: source, bundled: bundled, parent: parent))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: parent.path), [pack.selection.id.uuidString])
        XCTAssertEqual(try Data(contentsOf: pack.directory.appendingPathComponent("pack.json")), original)
        XCTAssertNotNil(try pack.resources(bundled: bundled))
    }
}

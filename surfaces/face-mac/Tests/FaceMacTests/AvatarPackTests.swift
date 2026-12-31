import XCTest
@testable import FaceMac

final class AvatarPackTests: XCTestCase {
    private let bundled = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().appendingPathComponent("../../../../apps/softmax-mac/BearKit/Assets")
        .standardizedFileURL
    private var root: URL!
    private var pack: URL { root.appendingPathComponent("pack") }
    private var bound: URL { root.appendingPathComponent("bound") }

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: pack, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: bundled.appendingPathComponent("01-biscuit.bear"),
                                         to: pack.appendingPathComponent("biscuit.bear"))
        try write(manifest())
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: root) }

    private func manifest() -> String {
        """
        {"version":1,"id":"coastal",
         "avatars":[{"id":"biscuit","file":"biscuit.bear","profile":"bearkit-1"}],
         "styles":[{"id":"soft","kind":"clay"}],
         "colors":[{"id":"sea","roles":{"main":"#557e90"}}],
         "behaviors":[{"id":"nod","length":2,"loop":false,"keys":{"h_pitch":[[0,0],[0.5,8],[2,0]]}}],
         "outfits":[{"id":"scarf","point":"chest","role":"outfit","vertices":[[-0.3,0,0.1],[0.3,0,0.1],[0,0,-0.3]],
           "triangles":[[0,1,2]],"fits":{"biscuit":{"offset":[0,-0.06,0],"scale":[1,1,1]}}}],
         "choice":{"avatar":"biscuit","style":"soft","colors":"sea","behavior":"nod","outfit":"scarf"}}
        """
    }

    private func write(_ text: String) throws {
        try Data(text.utf8).write(to: pack.appendingPathComponent("pack.json"))
    }

    private func list(_ file: String, _ key: String) throws -> [[String: Any]] {
        let data = try Data(contentsOf: bound.appendingPathComponent(file))
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        return try XCTUnwrap(root[key] as? [[String: Any]])
    }

    func testBindsSavedChoiceToBearKitLayout() throws {
        let loaded = try AvatarPack(directory: pack, bundled: bundled)
        let binding = try XCTUnwrap(try loaded.bind(into: bound))
        XCTAssertEqual(binding.bear, 1)
        XCTAssertEqual(binding.scheme, "pack:sea")
        XCTAssertEqual(binding.behavior, "pack:nod")
        XCTAssertFalse(binding.loops)
        XCTAssertEqual(binding.style, "clay")
        XCTAssertEqual(binding.outfit?.offset, [0, -0.06, 0])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: bound.path).sorted(),
                       ["01-biscuit.bear", "behaviors.json", "props.bear", "schemes.json"])
        let scheme = try XCTUnwrap(try list("schemes.json", "schemes").last)
        let colors = try XCTUnwrap(scheme["colors"] as? [String: String])
        XCTAssertEqual(colors["main"], "#557e90")
        XCTAssertEqual(colors.count, 23, "roles the sheet leaves out keep the avatar's colors")
        XCTAssertEqual(try list("behaviors.json", "behaviors").last?["name"] as? String, "pack:nod")
        let original = try snapshot(bound)
        XCTAssertThrowsError(try loaded.bind(into: bound), "never overwrites")
        XCTAssertEqual(try snapshot(bound), original, "a repeated bind must preserve the valid binding")
    }

    private func snapshot(_ directory: URL) throws -> [String: Data] {
        var contents: [String: Data] = [:]
        for name in try FileManager.default.contentsOfDirectory(atPath: directory.path) {
            contents[name] = try Data(contentsOf: directory.appendingPathComponent(name))
        }
        return contents
    }

    func testRefusesExistingDestinationsWithoutChangingThem() throws {
        let loaded = try AvatarPack(directory: pack, bundled: bundled)
        let files = FileManager.default
        try files.createDirectory(at: bound, withIntermediateDirectories: false)
        XCTAssertThrowsError(try loaded.bind(into: bound))
        XCTAssertEqual(try snapshot(bound), [:], "even an empty existing folder is not ours")
        let sentinel = bound.appendingPathComponent("unrelated.txt")
        try Data("keep me".utf8).write(to: sentinel)
        let original = try snapshot(bound)
        XCTAssertThrowsError(try loaded.bind(into: bound))
        XCTAssertEqual(try snapshot(bound), original)

        let link = root.appendingPathComponent("link")
        try files.createSymbolicLink(at: link, withDestinationURL: bound)
        XCTAssertThrowsError(try loaded.bind(into: link))
        XCTAssertEqual(try files.destinationOfSymbolicLink(atPath: link.path), bound.path)
        XCTAssertEqual(try snapshot(bound), original)

        XCTAssertThrowsError(try loaded.bind(into: sentinel))
        XCTAssertEqual(try snapshot(bound), original, "an existing file must also survive")
        let dangling = root.appendingPathComponent("dangling")
        let missing = root.appendingPathComponent("missing")
        try files.createSymbolicLink(at: dangling, withDestinationURL: missing)
        XCTAssertThrowsError(try loaded.bind(into: dangling))
        XCTAssertEqual(try files.destinationOfSymbolicLink(atPath: dangling.path), missing.path)
        XCTAssertFalse(files.fileExists(atPath: missing.path))
    }

    func testCleansUpOnlyNewDirectoryOnBindingFailure() throws {
        let files = FileManager.default
        let incomplete = root.appendingPathComponent("incomplete-bundle")
        try files.copyItem(at: bundled, to: incomplete)
        try files.removeItem(at: incomplete.appendingPathComponent("props.bear"))
        let loaded = try AvatarPack(directory: pack, bundled: incomplete)
        XCTAssertThrowsError(try loaded.bind(into: bound))
        XCTAssertFalse(files.fileExists(atPath: bound.path), "remove our partial output on copy failure")
    }

    func testMissingPartsFallBackAndMissingAvatarKeepsBundledFace() throws {
        let loaded = try AvatarPack(directory: pack, bundled: bundled)
        XCTAssertNil(try loaded.bind(.init(avatar: "gone"), into: bound))
        XCTAssertFalse(FileManager.default.fileExists(atPath: bound.path))
        let saved = AvatarPack.Choice(avatar: "biscuit", style: "gone", colors: "gone", behavior: "gone", outfit: "gone")
        let binding = try XCTUnwrap(try loaded.bind(saved, into: bound))
        XCTAssertEqual([binding.scheme, binding.behavior, binding.style], ["original", "idle", "original"])
        XCTAssertNil(binding.outfit)
        XCTAssertEqual(try Data(contentsOf: bound.appendingPathComponent("schemes.json")),
                       try Data(contentsOf: bundled.appendingPathComponent("schemes.json")))
    }

    func testRefusesHostileManifests() throws {
        let changes = [
            ("\"version\":1", "\"version\":2"),
            ("\"version\":1", "\"version\":true"),
            ("\"version\":1", "\"version\":1,\"version\":1"),
            ("\"id\":\"coastal\"", "\"id\":\"../up\""),
            ("biscuit.bear", "../biscuit.bear"),
            ("#557e90", "http://example.invalid"),
            ("\"h_pitch\"", "\"script\""),
            ("[0.5,8]", "[0.5,900]"),
            ("[[0,1,2]]", "[[0,1,3]]"),
            ("\"colors\":\"sea\"", "\"colors\":\"gone\""),
            ("\"styles\":[", "\"styles\":[" + String(repeating: "[", count: 10_000))
        ]
        for (old, new) in changes {
            let text = manifest().replacingOccurrences(of: old, with: new)
            XCTAssertNotEqual(text, manifest(), old)
            try write(text)
            XCTAssertThrowsError(try AvatarPack(directory: pack, bundled: bundled), String(new.prefix(40)))
        }
    }

    func testRefusesForeignGeometryExtraFilesAndLinks() throws {
        let bear = pack.appendingPathComponent("biscuit.bear")
        var bytes = try Data(contentsOf: bear)
        bytes[bytes.count - 1] ^= 1
        try bytes.write(to: bear)
        XCTAssertThrowsError(try AvatarPack(directory: pack, bundled: bundled))
        try FileManager.default.removeItem(at: bear)
        try FileManager.default.createSymbolicLink(at: bear, withDestinationURL: bundled.appendingPathComponent("01-biscuit.bear"))
        XCTAssertThrowsError(try AvatarPack(directory: pack, bundled: bundled))
        try FileManager.default.removeItem(at: bear)
        try FileManager.default.copyItem(at: bundled.appendingPathComponent("01-biscuit.bear"), to: bear)
        XCTAssertNoThrow(try AvatarPack(directory: pack, bundled: bundled))
        try Data().write(to: pack.appendingPathComponent("extra.js"))
        XCTAssertThrowsError(try AvatarPack(directory: pack, bundled: bundled))
    }
}

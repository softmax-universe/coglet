import CryptoKit
import XCTest
@testable import BearKit

/// Asset qualification only: no Metal device, app picker or renderer is created.
final class ModelCatalogTests: XCTestCase {
    private let names = ["biscuit", "mochi", "purl", "pebble", "pop", "nimbus", "bramble", "cocoa", "fig", "luna"]
    // Pins from staging commit 0e3554e8767b6d642ebbd0161a660c993fc5135f.
    private let hashes = [
        "1b97e2a09bd9112686a7445f3ff2c4a844736a564ed01b19643eb71d2993b7b5",
        "ae74be12adcc750ec18a9038d442bc965cfcaea97c50b9a76e6bf0387bc8a95e",
        "c5532eb9774e7edbc4e2c34a7ee266c00a6c5d4cd46026ca3f7fa76364fa7751",
        "d5e611dee6e00789d504bb6e37aa38cbf72be307eef16f4cc808a285d5f520ea",
        "d88d32cb198085d3590296d343ad3d54f333b686429839ea1d0751be6115767a",
        "edb53e73a12fcc86fa43f1766a0dca8f7f94bb1b8d689b95ac2480fdddf2c837",
        "3ae24554a400ac5ac8438a17f8c8199a0520eb85cc17d6a9df181089b3b6729e",
        "1eefdfe1853a250d95b458fb112563df461f65cd1f154b6e092d972110cfe09a",
        "4f50e4c700a2ec84032f9e13286a0d02799df8dcb31446361e0ba3b09b82b207",
        "7a3a63bf376cabc7bfd381f709f0c032dbf5db7001a635ddab9ade543978d1ad"
    ]

    func testTenDistinctModelsAndEightIndependentPalettes() throws {
        let folder = BearKitResources.folder
        let files = names.enumerated().map { String(format: "%02d-%@.bear", $0.offset + 1, $0.element) }
        let bundled = try FileManager.default.contentsOfDirectory(atPath: folder.path)
            .filter { $0.hasSuffix(".bear") && $0 != "props.bear" }
        XCTAssertEqual(Set(bundled), Set(files))
        let schemes = try BearSchemes(url: folder.appendingPathComponent("schemes.json"))
        let schemeNames = ["original", "tuxedo", "panda", "cocoa", "blossom", "mint", "midnight", "sunshine"]
        XCTAssertEqual(schemes.all.map(\.name), schemeNames)
        XCTAssertNil(schemes["not-a-scheme"])
        let original = try XCTUnwrap(schemes["original"])
        XCTAssertNil(original.colors, "Original must retain each model's own colors")
        var ids = Set<Int>()
        // Load one model at a time, with finite per-file and decoded-size ceilings.
        for (index, file) in files.enumerated() {
            let url = folder.appendingPathComponent(file)
            let size = try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber
            XCTAssertLessThanOrEqual(try XCTUnwrap(size).intValue, 8 << 20, file)
            let data = try Data(contentsOf: url)
            let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
            XCTAssertEqual(hash, hashes[index], file)
            let container = try Container(url: url)
            XCTAssertLessThanOrEqual(container.blobs.count, 8 << 20, file)
            let bear = try BearModel(url: url)
            XCTAssertEqual(bear.number, index + 1, file)
            XCTAssertEqual(bear.name.lowercased(), names[index], file)
            XCTAssertTrue(ids.insert(bear.number).inserted, file)
            XCTAssertGreaterThan(bear.h.verts, 0, file)
            XCTAssertLessThanOrEqual(bear.h.verts, 50_000, file)
            XCTAssertEqual(bear.vertices.count, bear.h.verts * 36, file)
            XCTAssertEqual(bear.h.nodes.count, Rig.nodeCount, file)
            XCTAssertTrue([512, 1024].contains(bear.h.tex), file)
            XCTAssertEqual(bear.texture.count, bear.h.tex * bear.h.tex * 4, file)
            XCTAssertFalse(bear.indices.isEmpty, file)
            XCTAssertEqual(bear.indices.count % 12, 0, file)
            XCTAssertEqual(bear.morphs.count, bear.h.morph.count * bear.h.morph.keys.count * 16, file)
            let ownPalette = Palette(bear.h, nil)
            for scheme in schemes.all {
                let palette = Palette(bear.h, scheme)
                XCTAssertEqual(palette.colors.count, bear.h.roles.count, "\(file): \(scheme.name)")
                XCTAssertTrue(palette.colors.allSatisfy {
                    $0.x.isFinite && $0.y.isFinite && $0.z.isFinite &&
                    $0.x >= 0 && $0.x <= 1 && $0.y >= 0 && $0.y <= 1 && $0.z >= 0 && $0.z <= 1
                })
                XCTAssertTrue(palette.ri.isFinite && palette.rp.isFinite)
                XCTAssertTrue(palette.mainLum.isFinite)
                XCTAssertEqual(palette.mono, scheme.mono ?? false)
                if scheme.name == "original" {
                    XCTAssertEqual(palette.colors, ownPalette.colors, file)
                } else {
                    let colors = try XCTUnwrap(scheme.colors)
                    let mainRole = try XCTUnwrap(bear.h.roles.firstIndex(of: "main"))
                    let main = linear(rgb(try XCTUnwrap(colors["main"])))
                    XCTAssertEqual(palette.colors[mainRole], main, "\(file): \(scheme.name)")
                    XCTAssertEqual(palette.background, linear(rgb(try XCTUnwrap(colors["bg"]))))
                }
            }
            // Applying every scheme must not mutate the model or its default/fallback palette.
            XCTAssertEqual(Palette(bear.h, nil).colors, ownPalette.colors, file)
            XCTAssertEqual(Palette(bear.h, schemes["not-a-scheme"]).colors, ownPalette.colors, file)
        }
        XCTAssertEqual(ids, Set(1...10))
    }
}

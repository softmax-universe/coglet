import Foundation
import XCTest
@testable import SoftmaxCore

final class BearAppearanceTests: XCTestCase {
    private func defaults() -> UserDefaults {
        let name = "BearAppearanceTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        // Capture only the Sendable suite name, not the defaults still used by the test.
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return defaults
    }

    func testSharedCatalogMappingAndUnknownNames() throws {
        let names = ["biscuit", "mochi", "purl", "pebble", "pop", "nimbus", "bramble", "cocoa", "fig", "luna"]
        XCTAssertEqual(Array(BearCatalog.bears.dropFirst()).map(\.id), names)
        XCTAssertEqual(BearAppearance(avatar: "classic", colors: "original").catalogBear, "biscuit")
        let look = try JSONDecoder().decode(BearAppearance.self, from: Data(
            #"{"avatar":"future-bear","colors":"future-colors","outfit":"space-suit","future":42}"#.utf8))
        XCTAssertEqual(look.catalogBear, "future-bear")
        XCTAssertEqual(try JSONDecoder().decode(BearAppearance.self, from: JSONEncoder().encode(look)), look)
        XCTAssertEqual(BearPreferences.resolve(look.catalogBear, offered: BearCatalog.bears, fallback: "classic"), "classic")
        XCTAssertEqual(look.outfit, "space-suit")
    }

    func testNoLocalChoiceReceivesWebChoiceAndLaterWebChange() {
        let defaults = defaults()
        let cache = BearAppearanceCache(defaults: defaults)
        let preferences = BearPreferences(defaults: defaults)
        XCTAssertFalse(cache.hasLocalChoice)
        XCTAssertTrue(cache.receive(.init(avatar: "mochi", colors: "tuxedo", outfit: "hat")))
        XCTAssertEqual(preferences.bear, "mochi")
        XCTAssertEqual(preferences.scheme, "tuxedo")
        XCTAssertFalse(cache.hasLocalChoice, "A downloaded choice must not masquerade as a local edit")
        XCTAssertTrue(cache.receive(.init(avatar: "luna", colors: "midnight")))
        XCTAssertEqual(preferences.bear, "luna")
    }

    func testFirstSyncKeepsExplicitLocalIncludingDefaults() {
        for bear in ["classic", "cocoa"] {
            let defaults = defaults()
            let preferences = BearPreferences(defaults: defaults)
            preferences.bear = bear
            preferences.scheme = "original"
            let cache = BearAppearanceCache(defaults: defaults)
            XCTAssertTrue(cache.hasLocalChoice)
            XCTAssertFalse(cache.receive(.init(avatar: "mochi", colors: "panda")))
            XCTAssertEqual(preferences.bear, bear)
            XCTAssertEqual(preferences.scheme, "original")
        }
    }

    func testLocalEditWinsOverInFlightReadAndFailedOrUnsupportedSave() {
        let defaults = defaults()
        let cache = BearAppearanceCache(defaults: defaults)
        let preferences = BearPreferences(defaults: defaults)
        XCTAssertTrue(cache.receive(.init(avatar: "mochi", colors: "panda")))
        cache.choseLocally()
        preferences.bear = "nimbus"
        // No save endpoint is attempted on the older contract. Failure cannot roll back.
        XCTAssertFalse(cache.receive(.init(avatar: "luna", colors: "original")))
        XCTAssertEqual(preferences.bear, "nimbus")
        XCTAssertTrue(BearAppearanceCache(defaults: defaults).hasLocalChoice)
    }

    func testOfflineRestartAndUnknownOutfitPreservation() {
        let defaults = defaults()
        let look = BearAppearance(avatar: "future-bear", colors: "future-colors", outfit: "future-outfit")
        XCTAssertTrue(BearAppearanceCache(defaults: defaults).receive(look))
        // Offline/failed GET means no receive; reconstruct from the last successful cache.
        let cache = BearAppearanceCache(defaults: defaults)
        XCTAssertEqual(cache.saved, look)
        XCTAssertEqual(BearPreferences(defaults: defaults).bear, "future-bear")
        XCTAssertEqual(BearPreferences(defaults: defaults).scheme, "future-colors")
        cache.choseLocally()
        BearPreferences(defaults: defaults).scheme = "mint"
        XCTAssertEqual(cache.saved?.outfit, "future-outfit")
        XCTAssertEqual(BearPreferences(defaults: defaults).bear, "future-bear")
    }
}

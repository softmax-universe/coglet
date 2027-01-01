import Foundation
import XCTest
@testable import SoftmaxCore

final class BearAppearanceSyncTests: XCTestCase {
    private func storage() -> UserDefaults {
        let name = "BearAppearanceSyncTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return UserDefaults(suiteName: name)!
    }
    private func look(_ revision: UInt64, explicit: Bool = true, avatar: String = "mochi") -> BearAppearance {
        var appearance = BearAppearance(avatar: avatar, colors: "mint", outfit: "future-coat")
        appearance.revision = revision
        appearance.explicit = explicit
        return appearance
    }
    func testSaveReadRoundTripAndPartialChangeKeepsUnknownParts() throws {
        let d = storage()
        let state = BearAppearanceSync(defaults: d), preferences = BearPreferences(defaults: d)
        state.bind(owner: "a")
        XCTAssertNil(state.read(look(4), owner: "a", generation: state.generation))
        preferences.scheme = "panda"
        preferences.appearanceCache.choseLocally()
        state.choose(bear: false)
        let change = try XCTUnwrap(state.read(look(4), owner: "a", generation: state.generation))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(change)) as? [String: Any])
        XCTAssertEqual(json["if_revision"] as? Int, 4)
        XCTAssertEqual(json["colors"] as? String, "panda")
        XCTAssertNil(json["avatar"])
        XCTAssertNil(json["outfit"])
        var saved = look(5); saved.colors = "panda"
        state.finish(saved, conflict: false, owner: "a", generation: state.generation)
        XCTAssertFalse(state.hasPendingChoice)
        XCTAssertFalse(preferences.appearanceCache.hasLocalChoice)
        XCTAssertEqual(preferences.appearanceCache.saved, saved)
        let restarted = BearAppearanceSync(defaults: d)
        XCTAssertNil(restarted.read(look(6, avatar: "luna"), owner: "a", generation: restarted.generation))
        XCTAssertEqual(preferences.bear, "luna")
        XCTAssertEqual(preferences.appearanceCache.saved?.outfit, "future-coat")
    }
    func testColorsOnlyEditBeforeFirstBindDoesNotPromoteDownloadedBear() throws {
        let d = storage()
        let p = BearPreferences(defaults: d), sync = BearAppearanceSync(defaults: d)
        let remote = look(0, explicit: false)
        XCTAssertTrue(p.appearanceCache.receive(remote))
        p.scheme = "panda"
        p.appearanceCache.choseLocally()
        sync.choose(bear: false)
        sync.bind(owner: "a")
        let change = try XCTUnwrap(sync.read(remote, owner: "a", generation: sync.generation))
        XCTAssertEqual(change.colors, "panda")
        XCTAssertNil(change.avatar, "downloaded bear was never a local choice")
    }

    func testLegacyExplicitBearSurvivesColorsEditBeforeFirstBindAndRestart() throws {
        for bear in ["nimbus", "classic"] {
            let d = storage()
            // Use one isolated store for all participants; no live preferences.
            let preferences = BearPreferences(defaults: d)
            preferences.bear = bear
            XCTAssertNil(preferences.appearanceCache.saved)
            preferences.scheme = "panda"
            preferences.appearanceCache.choseLocally()
            BearAppearanceSync(defaults: d).choose(bear: false)
            let sync = BearAppearanceSync(defaults: d)
            sync.bind(owner: "a")
            let change = try XCTUnwrap(sync.read(look(0, explicit: false), owner: "a", generation: sync.generation))
            XCTAssertEqual(change.avatar, bear)
            XCTAssertEqual(change.colors, "panda")
            var saved = look(1, avatar: bear); saved.colors = "panda"
            sync.finish(saved, conflict: false, owner: "a", generation: sync.generation)
            XCTAssertEqual(preferences.bear, bear, "Babybear must not come back as Biscuit")
            XCTAssertEqual(preferences.scheme, "panda")
            XCTAssertFalse(sync.hasPendingChoice)
            XCTAssertFalse(preferences.appearanceCache.hasLocalChoice)
        }
    }

    func testEarlierPickOverADownloadedLookSurvivesAColorsEdit() throws {
        let d = storage(), remote = look(0, explicit: false)
        let p = BearPreferences(defaults: d), sync = BearAppearanceSync(defaults: d)
        XCTAssertTrue(p.appearanceCache.receive(remote))
        p.bear = "nimbus"
        p.appearanceCache.choseLocally()
        p.scheme = "panda"
        sync.choose(bear: false)
        sync.bind(owner: "a")
        let change = try XCTUnwrap(sync.read(remote, owner: "a", generation: sync.generation))
        XCTAssertEqual(change.avatar, "nimbus")
        XCTAssertEqual(change.colors, "panda")
    }

    func testLegacyExplicitColorsSurviveBearEditBeforeFirstBind() throws {
        let d = storage(), remote = look(0, explicit: false)
        let p = BearPreferences(defaults: d), sync = BearAppearanceSync(defaults: d)
        p.scheme = "original"
        p.bear = "nimbus"
        p.appearanceCache.choseLocally()
        sync.choose(bear: true)
        sync.bind(owner: "a")
        let change = try XCTUnwrap(sync.read(remote, owner: "a", generation: sync.generation))
        XCTAssertEqual(change.avatar, "nimbus")
        XCTAssertEqual(change.colors, "original")
    }

    func testMigratedBearAndNewColorsDoNotOverwriteExplicitRemote() {
        let d = storage()
        let preferences = BearPreferences(defaults: d), sync = BearAppearanceSync(defaults: d)
        preferences.bear = "nimbus"
        preferences.scheme = "panda"
        sync.choose(bear: false)
        sync.bind(owner: "a")
        XCTAssertNil(sync.read(look(2), owner: "a", generation: sync.generation))
        XCTAssertTrue(sync.hasPendingChoice)
        XCTAssertEqual(preferences.bear, "nimbus")
        XCTAssertEqual(preferences.scheme, "panda")
    }

    func testFirstSyncNeverOverwritesTwoExplicitChoicesIncludingDefaults() {
        let d = storage()
        let p = BearPreferences(defaults: d), sync = BearAppearanceSync(defaults: d)
        p.bear = "classic"; p.scheme = "original"
        sync.bind(owner: "a")
        XCTAssertNil(sync.read(look(0), owner: "a", generation: sync.generation))
        XCTAssertEqual(p.bear, "classic")
        XCTAssertTrue(sync.hasPendingChoice)
        sync.choose(bear: true)
        XCTAssertEqual(sync.read(look(0), owner: "a", generation: sync.generation)?.avatar, "classic")
    }
    func testUnchosenDefaultsNeverUploadButExplicitDefaultsDo() {
        let d = storage()
        let s = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        s.bind(owner: "a")
        XCTAssertNil(s.read(look(0, explicit: false), owner: "a", generation: s.generation))
        p.scheme = "original"; s.choose(bear: false)
        XCTAssertEqual(s.read(look(0, explicit: false), owner: "a", generation: s.generation)?.colors, "original")
    }
    func testStaleWriteBlocksRetryUntilAnotherExplicitEdit() {
        let d = storage()
        let sync = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        sync.bind(owner: "a")
        _ = sync.read(look(1), owner: "a", generation: sync.generation)
        p.scheme = "panda"; sync.choose(bear: false)
        XCTAssertNotNil(sync.read(look(1), owner: "a", generation: sync.generation))
        XCTAssertTrue(sync.hasPushableChoice, "an unanswered write is retried")
        sync.finish(look(2), conflict: true, owner: "a", generation: sync.generation)
        XCTAssertNil(sync.read(look(2), owner: "a", generation: sync.generation))
        XCTAssertEqual(p.scheme, "panda")
        XCTAssertTrue(sync.hasPendingChoice)
        XCTAssertFalse(sync.hasPushableChoice, "a conflict does not spin retries")
        sync.choose(bear: false)
        XCTAssertTrue(sync.hasPushableChoice)
        XCTAssertEqual(sync.read(look(2), owner: "a", generation: sync.generation)?.if_revision, 2)
        XCTAssertNil(sync.read(look(3), owner: "a", generation: sync.generation))
    }
    func testSaveReplyAfterAnotherEditKeepsItPendingAndSavesItNext() throws {
        for sameField in [false, true] {
            let d = storage()
            let sync = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
            sync.bind(owner: "a")
            _ = sync.read(look(4), owner: "a", generation: sync.generation)
            p.bear = "nimbus"; sync.choose(bear: true)
            let sent = sync.generation
            XCTAssertNotNil(sync.read(look(4), owner: "a", generation: sent))
            if sameField { p.bear = "luna"; sync.choose(bear: true) }
            else { p.scheme = "panda"; sync.choose(bear: false) }
            sync.finish(look(5, avatar: "nimbus"), conflict: false, owner: "a", generation: sent)
            XCTAssertTrue(sync.hasPendingChoice)
            XCTAssertEqual(p.bear, sameField ? "luna" : "nimbus", "the reply must not replace a newer pick")
            let next = try XCTUnwrap(sync.read(look(5, avatar: "nimbus"), owner: "a", generation: sync.generation))
            XCTAssertEqual(next.if_revision, 5)
            XCTAssertEqual(next.avatar, sameField ? "luna" : nil)
            XCTAssertEqual(next.colors, sameField ? nil : "panda")
            var saved = look(6, avatar: p.bear ?? ""); saved.colors = p.scheme ?? ""
            sync.finish(saved, conflict: false, owner: "a", generation: sync.generation)
            XCTAssertFalse(sync.hasPendingChoice)
        }
    }

    func testLostSaveReplyIsRecognisedAfterRestartAndAccountSwitch() throws {
        let d = storage()
        let sync = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        sync.bind(owner: "a")
        _ = sync.read(look(4), owner: "a", generation: sync.generation)
        p.bear = "nimbus"; sync.choose(bear: true)
        XCTAssertNotNil(sync.read(look(4), owner: "a", generation: sync.generation))
        p.scheme = "panda"; sync.choose(bear: false)
        sync.bind(owner: "b")
        let restarted = BearAppearanceSync(defaults: d)
        restarted.bind(owner: "a")
        let next = try XCTUnwrap(restarted.read(look(5, avatar: "nimbus"), owner: "a", generation: restarted.generation))
        XCTAssertEqual(next.if_revision, 5)
        XCTAssertNil(next.avatar)
        XCTAssertEqual(next.colors, "panda")
        // Another writer's value at the next revision is still a conflict.
        XCTAssertNil(restarted.read(look(6, avatar: "luna"), owner: "a", generation: restarted.generation))
        XCTAssertTrue(restarted.hasPendingChoice)
        XCTAssertEqual(p.scheme, "panda")
    }

    func testLostReplyToTheFirstSaveDoesNotStopLaterDownloads() {
        let d = storage()
        let sync = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        p.bear = "nimbus"; sync.choose(bear: true); sync.bind(owner: "a")
        XCTAssertNotNil(sync.read(look(0, explicit: false), owner: "a", generation: sync.generation))
        XCTAssertNil(sync.read(look(1, avatar: "nimbus"), owner: "a", generation: sync.generation))
        XCTAssertFalse(sync.hasPendingChoice)
        XCTAssertFalse(p.appearanceCache.hasLocalChoice)
        _ = sync.read(look(2, avatar: "luna"), owner: "a", generation: sync.generation)
        XCTAssertEqual(p.bear, "luna")
    }

    func testSavedBabybearSurvivesEchoesAndAccountSwitchButNotARemoteChange() {
        let d = storage()
        let sync = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        sync.bind(owner: "a")
        _ = sync.read(look(1), owner: "a", generation: sync.generation)
        p.bear = "classic"; sync.choose(bear: true)
        XCTAssertNotNil(sync.read(look(1), owner: "a", generation: sync.generation))
        sync.finish(look(2, avatar: "classic"), conflict: false, owner: "a", generation: sync.generation)
        _ = sync.read(look(2, avatar: "classic"), owner: "a", generation: sync.generation)
        XCTAssertEqual(p.bear, "classic")
        sync.bind(owner: "b")
        sync.bind(owner: "a")
        XCTAssertEqual(p.bear, "classic")
        _ = sync.read(look(3, avatar: "luna"), owner: "a", generation: sync.generation)
        XCTAssertEqual(p.bear, "luna")
        _ = sync.read(look(4, avatar: "classic"), owner: "a", generation: sync.generation)
        XCTAssertEqual(p.bear, "biscuit", "a remote switch to the route's classic is Biscuit")

        // The reply to a Babybear save is lost; the next read is its echo.
        p.bear = "classic"; sync.choose(bear: true)
        XCTAssertNotNil(sync.read(look(4, avatar: "classic"), owner: "a", generation: sync.generation))
        XCTAssertNil(sync.read(look(5, avatar: "classic"), owner: "a", generation: sync.generation))
        XCTAssertFalse(sync.hasPendingChoice)
        XCTAssertEqual(p.bear, "classic")
    }

    func testAccountSwitchAndLateReadOrSaveCannotCarryQueuedChoice() {
        let d = storage()
        let s = BearAppearanceSync(defaults: d), p = BearPreferences(defaults: d)
        s.bind(owner: "a")
        p.bear = "nimbus"; s.choose(bear: true)
        let old = s.generation
        s.bind(owner: "b")
        s.finish(look(1), conflict: false, owner: "a", generation: old)
        XCTAssertNil(s.read(look(1), owner: "a", generation: old))
        XCTAssertFalse(s.hasPendingChoice)
        XCTAssertNil(s.read(look(0, explicit: false), owner: "b", generation: s.generation))
        XCTAssertEqual(p.bear, "mochi")
        p.bear = "luna"; s.choose(bear: true)
        let edit = s.generation
        p.bear = "cocoa"; s.choose(bear: true)
        s.finish(look(1), conflict: false, owner: "b", generation: edit)
        XCTAssertTrue(s.hasPendingChoice)
        XCTAssertEqual(p.bear, "cocoa")
        s.bind(owner: "a")
        XCTAssertTrue(s.hasPendingChoice)
        XCTAssertEqual(p.bear, "nimbus", "Offline choice stays with its original account")
        XCTAssertNil(s.read(look(2), owner: "a", generation: s.generation))
    }
    func testOldServerAndOfflineRestartKeepPendingChoice() {
        let d = storage()
        let prefs = BearPreferences(defaults: d), s = BearAppearanceSync(defaults: d)
        prefs.bear = "nimbus"; s.choose(bear: true); s.bind(owner: "a")
        XCTAssertNil(s.read(BearAppearance(avatar: "luna", colors: "original"), owner: "a", generation: s.generation))
        XCTAssertTrue(BearAppearanceSync(defaults: d).hasPendingChoice)
        XCTAssertEqual(prefs.bear, "nimbus")
        XCTAssertNotNil(s.read(look(0, explicit: false), owner: "a", generation: s.generation))
    }
    func testAccountPartitionIgnoresTokenRotationAndRejectsMissingSubject() {
        func token(_ json: String) -> String { "header." + Data(json.utf8).base64EncodedString() + ".signature" }
        let a = BearAppearanceSync.account(token: token(#"{"iss":"issuer","sub":"a","exp":1}"#))
        XCTAssertNotNil(a)
        XCTAssertEqual(a, BearAppearanceSync.account(token: token(#"{"iss":"issuer","sub":"a","exp":2}"#)))
        XCTAssertNotEqual(a, BearAppearanceSync.account(token: token(#"{"iss":"issuer","sub":"b"}"#)))
        XCTAssertNil(BearAppearanceSync.account(token: token(#"{"iss":"issuer"}"#)))
    }
    func testDirtyAccountSwitchToCleanAccountReceivesOlderServerLook() {
        let d = storage()
        let p = BearPreferences(defaults: d), s = BearAppearanceSync(defaults: d)
        s.bind(owner: "a")
        let aRemote = BearAppearance(avatar: "mochi", colors: "mint")
        XCTAssertNil(s.read(aRemote, owner: "a", generation: s.generation))
        XCTAssertEqual(p.appearanceCache.saved, aRemote)
        p.bear = "nimbus"
        p.appearanceCache.choseLocally()
        s.choose(bear: true)
        XCTAssertTrue(p.appearanceCache.hasLocalChoice)

        s.bind(owner: "b")
        XCTAssertFalse(s.hasPendingChoice)
        XCTAssertFalse(p.appearanceCache.hasLocalChoice)
        XCTAssertNil(p.appearanceCache.saved)
        let bRemote = BearAppearance(avatar: "luna", colors: "midnight")
        XCTAssertNil(s.read(bRemote, owner: "b", generation: s.generation))
        XCTAssertEqual(p.appearanceCache.saved, bRemote)
        XCTAssertEqual(p.bear, "luna")
        XCTAssertEqual(p.scheme, "midnight")

        s.bind(owner: "a")
        XCTAssertTrue(s.hasPendingChoice)
        XCTAssertTrue(p.appearanceCache.hasLocalChoice)
        XCTAssertEqual(p.appearanceCache.saved, aRemote)
        XCTAssertEqual(p.bear, "nimbus")
        XCTAssertEqual(p.scheme, "mint")
    }
}

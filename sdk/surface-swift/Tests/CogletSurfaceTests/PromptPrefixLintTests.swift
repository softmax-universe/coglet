import XCTest
import CogletSurface

final class PromptPrefixLintTests: XCTestCase {
    private func prompt(kit: [String] = ["walk", "look"], tick: Int64 = 1) -> PlanningPrompt {
        PlanningPrompt(
            identity: "planner é", instructions: "Use the kit. Return only the fixed reply schema.",
            kit: kit, replySchema: .object([("type", .string("object")), ("required", .array([.string("steps")]))]),
            observations: .object([("tick", .integer(tick))]), events: .array([.integer(tick)]),
            goals: .array([.string("goal \(tick)")]), program: .object([("cursor", .integer(tick))])
        )
    }

    func testFirstAcceptedPrefixSetsBaselineSilently() {
        var lint = PromptPrefixLint(enabled: true)
        XCTAssertNil(lint.baselineSHA256)
        XCTAssertNil(lint.commitAcceptedRequest(system: "abc"))
        XCTAssertEqual(lint.baselineSHA256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertNil(lint.commitAcceptedRequest(system: "abc"))
    }

    func testKitChangeWarnsOnceAndOnlyLogsFixedDigests() {
        var lint = PromptPrefixLint(enabled: true)
        let first = prompt().build()
        let changed = prompt(kit: ["walk", "look", "SECRET_TOOL"]).build()
        XCTAssertNil(lint.commitAcceptedRequest(system: first.system))
        let previous = lint.baselineSHA256!
        XCTAssertNil(lint.commitAcceptedRequest(system: first.system))
        let warning = lint.commitAcceptedRequest(system: changed.system)!
        XCTAssertEqual(warning.level, "warn")
        XCTAssertEqual(warning.message, "fast-loop prompt prefix changed")
        XCTAssertEqual(warning.fields, ["previous_sha256": previous, "system_sha256": lint.baselineSHA256!])
        XCTAssertNotEqual(warning.previousSHA256, warning.systemSHA256)
        for digest in warning.fields.values {
            XCTAssertEqual(digest.utf8.count, 64)
            XCTAssertTrue(digest.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) })
        }
        XCTAssertFalse(String(describing: warning).contains("SECRET_TOOL"))
        XCTAssertNil(lint.commitAcceptedRequest(system: changed.system))
        // Returning to a previous prefix is a new consecutive change, not history suppression.
        let returned = lint.commitAcceptedRequest(system: first.system)!
        XCTAssertEqual(returned.previousSHA256, warning.systemSHA256)
        XCTAssertEqual(returned.systemSHA256, warning.previousSHA256)
    }

    func testRefusedAttemptNeverAdvancesBaseline() {
        var lint = PromptPrefixLint(enabled: true)
        // Model caller submission: the lint is invoked only on acceptance.
        func submit(_ system: String, accepted: Bool) -> PromptPrefixWarning? {
            guard accepted else { return nil }
            return lint.commitAcceptedRequest(system: system)
        }
        XCTAssertNil(submit("refused first", accepted: false))
        XCTAssertNil(lint.baselineSHA256)
        XCTAssertNil(submit("abc", accepted: true))
        let baseline = lint.baselineSHA256
        XCTAssertNil(submit("refused change", accepted: false))
        XCTAssertEqual(lint.baselineSHA256, baseline)
        XCTAssertNil(submit("abc", accepted: true))
        XCTAssertNotNil(submit("refused change", accepted: true))
        XCTAssertNil(submit("refused change", accepted: true))
    }

    func testDisabledLintLeavesBaselineUntouched() {
        var lint = PromptPrefixLint()
        XCTAssertFalse(lint.enabled)
        XCTAssertNil(lint.commitAcceptedRequest(system: "disabled first"))
        XCTAssertNil(lint.baselineSHA256)
        lint.enabled = true
        XCTAssertNil(lint.commitAcceptedRequest(system: "abc"))
        let baseline = lint.baselineSHA256
        lint.enabled = false
        XCTAssertNil(lint.commitAcceptedRequest(system: "disabled change"))
        XCTAssertEqual(lint.baselineSHA256, baseline)
        lint.enabled = true
        XCTAssertNil(lint.commitAcceptedRequest(system: "abc"))
        XCTAssertNotNil(lint.commitAcceptedRequest(system: "disabled change"))
    }

    func testUnicodeUsesExactUTF8WithoutNormalization() {
        var lint = PromptPrefixLint(enabled: true)
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift String equality normalizes; the lint must not.
        XCTAssertNil(lint.commitAcceptedRequest(system: composed))
        XCTAssertEqual(lint.baselineSHA256, "4a99557e4033c3539de2eb65472017cad5f9557f7a0625a09f1c3f6e2ba69c4c")
        let warning = lint.commitAcceptedRequest(system: decomposed)!
        XCTAssertEqual(warning.systemSHA256, "bf12767b0f2a56b2190075bae8169f656e3ce8d6357d4aff184bc6c7ea48f9f6")
        XCTAssertNil(lint.commitAcceptedRequest(system: decomposed))
    }

    func testVolatileTailInvarianceAndOrderedKit() {
        var lint = PromptPrefixLint(enabled: true)
        let a = prompt(tick: 1).build()
        let b = prompt(tick: 99).build()
        XCTAssertEqual(Array(a.system.utf8), Array(b.system.utf8))
        XCTAssertNotEqual(a.user, b.user)
        XCTAssertNil(lint.commitAcceptedRequest(system: a.system))
        XCTAssertNil(lint.commitAcceptedRequest(system: b.system))
        XCTAssertNotNil(lint.commitAcceptedRequest(system: prompt(kit: ["look", "walk"]).build().system))
    }

    func testEmptyAndLargePrefixesRetainOnlyLatestDigest() {
        var lint = PromptPrefixLint(enabled: true)
        XCTAssertNil(lint.commitAcceptedRequest(system: ""))
        XCTAssertEqual(lint.baselineSHA256, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        let system = String(repeating: "🔒secret", count: 10_000)
        let warning = lint.commitAcceptedRequest(system: system)!
        XCTAssertEqual(warning.systemSHA256.count, 64)
        XCTAssertNil(lint.commitAcceptedRequest(system: system))
        // Value semantics let callers own independent streams, without global state.
        var copy = lint
        XCTAssertNotNil(copy.commitAcceptedRequest(system: "different"))
        XCTAssertEqual(lint.baselineSHA256, warning.systemSHA256)
    }
}

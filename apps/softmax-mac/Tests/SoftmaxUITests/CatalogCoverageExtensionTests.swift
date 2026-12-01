import XCTest
import CogletTypes

/// Gate-1 (`softmax_app_catalog_coverage`) breadth extension beyond the ten
/// default onboarding/settings routes in `SoftmaxUITests`. This is NOT full
/// ADR-0030 coverage and NOT all fourteen windows: `testCoverageLedger…` pins
/// exactly which windows are covered here and which remain unresolved (and why).
///
/// Same method as the baseline census, with nothing relaxed:
///  - the SAME comparator text (byte-parity asserted against SoftmaxUITests.swift),
///  - an independent actual XCUI tree enumeration of each real native surface,
///  - a fresh-nonce registry probe written/read through the existing
///    `--catalog-probe-directory` seam (no new harness),
///  - ordinary native actions reach interactive states. A distinct validated
///    DEBUG presentation selector supplies HUD/Quit prerequisites only; it never
///    starts audio, runtime, or credentials. Nothing is enrolled, imported,
///    opened in System Settings or sent to a URL. The sign-out-only selector
///    establishes a real memory-store startup error, not identity.
/// Evidence attachments precede assertions so one red state keeps later states.
final class SoftmaxCatalogCoverageExtensionTests: XCTestCase {
    // Local debug-test evidence only, identical in shape to the baseline probe.
    private struct CoverageProbe: Decodable {
        struct Registration: Decodable {
            let id: String
            let window: String
            let route: String
            let role: String
            let verbs: [String]
            let sensitive: Bool
            let enabled: Bool
            let visible: Bool
        }
        let request: String
        let revision: UInt64
        let registrationFailed: Bool
        let registrations: [Registration]
        struct MenuDiagnostics: Decodable {
            let events: [String]
            let dropped: Int
        }
        let menuDiagnostics: MenuDiagnostics
        struct SignOutFixture: Decodable {
            let identityLoads: Int
            let storageMutations: Int
            let linkStarts: Int
            let linkConnects: Int
            let linkStops: Int
            let startupError: Bool
            let canSignOut: Bool
            let identityAbsent: Bool
            let pairingAbsent: Bool
            let offline: Bool
        }
        let signOutFixture: SignOutFixture?
        struct OrbOwner: Decodable {
            let windowVisible: Bool
            let rootIsButton: Bool
            let rootID: String?
            let rootRole: String?
            let rootEnabled: Bool
            let rootHidden: Bool
            let customActions: [String]
        }
        let nativeOrbOwners: [OrbOwner]
        let presentationFixtureEnabled: Bool
        let snapshot: Data?
        let unqualifiedModal: Bool
    }

    private struct CoverageResult {
        let probe: CoverageProbe
        let entries: [CoverageProbe.Registration]
        let actual: [String]
        let failures: [String]
    }

    /// VERBATIM copy of SoftmaxUITests.catalogMembershipFailures (that method is
    /// private). `testCoverageComparatorIsIdenticalToBaseline` fails if either
    /// text drifts, so this file can never silently weaken or fork the checker.
    private func catalogMembershipFailures(actual: [String], registered: Set<String>) -> [String] {
        var failures: [String] = []
        let occurrences = Dictionary(grouping: actual, by: { $0 })
        if occurrences[""] != nil { failures.append("empty-id") }
        for (id, instances) in occurrences where instances.count != 1 { failures.append("duplicate:" + id) }
        for id in Set(actual).subtracting(registered) { failures.append("unregistered:" + id) }
        for id in registered.subtracting(actual) { failures.append("missing-ax:" + id) }
        return failures.sorted()
    }

    /// The baseline census element types, plus `.menuButton` (strictly additive:
    /// SwiftUI `Menu` may surface as a menu button rather than a pop-up button).
    private let coverageTypes: [XCUIElement.ElementType] = [.button, .checkBox, .radioGroup, .radioButton,
        .popUpButton, .comboBox, .textField, .secureTextField, .textView, .slider, .stepper, .link,
        .disclosureTriangle, .menuButton]

    // Only independent descendants of a native scrollbar can supply candidates.
    // No geometry-only inference, identifier blanket filter, or registry subtraction.
    private struct CensusNode {
        let type: XCUIElement.ElementType
        let rawID: String?
        let enabled: Bool?
        let hittable: Bool?
        let frame: [Double]
        var label: String? = ""

        var isKnownScrollbarButton: Bool {
            type == .button && rawID == "" && label == "" && enabled == false && hittable == false
                && frame.count == 4 && frame.allSatisfy { $0.isFinite }
                && frame[2] > 0 && frame[3] >= 0
        }

        func sameKey(as other: CensusNode) -> Bool { type == other.type && frame == other.frame }
    }

    private struct ScrollbarPart {
        let parentIndex: Int
        let descendantIndex: Int
        let node: CensusNode
    }

    /// A conservative one-to-one multiset join. Ambiguous keys on EITHER side
    /// retain every census record, including an unrelated overlapping button.
    /// Any incomplete parent query disables all exclusions for this checkpoint.
    private func accountedScrollbarParts(_ census: [CensusNode], parts: [ScrollbarPart],
        truncated: Bool) -> [Int: Int] {
        guard !truncated else { return [:] }
        var matches: [Int: Int] = [:]
        for (index, node) in census.enumerated() where node.isKnownScrollbarButton {
            let candidates = parts.indices.filter { parts[$0].node.sameKey(as: node) }
            guard candidates.count == 1, let candidate = candidates.first,
                  parts[candidate].node.isKnownScrollbarButton,
                  census.filter({ $0.sameKey(as: node) }).count == 1 else { continue }
            matches[index] = candidate
        }
        return matches
    }

    @MainActor
    private func censusNode(_ element: XCUIElement) -> CensusNode {
        let frame = element.frame
        return CensusNode(type: element.elementType, rawID: element.identifier,
            enabled: element.isEnabled, hittable: element.isHittable,
            frame: [Double(frame.origin.x), Double(frame.origin.y), Double(frame.width), Double(frame.height)],
            label: element.label)
    }

    private var probeDirectory: URL?

    // MARK: - Harness (reuses the existing probe seam; no new launch flags)

    @MainActor
    private func launchProbed(_ extra: [String] = []) throws -> XCUIApplication {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-catalog-ext-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        probeDirectory = directory
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--catalog-probe-directory", directory.path,
            "-appearance", "Light", "-textScale", "1.0"] + extra
        app.launchEnvironment["TMPDIR"] = FileManager.default.temporaryDirectory.path
        app.launch()
        return app
    }

    @MainActor
    private func finish(_ app: XCUIApplication) {
        app.terminate()
        if let directory = probeDirectory { try? FileManager.default.removeItem(at: directory) }
        probeDirectory = nil
    }

    @MainActor
    private func waitUntil(_ timeout: TimeInterval = 5, _ predicate: @escaping @MainActor () -> Bool) -> Bool {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .milliseconds(Int64(timeout * 1_000)))
        while clock.now < deadline {
            if predicate() { return true }
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.01))
        }
        return false
    }

    /// Fresh nonce, fresh response, same wait as the baseline census.
    @MainActor
    private func freshProbe(_ checkpoint: String, presentation: String? = nil, hubStatus: String? = nil) throws -> (probe: CoverageProbe, bytes: Data, nonce: String)? {
        guard let directory = probeDirectory else { XCTFail("no probe directory: " + checkpoint); return nil }
        let nonce = UUID().uuidString
        if let hubStatus {
            try Data(hubStatus.utf8).write(to: directory.appendingPathComponent(nonce + ".hub-status"), options: .atomic)
        }
        if let presentation {
            try Data(presentation.utf8).write(to: directory.appendingPathComponent(nonce + ".presentation"), options: .atomic)
        }
        try Data(nonce.utf8).write(to: directory.appendingPathComponent("request"), options: .atomic)
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            guard let bytes = try? Data(contentsOf: directory.appendingPathComponent("response.json")),
                  let probe = try? JSONDecoder().decode(CoverageProbe.self, from: bytes) else { return false }
            return probe.request == nonce
        }, object: nil)
        guard XCTWaiter.wait(for: [ready], timeout: 5) == .completed else {
            XCTFail("fresh nonce response unavailable: " + checkpoint)
            return nil
        }
        let bytes = try Data(contentsOf: directory.appendingPathComponent("response.json"))
        return (try JSONDecoder().decode(CoverageProbe.self, from: bytes), bytes, nonce)
    }

    /// One checkpoint: independent actual AX ids of `scope` vs the live registry's
    /// visible entries for exactly (owner, route), through the shared comparator.
    /// `anchors` must be present in BOTH sides (so the state cannot pass vacuously);
    /// `absent` must be present in NEITHER (a retired dynamic mount).
    @MainActor
    @discardableResult
    private func captureCoverage(scope: XCUIElement, owner: String, route: String, tag: String,
        sentinel: XCUIElement, anchors: [String], absent: [String] = [],
        expecting: [String: (role: String, verbs: [String], sensitive: Bool)] = [:],
        types: [XCUIElement.ElementType]? = nil, restrictRegisteredTo: Set<String>? = nil) throws -> CoverageResult? {
        let checkpoint = owner + "." + route + "." + tag
        guard scope.waitForExistence(timeout: 10), sentinel.waitForExistence(timeout: 5) else {
            XCTFail("native state readiness failed: " + checkpoint)
            return nil
        }
        guard let fresh = try freshProbe(checkpoint) else { return nil }
        let probe = fresh.probe
        let raw = XCTAttachment(data: fresh.bytes, uniformTypeIdentifier: "public.json")
        raw.name = checkpoint + "-registry"; raw.lifetime = .keepAlways; add(raw)
        let chrome = ["_XCUI:CloseWindow": owner + ".titlebar.close",
                      "_XCUI:MinimizeWindow": owner + ".titlebar.minimize",
                      "_XCUI:ZoomWindow": owner + ".titlebar.zoom"]
        var actual: [String] = []
        var records: [[String: Any]] = []
        var census: [CensusNode] = []
        for type in types ?? coverageTypes {
            for element in scope.descendants(matching: type).allElementsBoundByIndex {
                let node = censusNode(element)
                let nativeID = node.rawID ?? ""
                let id = chrome[nativeID] ?? nativeID
                actual.append(id)
                census.append(node)
                records.append(["type": String(describing: type), "raw_id": nativeID, "id": id,
                    "label": node.label ?? "", "enabled": node.enabled ?? false, "hittable": node.hittable ?? false,
                    "frame": node.frame,
                    "classification": type == .textView ? "text-view-editability-unqualified-included" : "interactive"])
            }
        }
        // Finite evidence bounds; a truncated/changing query never authorizes a
        // partial exclusion. The complete original census above is NOT capped.
        let parentLimit = 8, descendantLimit = 32
        let parents = scope.descendants(matching: .scrollBar)
        let parentCount = parents.count
        var accountingTruncated = parentCount > parentLimit
        var parts: [ScrollbarPart] = []
        var parentEvidence: [[String: Any]] = []
        for parentIndex in 0..<min(parentCount, parentLimit) {
            let parent = parents.element(boundBy: parentIndex)
            let descendants = parent.descendants(matching: .any)
            let count = descendants.count
            accountingTruncated = accountingTruncated || count > descendantLimit
            for descendantIndex in 0..<min(count, descendantLimit) {
                parts.append(ScrollbarPart(parentIndex: parentIndex, descendantIndex: descendantIndex,
                    node: censusNode(descendants.element(boundBy: descendantIndex))))
            }
            accountingTruncated = accountingTruncated || descendants.count != count
            let frame = parent.frame
            parentEvidence.append(["scrollbar_index": parentIndex, "raw_id": parent.identifier,
                "frame": [frame.origin.x, frame.origin.y, frame.width, frame.height],
                "descendant_count": count, "descendants_truncated": count > descendantLimit])
        }
        accountingTruncated = accountingTruncated || parents.count != parentCount
        let accounted = accountedScrollbarParts(census, parts: parts, truncated: accountingTruncated)
        var excluded: [[String: Any]] = []
        for index in records.indices where accounted[index] != nil {
            guard let partIndex = accounted[index] else { continue }
            let part = parts[partIndex]
            var record = records[index]
            record["classification"] = "excluded_scrollbar_part"
            record["census_index"] = index
            record["parent_scrollbar_index"] = part.parentIndex
            record["descendant_index"] = part.descendantIndex
            excluded.append(record)
        }
        actual = actual.enumerated().filter { accounted[$0.offset] == nil }.map(\.element)
        records = records.enumerated().filter { accounted[$0.offset] == nil }.map(\.element)
        let entries = probe.registrations.filter { $0.window == owner && $0.route == route }
        var visible = Set(entries.filter(\.visible).map(\.id))
        if let restrict = restrictRegisteredTo { visible = visible.intersection(restrict) }
        let failures = catalogMembershipFailures(actual: actual, registered: visible)
        var evidence: [String: Any] = ["checkpoint": checkpoint, "request": fresh.nonce, "ax": records,
            "membership_failures": failures, "anchors": anchors, "absent": absent]
        evidence["excluded_scrollbar_parts"] = excluded
        evidence["scrollbar_accounting_truncated"] = accountingTruncated
        evidence["scrollbar_accounting_parent_count"] = parentCount
        evidence["scrollbar_accounting_parents"] = parentEvidence
        evidence["scrollbar_accounting_descendants"] = parts.map { part -> [String: Any] in
            ["parent_scrollbar_index": part.parentIndex, "descendant_index": part.descendantIndex,
             "type": String(describing: part.node.type), "raw_id": part.node.rawID ?? "",
             "label": part.node.label ?? "", "enabled": part.node.enabled ?? false,
             "hittable": part.node.hittable ?? false, "frame": part.node.frame]
        }
        // Removable run49 measurement only: never feeds actual/visible or the comparator.
        // Scope-local snapshots use untouched UI-test defaults; omit field values.
        if ["command_palette", "hub_pairing", "chat"].contains(owner) {
            let debugLimit = 24_000, scrollBarLimit = 8, buttonLimit = 32
            let description = scope.debugDescription.replacingOccurrences(
                of: "(?im)\\bvalue:.*$", with: "value: <omitted>", options: .regularExpression)
            evidence["ax_debug_description"] = String(description.prefix(debugLimit))
            evidence["ax_debug_description_truncated"] = description.count > debugLimit
            let scrollBars = scope.descendants(matching: .scrollBar)
            var scrollBarRecords: [[String: Any]] = []
            for (parentIndex, scrollBar) in scrollBars.allElementsBoundByIndex.prefix(scrollBarLimit).enumerated() {
                let parentFrame = scrollBar.frame
                // Independent query under this specific scrollBar, NOT a geometry-based inference
                // from the census. Empty results and truncation remain explicit evidence.
                let buttons = scrollBar.descendants(matching: .button)
                var buttonRecords: [[String: Any]] = []
                for (descendantIndex, button) in buttons.allElementsBoundByIndex.prefix(buttonLimit).enumerated() {
                    let frame = button.frame
                    buttonRecords.append(["parent_scrollbar_index": parentIndex,
                        "descendant_index": descendantIndex, "type": String(describing: button.elementType),
                        "raw_id": button.identifier,
                        "frame": [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]])
                }
                // Include every descendant type as well: AppKit may expose scroller
                // arrows as incrementArrow/decrementArrow rather than button.
                let descendants = scrollBar.descendants(matching: .any)
                var descendantRecords: [[String: Any]] = []
                for (descendantIndex, element) in descendants.allElementsBoundByIndex.prefix(buttonLimit).enumerated() {
                    let frame = element.frame
                    descendantRecords.append(["parent_scrollbar_index": parentIndex,
                        "descendant_index": descendantIndex, "type": String(describing: element.elementType),
                        "raw_id": element.identifier,
                        "frame": [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]])
                }
                scrollBarRecords.append(["scrollbar_index": parentIndex,
                    "descendant_count": descendants.count, "descendants": descendantRecords,
                    "descendants_truncated": descendants.count > buttonLimit,
                    "type": String(describing: scrollBar.elementType), "raw_id": scrollBar.identifier,
                    "frame": [parentFrame.origin.x, parentFrame.origin.y, parentFrame.size.width, parentFrame.size.height],
                    "descendant_button_count": buttons.count, "descendant_buttons": buttonRecords,
                    "descendant_buttons_truncated": buttons.count > buttonLimit])
            }
            evidence["scrollbar_count"] = scrollBars.count
            evidence["scrollbars_truncated"] = scrollBars.count > scrollBarLimit
            evidence["scrollbar_descendants"] = scrollBarRecords
        }
        let audit = XCTAttachment(data: try JSONSerialization.data(withJSONObject: evidence, options: [.sortedKeys]),
            uniformTypeIdentifier: "public.json")
        audit.name = checkpoint + "-ax-membership"; audit.lifetime = .keepAlways; add(audit)
        // Evidence precedes assertions; every assertion is non-fatal.
        XCTAssertEqual(probe.request, fresh.nonce, checkpoint)
        XCTAssertFalse(probe.registrationFailed, checkpoint)
        XCTAssertEqual(Set(probe.registrations.map(\.id)).count, probe.registrations.count, checkpoint)
        XCTAssertFalse(entries.isEmpty, "no actual route registrations: " + checkpoint)
        XCTAssertFalse(actual.isEmpty, "no native interactive elements: " + checkpoint)
        XCTAssertFalse(probe.registrations.contains { $0.window == owner && $0.route != route },
            "stale same-window route mount: " + checkpoint)
        for anchor in anchors {
            XCTAssertTrue(actual.contains(anchor), "anchor missing from actual AX tree: " + anchor + " @ " + checkpoint)
            XCTAssertTrue(visible.contains(anchor), "anchor missing from visible registry: " + anchor + " @ " + checkpoint)
        }
        for id in absent {
            XCTAssertFalse(actual.contains(id), "retired control still in AX tree: " + id + " @ " + checkpoint)
            XCTAssertFalse(visible.contains(id), "retired control still visible in registry: " + id + " @ " + checkpoint)
        }
        for (id, wanted) in expecting {
            guard let entry = entries.first(where: { $0.id == id }) else {
                XCTFail("no registration for expected control: " + id + " @ " + checkpoint); continue
            }
            XCTAssertEqual(entry.role, wanted.role, id + " @ " + checkpoint)
            XCTAssertEqual(entry.verbs.sorted(), wanted.verbs.sorted(), id + " @ " + checkpoint)
            XCTAssertEqual(entry.sensitive, wanted.sensitive, id + " @ " + checkpoint)
        }
        XCTAssertEqual(failures, [], checkpoint)
        return CoverageResult(probe: probe, entries: entries, actual: actual, failures: failures)
    }

    /// A closed/retired presentation must leave no visible registration behind.
    @MainActor
    private func assertNoVisibleRegistrations(window: String, tag: String) throws {
        guard let fresh = try freshProbe(window + ".closed." + tag) else { return }
        let raw = XCTAttachment(data: fresh.bytes, uniformTypeIdentifier: "public.json")
        raw.name = window + ".closed." + tag + "-registry"; raw.lifetime = .keepAlways; add(raw)
        XCTAssertFalse(fresh.probe.registrationFailed, window + " closed " + tag)
        XCTAssertEqual(fresh.probe.registrations.filter { $0.window == window && $0.visible }.map(\.id), [],
            "closed presentation must not keep visible registrations: " + window + " " + tag)
    }

    @MainActor
    private static func disclosureValue(_ element: XCUIElement) -> Int? {
        if let text = element.value as? String { return Int(text) }
        return (element.value as? NSNumber)?.intValue
    }

    /// Real native user click on the chevron of an identified disclosure triangle
    /// (the AX frame includes its label, so click 26 points in, as the wire test
    /// established). Never an adapter toggle.
    @MainActor
    private func toggleDisclosure(_ triangle: XCUIElement, expect: Int) -> Bool {
        let frame = triangle.frame
        guard triangle.exists, frame.width > 52, frame.height > 0, frame.width.isFinite, frame.height.isFinite else {
            XCTFail("disclosure triangle geometry unavailable: \(triangle)")
            return false
        }
        triangle.coordinate(withNormalizedOffset: CGVector(dx: 26 / frame.width, dy: 0.5)).click()
        return waitUntil { Self.disclosureValue(triangle) == expect }
    }

    @MainActor
    private func openSettings(_ app: XCUIApplication) -> XCUIElement? {
        let onboarding = app.windows["Welcome to Softmax"]
        guard onboarding.waitForExistence(timeout: 10) else { XCTFail("onboarding did not launch"); return nil }
        onboarding.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        guard settings.waitForExistence(timeout: 5) else { XCTFail("settings did not open"); return nil }
        return settings
    }

    @MainActor
    private func openPalette(_ app: XCUIApplication) -> XCUIElement? {
        let onboarding = app.windows["Welcome to Softmax"]
        guard onboarding.waitForExistence(timeout: 10) else { XCTFail("onboarding did not launch"); return nil }
        onboarding.typeKey("k", modifierFlags: .command)
        let palette = app.descendants(matching: .any).matching(identifier: "Softmax Commands").firstMatch
        guard palette.waitForExistence(timeout: 5) else { XCTFail("command palette did not open"); return nil }
        return palette
    }

    @MainActor
    private func enableOrb(_ app: XCUIApplication) -> Bool {
        guard let settings = openSettings(app) else { return false }
        let toggle = settings.checkBoxes["floatingOrbToggle"]
        guard toggle.waitForExistence(timeout: 5) else { XCTFail("floating orb toggle missing"); return false }
        toggle.click()
        return app.buttons["Open Softmax chat"].waitForExistence(timeout: 5)
    }

    // MARK: - Source-bound guards (read the repo files this test was built from)

    private func sourceText(_ name: String) -> String? {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent(name)
        return try? String(contentsOf: url, encoding: .utf8)
    }

    private func comparatorSource(in text: String) -> String? {
        let marker = "    private func catalogMembershipFailures(actual: [String], registered: Set<String>) -> [String] {"
        guard let start = text.range(of: marker),
              let end = text.range(of: "\n    }\n", range: start.upperBound..<text.endIndex) else { return nil }
        return String(text[start.lowerBound..<end.upperBound])
    }

    /// The comparator is not forked, and the shared negative controls behave as
    /// in the baseline (unregistered, duplicate, missing-ax, empty id).
    func testCoverageComparatorIsIdenticalToBaseline() {
        guard let baseline = sourceText("SoftmaxUITests.swift"), let mine = sourceText("CatalogCoverageExtensionTests.swift"),
              let baselineBody = comparatorSource(in: baseline), let myBody = comparatorSource(in: mine) else {
            XCTFail("comparator source unreadable; parity is unproven"); return
        }
        XCTAssertEqual(myBody, baselineBody, "comparator drifted from the baseline census")
        let registered: Set<String> = ["a.one", "a.two"]
        XCTAssertEqual(catalogMembershipFailures(actual: ["a.one", "a.two"], registered: registered), [])
        XCTAssertEqual(catalogMembershipFailures(actual: ["a.one", "a.two", "a.three"], registered: registered), ["unregistered:a.three"])
        XCTAssertEqual(catalogMembershipFailures(actual: ["a.one"], registered: registered), ["missing-ax:a.two"])
        XCTAssertEqual(catalogMembershipFailures(actual: ["a.one", "a.one", "a.two"], registered: registered), ["duplicate:a.one"])
        XCTAssertEqual(catalogMembershipFailures(actual: ["a.one", "a.two", ""], registered: registered), ["empty-id", "unregistered:"])
    }

    /// Every one of the product's fourteen windows is accounted for exactly once.
    /// Nothing may be silently dropped, and unresolved ones carry a reason.
    func testCoverageLedgerAccountsForEveryAppWindow() {
        let baselineCovered: Set<String> = ["onboarding", "settings"]
        // Qualified at b764 by run46141056977, not by source presence.
        let extensionCovered: Set<String> = ["command_palette", "about", "keyboard_shortcuts", "face", "chat", "hub_pairing", "menu_bar", "sign_out_confirmation"]
        // The real wire test proves this window absent/closed, not actionable.
        let qualifiedAbsent: Set<String> = ["main"]
        let unresolved: [String: String] = [
            "orb": "independent native root/action census implemented; actual native execution remains unqualified",
            "hud": "presentation driver, anchored zero-action census and actual snapshot implemented; native execution unqualified",
            "quit_confirmation": "real OS NSAlert Cancel-only/reopen census implemented; native execution unqualified",
        ]
        guard let source = sourceText("../../Sources/SoftmaxApp/SoftmaxApp.swift"),
              let start = source.range(of: "private static let appWindows = ["),
              let end = source.range(of: "]", range: start.upperBound..<source.endIndex) else {
            XCTFail("appWindows source unreadable; ledger is unproven"); return
        }
        // Keep empty leading pieces so odd offsets are always the quoted names.
        let declared = source[start.upperBound..<end.lowerBound]
            .split(separator: "\"", omittingEmptySubsequences: false).enumerated()
            .filter { $0.offset % 2 == 1 }.map { String($0.element) }
        XCTAssertEqual(declared.count, 14)
        XCTAssertEqual(Set(declared).count, declared.count)
        let nativeCovered = baselineCovered.union(extensionCovered)
        XCTAssertTrue(baselineCovered.isDisjoint(with: extensionCovered))
        XCTAssertTrue(nativeCovered.isDisjoint(with: qualifiedAbsent))
        let qualified = nativeCovered.union(qualifiedAbsent)
        XCTAssertTrue(qualified.isDisjoint(with: Set(unresolved.keys)))
        XCTAssertEqual(qualified.union(Set(unresolved.keys)), Set(declared),
            "every product window must be covered, independently absent, or explicitly unresolved")
        XCTAssertEqual(nativeCovered.count, 10)
        XCTAssertEqual(qualifiedAbsent.count, 1)
        XCTAssertEqual(unresolved.count, 3)
        XCTAssertTrue(unresolved.values.allSatisfy { !$0.isEmpty })
    }

    // MARK: - Pure scrollbar accounting regression controls (no app launch)

    private func scrollbarFixture(_ frame: [Double] = [708, 538, 11, 23],
        type: XCUIElement.ElementType = .button, id: String? = "", label: String? = "",
        enabled: Bool? = false, hittable: Bool? = false) -> CensusNode {
        CensusNode(type: type, rawID: id, enabled: enabled, hittable: hittable, frame: frame, label: label)
    }

    private func scrollbarPart(_ node: CensusNode, parent: Int = 0, descendant: Int = 3) -> ScrollbarPart {
        ScrollbarPart(parentIndex: parent, descendantIndex: descendant, node: node)
    }

    func testScrollbarAccountingExactPartsAndUnmatchedControls() {
        let bottom = scrollbarFixture(), top = scrollbarFixture([708, 190, 11, 0])
        let outside = scrollbarFixture([100, 100, 11, 23])
        let census = [bottom, top, outside]
        let parts = [scrollbarPart(bottom), scrollbarPart(top, descendant: 4)]
        let matches = accountedScrollbarParts(census, parts: parts, truncated: false)
        XCTAssertEqual(matches, [0: 0, 1: 1])
        XCTAssertEqual(accountedScrollbarParts([bottom, top], parts: parts, truncated: false), [0: 0, 1: 1])
        // Excluding OS chrome must never waive an app registration missing in AX.
        XCTAssertEqual(catalogMembershipFailures(actual: [], registered: ["app.missing"]), ["missing-ax:app.missing"])
        // One unrelated disabled unnamed button remains a strict membership failure.
        let actual = census.enumerated().filter { matches[$0.offset] == nil }.map { $0.element.rawID ?? "" }
        XCTAssertEqual(catalogMembershipFailures(actual: actual, registered: []), ["empty-id", "unregistered:"])
        XCTAssertEqual(accountedScrollbarParts([bottom], parts: [], truncated: false), [:])
        XCTAssertEqual(accountedScrollbarParts([bottom, top], parts: parts, truncated: true), [:])
        // A moved/stale descendant cannot consume a current census node.
        XCTAssertEqual(accountedScrollbarParts([outside], parts: parts, truncated: false), [:])
    }

    func testScrollbarAccountingChatControlsRemainStrictFailures() {
        let chat = [scrollbarFixture([746, 83, 55, 24], type: .radioButton, enabled: true, hittable: true),
                    scrollbarFixture([802, 83, 54, 24], type: .radioButton, enabled: true, hittable: true),
                    scrollbarFixture([863, 82, 65, 26], type: .menuButton, enabled: true, hittable: true)]
        XCTAssertEqual(accountedScrollbarParts(chat, parts: [], truncated: false), [:])
        // Even alleged parentage does not exempt other types or live controls.
        XCTAssertEqual(accountedScrollbarParts(chat, parts: chat.map { scrollbarPart($0) }, truncated: false), [:])
        XCTAssertEqual(catalogMembershipFailures(actual: chat.map { $0.rawID ?? "" }, registered: []),
            ["duplicate:", "empty-id", "unregistered:"])
    }

    func testScrollbarAccountingRetainsNamedEnabledHittableAndUnknownNodes() {
        let known = scrollbarFixture()
        let rejected = [scrollbarFixture(id: "app.control"), scrollbarFixture(label: "App control"),
            scrollbarFixture(enabled: true), scrollbarFixture(hittable: true),
            scrollbarFixture(id: nil), scrollbarFixture(label: nil),
            scrollbarFixture(enabled: nil), scrollbarFixture(hittable: nil),
            scrollbarFixture(type: .other), scrollbarFixture([.nan, 538, 11, 23]),
            scrollbarFixture([708, .infinity, 11, 23]), scrollbarFixture([708, 538, -1, 23]),
            scrollbarFixture([708, 538, 11, -1]), scrollbarFixture([708, 538, 11])]
        for node in rejected {
            XCTAssertEqual(accountedScrollbarParts([node], parts: [scrollbarPart(known)], truncated: false), [:])
            XCTAssertEqual(accountedScrollbarParts([known], parts: [scrollbarPart(node)], truncated: false), [:])
            XCTAssertEqual(accountedScrollbarParts([node], parts: [scrollbarPart(node)], truncated: false), [:])
        }
    }

    func testScrollbarAccountingAmbiguousMultisetsFailClosed() {
        let node = scrollbarFixture(), part = scrollbarPart(node)
        // An outside control at the exact same frame must not be silently removed.
        XCTAssertEqual(accountedScrollbarParts([node, node], parts: [part], truncated: false), [:])
        XCTAssertEqual(accountedScrollbarParts([node, node], parts: [part, part], truncated: false), [:])
        XCTAssertEqual(accountedScrollbarParts([node], parts: [part, scrollbarPart(node, parent: 1)], truncated: false), [:])
        // A named or enabled same-key census node is also an ambiguity, not a tie-breaker.
        XCTAssertEqual(accountedScrollbarParts([node, scrollbarFixture(id: "app.control")], parts: [part], truncated: false), [:])
        XCTAssertEqual(accountedScrollbarParts([node, scrollbarFixture(enabled: true)], parts: [part], truncated: false), [:])
        XCTAssertEqual(accountedScrollbarParts([node], parts: [part, scrollbarPart(scrollbarFixture(enabled: true))],
            truncated: false), [:])
    }

    // MARK: - menu_bar (real status item, not a synthetic menu fixture)

    @MainActor
    func testCatalogCoverageMenuBarNativeStatusItem() throws {
        let app = try launchProbed()
        defer { finish(app) }
        XCTAssertTrue(app.windows["Welcome to Softmax"].waitForExistence(timeout: 10))
        // Discover the actual app-owned status item by its public native title.
        // macOS exposes this MenuBarExtra as AXTitle, not XCUI label (native
        // hierarchy evidence: run 46133302623). Never derive native candidates
        // from the registry/probe response.
        let statusItems = app.menuBars.descendants(matching: .statusItem)
            .matching(NSPredicate(format: "title BEGINSWITH %@", "Softmax, "))
        guard waitUntil(5, { statusItems.count == 1 }) else {
            let evidence = XCTAttachment(string: app.debugDescription)
            evidence.name = "menu-bar-status-item-discovery"; evidence.lifetime = .keepAlways; add(evidence)
            return XCTFail("expected exactly one independently discovered Softmax status item")
        }
        let status = statusItems.firstMatch
        let ids = ["menu.open_face", "menu.open_chat", "menu.open_voice", "menu.commands",
            "menu.settings", "menu.check_updates", "menu.about", "menu.quit"]
        let expecting = Dictionary(uniqueKeysWithValues: ids.map {
            ($0, (role: "button", verbs: ["press"], sensitive: $0 == "menu.check_updates" || $0 == "menu.quit"))
        })
        status.click()
        // The real MenuBarExtra popup is an AX Dialog, not a Window (native
        // run 46137551839, menu-bar-popup-discovery). Keep the full popup as
        // the census scope; do not intersect its descendants with registry IDs.
        let menu = app.dialogs.containing(.button, identifier: "menu.open_chat").firstMatch
        guard menu.waitForExistence(timeout: 5) else {
            let evidence = XCTAttachment(string: app.debugDescription)
            evidence.name = "menu-bar-popup-discovery"; evidence.lifetime = .keepAlways; add(evidence)
            return XCTFail("real status-item click did not expose the native menu window")
        }
        // Exact full descendant multiset, including disabled Update and Quit;
        // no registered-side intersection and no native candidate subtraction.
        try captureCoverage(scope: menu, owner: "menu_bar", route: "menu", tag: "status-item-open",
            sentinel: menu.buttons["menu.open_chat"], anchors: ids, expecting: expecting)
        let hierarchy = XCTAttachment(string: menu.debugDescription)
        hierarchy.name = "menu-bar-open-native-hierarchy"; hierarchy.lifetime = .keepAlways; add(hierarchy)
        // Ordinary native navigation proves that the inspected menu is usable.
        // Never press Update or Quit during this coverage checkpoint.
        menu.buttons["menu.open_chat"].click()
        XCTAssertTrue(app.dialogs["Softmax Conversation"].waitForExistence(timeout: 5))
        XCTAssertTrue(menu.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "menu_bar", tag: "open-chat-dismissed")
        status.click()
        try captureCoverage(scope: menu, owner: "menu_bar", route: "menu", tag: "status-item-reopened",
            sentinel: menu.buttons["menu.open_chat"], anchors: ids, expecting: expecting)
        // Clicking the actual status item again dismisses the same presentation.
        status.click()
        XCTAssertTrue(menu.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "menu_bar", tag: "status-item-dismissed")
    }

    /// Exercises the actual MenuBarExtra AX title and rendered popover, not two
    /// stand-ins subscribed to the same publisher. No real router or credentials.
    @MainActor
    func testHubStatusItemAndPopoverTrackOfflineTogether() throws {
        let app = try launchProbed(["--catalog-hub-status-fixture"])
        defer { finish(app) }
        XCTAssertTrue(app.windows["Welcome to Softmax"].waitForExistence(timeout: 10))
        // The original acceptance text lacked a window ancestor and may have
        // belonged to Settings > Hub. Keep that window rendered but non-key
        // behind the popover, and qualify every assertion by its native owner.
        let settings = try XCTUnwrap(openSettings(app))
        settings.buttons["Hub"].click()
        XCTAssertTrue(settings.staticTexts["Router connected"].waitForExistence(timeout: 5))
        let statusItems = app.menuBars.descendants(matching: .statusItem)
            .matching(NSPredicate(format: "title BEGINSWITH %@", "Softmax, "))
        guard waitUntil(5, { statusItems.count == 1 }) else {
            return XCTFail("expected one native status item: " + app.debugDescription)
        }
        let status = statusItems.firstMatch
        func assertStatus(_ text: String, menu: XCUIElement) {
            XCTAssertTrue(waitUntil(5) { statusItems.matching(NSPredicate(format: "title ENDSWITH %@", text)).count == 1 },
                "status item did not become " + text)
            let evidence = XCTAttachment(string: app.debugDescription)
            evidence.name = "hub-surfaces-" + text; evidence.lifetime = .keepAlways; add(evidence)
            XCTAssertTrue(menu.staticTexts[text].waitForExistence(timeout: 5),
                "popover disagrees with status item: " + menu.debugDescription)
            XCTAssertTrue(settings.staticTexts[text].waitForExistence(timeout: 5),
                "Settings Hub disagrees with status item: " + settings.debugDescription)
        }
        status.click()
        let menu = app.dialogs.containing(.button, identifier: "menu.open_chat").firstMatch
        XCTAssertTrue(menu.waitForExistence(timeout: 5))
        assertStatus("Router connected", menu: menu)
        _ = try XCTUnwrap(freshProbe("router-paused", hubStatus: "offline"))
        assertStatus("Router offline", menu: menu)
        status.click()
        XCTAssertTrue(menu.waitForNonExistence(timeout: 5))
        status.click()
        XCTAssertTrue(menu.waitForExistence(timeout: 5))
        assertStatus("Router offline", menu: menu)
        _ = try XCTUnwrap(freshProbe("router-resumed", hubStatus: "connected"))
        assertStatus("Router connected", menu: menu)
        // Diagnostic on the ORIGINAL production bindings: change the link while
        // neither status-bearing content host is visible. The prior proof only
        // closed/reopened a popover after it had already rendered offline.
        status.click()
        guard menu.waitForNonExistence(timeout: 5) else { return XCTFail("harness: popover did not close before loss") }
        settings.buttons["_XCUI:CloseWindow"].click()
        guard settings.waitForNonExistence(timeout: 5) else { return XCTFail("harness: Settings did not close before loss") }
        _ = try XCTUnwrap(freshProbe("closed-hosts-router-paused", hubStatus: "offline"))
        guard waitUntil(5, {
            statusItems.matching(NSPredicate(format: "title ENDSWITH %@", "Router offline")).count == 1
        }) else { return XCTFail("status item did not go offline with content hosts closed") }
        status.click()
        guard menu.waitForExistence(timeout: 5) else { return XCTFail("harness: popover did not reopen after loss") }
        let closedEvidence = XCTAttachment(string: app.debugDescription)
        closedEvidence.name = "hub-reopened-after-hidden-offline"
        closedEvidence.lifetime = .keepAlways; add(closedEvidence)
        XCTAssertTrue(menu.staticTexts["Router offline"].waitForExistence(timeout: 5))
        XCTAssertFalse(menu.staticTexts["Router connected"].exists)
        status.click()
        XCTAssertTrue(menu.waitForNonExistence(timeout: 5))
        let reopenedSettings = try XCTUnwrap(openSettings(app))
        // showSettings preserves the selected Hub tab; don't navigate to it and
        // accidentally force a new render before inspecting the retained host.
        XCTAssertTrue(reopenedSettings.staticTexts["Router offline"].waitForExistence(timeout: 5),
            "reopened Hub settings did not display Router offline: " + reopenedSettings.debugDescription)
        XCTAssertFalse(reopenedSettings.staticTexts["Router connected"].exists)
        // Repeat recovery with both content hosts closed as well. This does not
        // claim to reproduce a hidden application or a background login session.
        reopenedSettings.buttons["_XCUI:CloseWindow"].click()
        guard reopenedSettings.waitForNonExistence(timeout: 5) else {
            return XCTFail("harness: Settings did not close before recovery")
        }
        _ = try XCTUnwrap(freshProbe("closed-hosts-router-resumed", hubStatus: "connected"))
        guard waitUntil(5, {
            statusItems.matching(NSPredicate(format: "title ENDSWITH %@", "Router connected")).count == 1
        }) else { return XCTFail("status item did not reconnect with content hosts closed") }
        status.click()
        guard menu.waitForExistence(timeout: 5) else { return XCTFail("harness: popover did not reopen") }
        XCTAssertTrue(menu.staticTexts["Router connected"].waitForExistence(timeout: 5))
        XCTAssertFalse(menu.staticTexts["Router offline"].exists)
        status.click()
        guard menu.waitForNonExistence(timeout: 5) else { return XCTFail("harness: popover did not close") }
        _ = try XCTUnwrap(openSettings(app))
        XCTAssertTrue(settings.staticTexts["Router connected"].waitForExistence(timeout: 5))
        status.click()
        guard menu.waitForExistence(timeout: 5) else { return XCTFail("harness: popover did not reopen") }
        assertStatus("Router connected", menu: menu)
        _ = try XCTUnwrap(freshProbe("helper-failed", hubStatus: "failed"))
        assertStatus("Router offline", menu: menu)
    }

    // MARK: - command_palette

    @MainActor
    func testCatalogCoverageCommandPaletteStates() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard let palette = openPalette(app) else { return }
        let search = palette.textFields["Search commands and settings"]
        let command = { (id: String) in "command_palette.command." + id }
        let rows = ["settings-General", "settings-Hotkey", "settings-Audio", "settings-Hub", "settings-Coglets",
                    "settings-Updates", "settings-Privacy", "face", "chat", "voice", "about"]
        try captureCoverage(scope: palette, owner: "command_palette", route: "commands", tag: "default",
            sentinel: search, anchors: ["command_palette.search"] + rows.map(command),
            expecting: ["command_palette.search": (role: "text_field", verbs: ["type_text"], sensitive: false),
                        command("about"): (role: "button", verbs: ["press"], sensitive: false),
                        command("face"): (role: "button", verbs: ["press"], sensitive: false)])
        // Real keyboard filtering retires every non-matching row mount.
        palette.typeText("privacy")
        XCTAssertTrue(palette.buttons["About Softmax"].waitForNonExistence(timeout: 5))
        try captureCoverage(scope: palette, owner: "command_palette", route: "commands", tag: "filtered-privacy",
            sentinel: palette.buttons["Settings → Privacy"], anchors: ["command_palette.search", command("settings-Privacy")],
            absent: [command("about"), command("face"), command("settings-General")])
        palette.typeKey("a", modifierFlags: .command)
        palette.typeText("zz-no-matches")
        try captureCoverage(scope: palette, owner: "command_palette", route: "commands", tag: "no-matches",
            sentinel: palette.staticTexts["No matching commands or settings"], anchors: ["command_palette.search"],
            absent: rows.map(command))
        palette.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(palette.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "command_palette", tag: "escape")
        // Reopening must retire the old host, not collide with its stable IDs.
        guard let reopened = openPalette(app) else { return }
        try captureCoverage(scope: reopened, owner: "command_palette", route: "commands", tag: "reopened",
            sentinel: reopened.textFields["Search commands and settings"],
            anchors: ["command_palette.search"] + rows.map(command))
        reopened.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(reopened.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "command_palette", tag: "reopened-escape")
    }

    // MARK: - about (+ expanded licence disclosure)

    @MainActor
    func testCatalogCoverageAboutAndLicenceDisclosure() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard let palette = openPalette(app) else { return }
        palette.typeText("about")
        XCTAssertTrue(palette.buttons["About Softmax"].waitForExistence(timeout: 5))
        palette.typeKey(.return, modifierFlags: [])
        let about = app.windows["About Softmax"]
        let sentinel = about.staticTexts["Softmax for Mac"]
        let base = ["about.copy_version", "about.support", "about.source", "about.licenses"]
        let expecting: [String: (role: String, verbs: [String], sensitive: Bool)] = [
            "about.copy_version": (role: "button", verbs: ["press"], sensitive: false),
            "about.licenses": (role: "disclosure", verbs: ["toggle"], sensitive: false)]
        try captureCoverage(scope: about, owner: "about", route: "about", tag: "collapsed",
            sentinel: sentinel, anchors: base, absent: ["about.sparkle_license"], expecting: expecting)
        let triangles = about.disclosureTriangles
        XCTAssertEqual(triangles.count, 1, "About must own exactly one native disclosure triangle")
        let triangle = triangles.firstMatch
        XCTAssertTrue(toggleDisclosure(triangle, expect: 1), "licence disclosure did not expand")
        try captureCoverage(scope: about, owner: "about", route: "about", tag: "expanded",
            sentinel: about.links["about.sparkle_license"],
            anchors: base + ["about.sparkle_license"], expecting: expecting)
        XCTAssertTrue(toggleDisclosure(triangle, expect: 0), "licence disclosure did not collapse")
        XCTAssertTrue(about.descendants(matching: .any).matching(identifier: "about.sparkle_license")
            .firstMatch.waitForNonExistence(timeout: 5))
        try captureCoverage(scope: about, owner: "about", route: "about", tag: "collapsed-again",
            sentinel: sentinel, anchors: base, absent: ["about.sparkle_license"], expecting: expecting)
        // Links are never clicked (OpenURL would leave the app).
    }

    // MARK: - keyboard_shortcuts (Settings sheet)

    @MainActor
    func testCatalogCoverageKeyboardShortcutsSheet() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard let settings = openSettings(app) else { return }
        settings.buttons["settings.shortcuts.open"].click()
        let sheet = app.sheets.firstMatch
        try captureCoverage(scope: sheet, owner: "keyboard_shortcuts", route: "shortcuts", tag: "open",
            sentinel: sheet.staticTexts["Keyboard shortcuts"], anchors: ["keyboard_shortcuts.done"],
            expecting: ["keyboard_shortcuts.done": (role: "button", verbs: ["press"], sensitive: false)])
        sheet.buttons["keyboard_shortcuts.done"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "keyboard_shortcuts", tag: "done")
    }

    // MARK: - face (borderless NSPanel; demo / compact dynamic states)

    @MainActor
    func testCatalogCoverageFacePanelStates() throws {
        let app = try launchProbed(["--show-face"])
        defer { finish(app) }
        let face = app.dialogs["Softmax Face"]
        let expecting = { (ids: [String]) -> [String: (role: String, verbs: [String], sensitive: Bool)] in
            Dictionary(uniqueKeysWithValues: ids.map { ($0, (role: "button", verbs: ["press"], sensitive: false)) })
        }
        let full = ["face.demo_toggle", "face.stop", "face.compact_toggle", "face.hide"]
        try captureCoverage(scope: face, owner: "face", route: "face", tag: "expanded",
            sentinel: face.buttons["face.compact_toggle"], anchors: full, expecting: expecting(full))
        face.buttons["face.demo_toggle"].click()
        try captureCoverage(scope: face, owner: "face", route: "face", tag: "demo-running",
            sentinel: face.staticTexts["Simulated demo · no audio"], anchors: full, expecting: expecting(full))
        face.buttons["face.compact_toggle"].click()
        XCTAssertTrue(face.buttons["face.demo_toggle"].waitForNonExistence(timeout: 5))
        try captureCoverage(scope: face, owner: "face", route: "face", tag: "compact",
            sentinel: face.buttons["face.compact_toggle"], anchors: ["face.compact_toggle", "face.hide"],
            absent: ["face.demo_toggle", "face.stop"], expecting: expecting(["face.compact_toggle", "face.hide"]))
        face.buttons["face.compact_toggle"].click()
        XCTAssertTrue(face.buttons["face.demo_toggle"].waitForExistence(timeout: 5))
        try captureCoverage(scope: face, owner: "face", route: "face", tag: "re-expanded",
            sentinel: face.buttons["face.compact_toggle"], anchors: full, expecting: expecting(full))
        face.buttons["face.hide"].click()
        XCTAssertTrue(face.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "face", tag: "hide")
        guard let palette = openPalette(app) else { return }
        // "face" also matches Settings/General keywords, which precedes Open Face.
        // Select the exact native command rather than relying on filtered ordering.
        palette.typeText("face")
        let openFace = palette.buttons["command_palette.command.face"]
        XCTAssertTrue(openFace.waitForExistence(timeout: 5))
        openFace.click()
        try captureCoverage(scope: face, owner: "face", route: "face", tag: "reshown",
            sentinel: face.buttons["face.compact_toggle"], anchors: full, expecting: expecting(full))
        face.buttons["face.hide"].click()
        XCTAssertTrue(face.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "face", tag: "reshown-hide")
    }


    // MARK: - orb (one real button owning one secondary custom action)

    /// The secondary gesture is not a second AX node. Admit that one semantic
    /// mapping only with independently sampled AppKit ownership and the exact
    /// native custom-action multiset. Never subtract a registry-only gesture.
    private func orbActionOwnerFailures(nodeIDs: [String], ownerIDs: [String],
        actions: [String], registered: Set<String>) -> [String] {
        var failures = catalogMembershipFailures(actual: nodeIDs, registered: ["orb.open_chat"])
        if ownerIDs != ["orb.open_chat"] { failures.append("wrong-action-owner") }
        if actions != ["Open Voice"] { failures.append("wrong-custom-actions") }
        if registered != ["orb.open_chat", "orb.open_voice"] { failures.append("wrong-registrations") }
        return failures.sorted()
    }

    func testOrbActionOwnerComparatorFailsClosed() {
        let registered: Set<String> = ["orb.open_chat", "orb.open_voice"]
        XCTAssertEqual(orbActionOwnerFailures(nodeIDs: ["orb.open_chat"], ownerIDs: ["orb.open_chat"],
            actions: ["Open Voice"], registered: registered), [])
        for nodes in [[], ["orb.open_chat", ""], ["orb.open_chat", "orb.open_chat"]] {
            XCTAssertFalse(orbActionOwnerFailures(nodeIDs: nodes, ownerIDs: ["orb.open_chat"],
                actions: ["Open Voice"], registered: registered).isEmpty)
        }
        for owners in [[], ["other"], ["orb.open_chat", "orb.open_chat"]] {
            XCTAssertTrue(orbActionOwnerFailures(nodeIDs: ["orb.open_chat"], ownerIDs: owners,
                actions: ["Open Voice"], registered: registered).contains("wrong-action-owner"))
        }
        for actions in [[], ["Open Voice", "Open Voice"], ["Open Voice", "Unknown action"]] {
            XCTAssertTrue(orbActionOwnerFailures(nodeIDs: ["orb.open_chat"], ownerIDs: ["orb.open_chat"],
                actions: actions, registered: registered).contains("wrong-custom-actions"))
        }
        XCTAssertTrue(orbActionOwnerFailures(nodeIDs: ["orb.open_chat"], ownerIDs: ["orb.open_chat"],
            actions: ["Open Voice"], registered: ["orb.open_chat"]).contains("wrong-registrations"))
    }

    @MainActor
    private func captureOrbOwner(_ app: XCUIApplication, tag: String) throws {
        let fresh = try XCTUnwrap(try freshProbe("orb-action-owner-" + tag))
        let raw = XCTAttachment(data: fresh.bytes, uniformTypeIdentifier: "public.json")
        raw.name = "orb-action-owner-" + tag; raw.lifetime = .keepAlways; add(raw)
        // Scope the effective AX node to the same native panel sampled by
        // the probe; a button in another window cannot satisfy ownership.
        let panel = app.dialogs["softmax.orb"]
        XCTAssertTrue(panel.waitForExistence(timeout: 5))
        let button = panel.buttons["orb.open_chat"]
        let hierarchy = XCTAttachment(string: app.debugDescription)
        hierarchy.name = "orb-action-owner-" + tag + "-native-hierarchy"
        hierarchy.lifetime = .keepAlways; add(hierarchy)
        XCTAssertFalse(fresh.probe.registrationFailed)
        let owners = fresh.probe.nativeOrbOwners.filter { $0.windowVisible }
        XCTAssertEqual(owners.count, 1, "exactly one native panel/action owner is required")
        let owner = try XCTUnwrap(owners.first)
        XCTAssertTrue(owner.rootIsButton)
        // The raw NSView accessor is diagnostic only: exact de9eab3 native
        // evidence reports AXUnknown here while both independent XCUI trees
        // expose this owner as a Button. Assert the effective external AX role,
        // not AppKit's raw owner/cell accessor. Never infer it from registration.
        XCTAssertEqual(button.elementType, .button)
        XCTAssertTrue(owner.rootEnabled)
        XCTAssertFalse(owner.rootHidden)
        XCTAssertTrue(button.exists)
        XCTAssertTrue(button.isEnabled)
        // Enumerate every actionable descendant of the independently discovered
        // native orb panel, not only nodes matching registered identifiers.
        // Exact b764 native hierarchy: Dialog, identifier softmax.orb,
        // title Softmax Orb. Do not guess an XCUI parent API or scope to app.
        var nodeIDs: [String] = []
        for type in coverageTypes {
            nodeIDs += panel.descendants(matching: type).allElementsBoundByIndex.map { $0.identifier }
        }
        let entries = fresh.probe.registrations.filter { $0.window == "orb" }
        XCTAssertEqual(entries.count, 2)
        XCTAssertEqual(orbActionOwnerFailures(nodeIDs: nodeIDs, ownerIDs: owners.compactMap { $0.rootID },
            actions: owner.customActions, registered: Set(entries.map { $0.id })), [])
        for entry in entries {
            XCTAssertEqual(entry.route, "orb")
            XCTAssertEqual(entry.role, entry.id == "orb.open_voice" ? "gesture" : "button")
            XCTAssertEqual(entry.verbs, ["press"])
            XCTAssertTrue(entry.enabled); XCTAssertTrue(entry.visible); XCTAssertFalse(entry.sensitive)
        }
    }

    @MainActor
    func testCatalogCoverageOrbNativeCustomActionOwnerAndRemount() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard enableOrb(app) else { XCTFail("orb did not appear after native Settings toggle"); return }
        try captureOrbOwner(app, tag: "shown")
        app.buttons["orb.open_chat"].rightClick()
        let chat = app.dialogs["Softmax Conversation"]
        XCTAssertTrue(chat.staticTexts["Use the push-to-talk hotkey to capture audio. Runtime speech delivery is not connected yet."]
            .waitForExistence(timeout: 5))
        let toggle = app.windows["Softmax Settings"].checkBoxes["floatingOrbToggle"]
        toggle.click()
        XCTAssertTrue(app.buttons["orb.open_chat"].waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "orb", tag: "hidden")
        let hidden = try XCTUnwrap(try freshProbe("orb-native-hidden"))
        XCTAssertTrue(hidden.probe.nativeOrbOwners.allSatisfy { !$0.windowVisible })
        XCTAssertFalse(hidden.probe.registrations.contains { $0.window == "orb" }, "both mounted actions must retire")
        toggle.click()
        XCTAssertTrue(app.buttons["orb.open_chat"].waitForExistence(timeout: 5))
        try captureOrbOwner(app, tag: "remounted")
        app.buttons["orb.open_chat"].rightClick()
        XCTAssertTrue(chat.staticTexts["Use the push-to-talk hotkey to capture audio. Runtime speech delivery is not connected yet."]
            .waitForExistence(timeout: 5), "remounted secondary mouse command must still enter the real voice route")
    }

    // MARK: - chat / voice (titled NSPanel; SwiftUI Menu popup)

    @MainActor
    func testCatalogCoverageChatMenuAndVoiceRoutes() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard enableOrb(app) else { XCTFail("orb did not appear after the native Settings toggle"); return }
        let orbButton = app.buttons["orb.open_chat"]
        orbButton.click()
        let chat = app.dialogs["Softmax Conversation"]
        try captureCoverage(scope: chat, owner: "chat", route: "chat", tag: "chat",
            sentinel: chat.textViews["Message draft"], anchors: ["chat.mode", "chat.draft", "chat.send"],
            expecting: ["chat.mode": (role: "picker", verbs: ["select"], sensitive: false),
                        "chat.draft": (role: "text_editor", verbs: ["type_text"], sensitive: false),
                        "chat.send": (role: "button", verbs: ["press"], sensitive: false)])
        // Each real segmented choice and the menu trigger must carry their own IDs.
        XCTAssertEqual(chat.radioButtons.matching(identifier: "chat.mode.chat").count, 1)
        XCTAssertEqual(chat.radioButtons.matching(identifier: "chat.mode.voice").count, 1)
        // Dynamic: the ellipsis Menu, opened by a real click. Registered side is
        // restricted to the two menu members; the AX side is the open menu's items.
        let popups = chat.popUpButtons, menuButtons = chat.menuButtons
        let trigger = popups.count > 0 ? popups.firstMatch : menuButtons.firstMatch
        if trigger.waitForExistence(timeout: 5) {
            trigger.click()
            let menu = trigger.menus.firstMatch
            try captureCoverage(scope: menu, owner: "chat", route: "chat", tag: "menu-open",
                sentinel: menu, anchors: ["chat.clear_draft", "chat.hide_orb"], types: [.menuItem],
                restrictRegisteredTo: ["chat.clear_draft", "chat.hide_orb"])
            app.typeKey(.escape, modifierFlags: [])
            XCTAssertTrue(menu.waitForNonExistence(timeout: 5))
            XCTAssertTrue(chat.exists, "dismissing the menu must not close the conversation")
            // Same owner and route before any secondary gesture: discriminate a close-time
            // leak from a later route-change remount, with the full strict census unchanged.
            try captureCoverage(scope: chat, owner: "chat", route: "chat", tag: "menu-closed",
                sentinel: chat.textViews["Message draft"], anchors: ["chat.mode", "chat.draft", "chat.send"],
                absent: ["chat.clear_draft", "chat.hide_orb"],
                expecting: ["chat.mode": (role: "picker", verbs: ["select"], sensitive: false),
                            "chat.draft": (role: "text_editor", verbs: ["type_text"], sensitive: false),
                            "chat.send": (role: "button", verbs: ["press"], sensitive: false)])
            // Genuine native selection must survive NSMenu's close-before-action order.
            let draft = chat.textViews["Message draft"]
            draft.click()
            draft.typeText("ordinary-menu-selection-canary")
            XCTAssertEqual(draft.value as? String, "ordinary-menu-selection-canary")
            XCTAssertEqual(trigger.identifier, "chat.menu")
            trigger.click()
            let selectedMenu = trigger.menus.firstMatch
            XCTAssertTrue(selectedMenu.menuItems["chat.clear_draft"].waitForExistence(timeout: 5))
            selectedMenu.menuItems["chat.clear_draft"].click()
            XCTAssertTrue(selectedMenu.waitForNonExistence(timeout: 5))
            XCTAssertTrue(waitUntil { (draft.value as? String) == "" }, "native Clear draft selection must run")
            let selection = try captureCoverage(scope: chat, owner: "chat", route: "chat", tag: "menu-selected",
                sentinel: draft, anchors: ["chat.mode", "chat.mode.chat", "chat.mode.voice", "chat.menu", "chat.draft", "chat.send"],
                absent: ["chat.clear_draft", "chat.hide_orb"])
            let diagnostics = try XCTUnwrap(selection?.probe.menuDiagnostics)
            XCTAssertEqual(diagnostics.dropped, 0, "truncated native-order evidence is not a diagnosis")
            XCTAssertGreaterThanOrEqual(diagnostics.events.filter { $0 == "open" }.count, 2)
        } else {
            XCTFail("conversation menu trigger not exposed by the AX tree: \(chat.debugDescription)")
        }
        // Voice route via the orb's real secondary gesture. No permission button is pressed.
        orbButton.rightClick()
        try captureCoverage(scope: chat, owner: "chat", route: "voice", tag: "voice",
            sentinel: chat.staticTexts["Use the push-to-talk hotkey to capture audio. Runtime speech delivery is not connected yet."],
            anchors: ["chat.mode", "chat.voice.microphone_settings", "chat.voice.refresh_permissions"],
            absent: ["chat.draft", "chat.send"],
            expecting: ["chat.voice.microphone_settings": (role: "button", verbs: ["press"], sensitive: true),
                        "chat.voice.refresh_permissions": (role: "button", verbs: ["press"], sensitive: false)])
    }

    // MARK: - passive HUD (actual presentation, not synthetic controls)

    private func probeField(_ value: CogletTypes.CBORValue, _ key: String) -> CogletTypes.CBORValue? {
        guard case .map(let entries) = value else { return nil }
        return entries.first { $0.key == key }?.value
    }

    private func passiveCoverageFailures(actual: [String], registered: Set<String>, anchored: Bool) -> [String] {
        var failures = catalogMembershipFailures(actual: actual, registered: registered)
        if !actual.isEmpty || !registered.isEmpty { failures.append("not-passive") }
        if !anchored { failures.append("missing-passive-anchor") }
        return failures.sorted()
    }

    func testPassiveCoverageCannotPassVacuouslyOrHideAnAction() {
        XCTAssertEqual(passiveCoverageFailures(actual: [], registered: [], anchored: true), [])
        XCTAssertEqual(passiveCoverageFailures(actual: [], registered: [], anchored: false), ["missing-passive-anchor"])
        XCTAssertFalse(passiveCoverageFailures(actual: ["unexpected"], registered: ["unexpected"], anchored: true).isEmpty)
        XCTAssertFalse(passiveCoverageFailures(actual: [""], registered: [], anchored: true).isEmpty)
        XCTAssertFalse(passiveCoverageFailures(actual: [], registered: ["stale"], anchored: true).isEmpty)
    }

    @MainActor
    private func snapshotHUD(_ probe: CoverageProbe, state: String, visible: Bool) throws {
        XCTAssertFalse(probe.registrationFailed)
        XCTAssertTrue(probe.presentationFixtureEnabled)
        XCTAssertFalse(probe.unqualifiedModal)
        let bytes = try XCTUnwrap(probe.snapshot, "actual appSnapshot unavailable")
        let snapshot = try CogletTypes.CBORCodec.decodeProfile(Array(bytes))
        XCTAssertEqual(probeField(snapshot, "revision"), .unsigned(probe.revision))
        let hud = try XCTUnwrap(probeField(snapshot, "hud"))
        XCTAssertEqual(probeField(hud, "state"), .text(state))
        XCTAssertEqual(probeField(hud, "visible"), .boolean(visible))
        XCTAssertEqual(probeField(hud, "elapsed_ms"), .unsigned(12_000))
        XCTAssertEqual(probeField(hud, "level"), .unsigned(500))
        guard case .array(let windows) = probeField(snapshot, "windows") else {
            return XCTFail("actual appSnapshot windows missing")
        }
        let matches = windows.filter { probeField($0, "window") == .text("hud") }
        XCTAssertEqual(matches.count, 1)
        let window = try XCTUnwrap(matches.first)
        XCTAssertEqual(probeField(window, "open"), .boolean(visible))
        XCTAssertEqual(probeField(window, "route"), visible ? .text("hud") : .null)
        XCTAssertTrue(probe.registrations.filter { $0.window == "hud" }.isEmpty,
            "passive HUD must not fabricate registry controls")
    }

    @MainActor
    func testCatalogCoveragePassiveHUDStatesAndHide() throws {
        let app = try launchProbed(["--catalog-presentation-fixture"])
        defer { finish(app) }
        XCTAssertTrue(app.windows["Welcome to Softmax"].waitForExistence(timeout: 10))
        for (state, title) in [("listening", "Listening · release to send"), ("thinking", "Thinking"),
                               ("speaking", "Speaking · Esc to stop"), ("offline", "Hub disconnected"),
                               ("error", "Audio stopped · check Settings")] {
            _ = try XCTUnwrap(try freshProbe("hud-present-" + state, presentation: state))
            // A borderless native panel may be exposed as window or dialog.
            // Both candidates retain the EXACT product window identifier.
            let windows = app.windows.matching(identifier: "softmax.hud")
            let dialogs = app.dialogs.matching(identifier: "softmax.hud")
            guard waitUntil(5, { windows.count + dialogs.count == 1 }) else {
                let hierarchy = XCTAttachment(string: app.debugDescription)
                hierarchy.name = "hud-" + state + "-discovery"; hierarchy.lifetime = .keepAlways; add(hierarchy)
                return XCTFail("expected one actual HUD panel, not an application-wide text match")
            }
            let panel = windows.count == 1 ? windows.firstMatch : dialogs.firstMatch
            let anchor = panel.staticTexts[title]
            XCTAssertTrue(anchor.waitForExistence(timeout: 5))
            let hierarchy = XCTAttachment(string: panel.debugDescription)
            hierarchy.name = "hud-" + state + "-hierarchy"; hierarchy.lifetime = .keepAlways; add(hierarchy)
            var actual: [String] = []
            for type in coverageTypes {
                actual += panel.descendants(matching: type).allElementsBoundByIndex.map(\.identifier)
            }
            let fresh = try XCTUnwrap(try freshProbe("hud-census-" + state))
            let raw = XCTAttachment(data: fresh.bytes, uniformTypeIdentifier: "public.json")
            raw.name = "hud-" + state + "-snapshot"; raw.lifetime = .keepAlways; add(raw)
            XCTAssertEqual(passiveCoverageFailures(actual: actual,
                registered: Set(fresh.probe.registrations.filter { $0.window == "hud" }.map(\.id)),
                anchored: anchor.exists && !panel.frame.isEmpty), [])
            if state == "listening" {
                XCTAssertTrue(panel.staticTexts["00:12"].exists)
                XCTAssertEqual(panel.progressIndicators.count, 1)
                XCTAssertEqual(panel.progressIndicators.firstMatch.label, "Microphone level")
            } else { XCTAssertEqual(panel.progressIndicators.count, 0) }
            try snapshotHUD(fresh.probe, state: state, visible: true)
        }
        // Stable error -> idle hides immediately; no PTT, microphone or timer fake.
        let hidden = try XCTUnwrap(try freshProbe("hud-idle-hidden", presentation: "idle"))
        try snapshotHUD(hidden.probe, state: "error", visible: false)
        XCTAssertTrue(app.dialogs["softmax.hud"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.windows["softmax.hud"].waitForNonExistence(timeout: 5))
        // Listening -> idle exercises the real cancellation and its real hide timer.
        _ = try XCTUnwrap(try freshProbe("hud-before-cancel", presentation: "listening"))
        _ = try XCTUnwrap(try freshProbe("hud-cancel", presentation: "idle"))
        XCTAssertTrue(waitUntil(5, {
            !app.dialogs["softmax.hud"].exists && !app.windows["softmax.hud"].exists
        }))
        let cancelled = try XCTUnwrap(try freshProbe("hud-cancelled-hidden"))
        try snapshotHUD(cancelled.probe, state: "cancelled", visible: false)
    }

    @MainActor
    func testCatalogPresentationRequiresDistinctSelector() throws {
        let app = try launchProbed()
        defer { finish(app) }
        XCTAssertTrue(app.windows["Welcome to Softmax"].waitForExistence(timeout: 10))
        let ordinary = try XCTUnwrap(try freshProbe("presentation-not-selected", presentation: "listening"))
        XCTAssertFalse(ordinary.probe.presentationFixtureEnabled)
        let snapshot = try CogletTypes.CBORCodec.decodeProfile(Array(try XCTUnwrap(ordinary.probe.snapshot)))
        let ptt = try XCTUnwrap(probeField(snapshot, "ptt"))
        XCTAssertEqual(probeField(ptt, "state"), .text("idle"))
        XCTAssertEqual(probeField(ptt, "visible"), .boolean(false))
    }

    // MARK: - Quit (real OS-owned NSAlert, Cancel only)

    @MainActor
    func testCatalogCoverageQuitOSAlertCancelAndReopen() throws {
        let app = try launchProbed(["--catalog-presentation-fixture"])
        defer { finish(app) }
        XCTAssertTrue(app.windows["Welcome to Softmax"].waitForExistence(timeout: 10))
        let active = try XCTUnwrap(try freshProbe("quit-active-prerequisite", presentation: "thinking"))
        try snapshotHUD(active.probe, state: "thinking", visible: true)
        let statusItems = app.menuBars.descendants(matching: .statusItem)
            .matching(NSPredicate(format: "title BEGINSWITH %@", "Softmax, "))
        XCTAssertTrue(waitUntil(5, { statusItems.count == 1 }))
        for tag in ["open", "reopen"] {
            let quit = app.buttons["menu.quit"]
            if !quit.exists { statusItems.firstMatch.click() }
            XCTAssertTrue(quit.waitForExistence(timeout: 5))
            XCTAssertTrue(quit.isEnabled)
            quit.click() // Real shared user handler; never invoke via adapter.
            let message = "Quit and stop this conversation?"
            let alerts = app.alerts.containing(.staticText, identifier: message)
            let dialogs = app.dialogs.containing(.staticText, identifier: message)
            guard waitUntil(5, { alerts.count + dialogs.count == 1 }) else {
                let hierarchy = XCTAttachment(string: app.debugDescription)
                hierarchy.name = "quit-" + tag + "-discovery"; hierarchy.lifetime = .keepAlways; add(hierarchy)
                return XCTFail("active-state Quit did not present actual NSAlert")
            }
            let alert = alerts.count == 1 ? alerts.firstMatch : dialogs.firstMatch
            let hierarchy = XCTAttachment(string: alert.debugDescription)
            hierarchy.name = "quit-" + tag + "-OS-alert"; hierarchy.lifetime = .keepAlways; add(hierarchy)
            XCTAssertTrue(alert.staticTexts["Quit and stop this conversation?"].exists)
            XCTAssertTrue(alert.staticTexts["Unsent audio will be discarded and speech will stop."].exists)
            // Exact20ff41b native hierarchy exposes NSAlert button titles,
            // not labels (6F1AD3ED-5318-4C6D-83E7-B22649E7DE3C.txt).
            let buttons = alert.buttons.allElementsBoundByIndex
            XCTAssertEqual(buttons.map(\.title).sorted(), ["Cancel", "Quit Softmax"])
            XCTAssertEqual(buttons.map(\.identifier).sorted(), ["action-button-1", "action-button-2"])
            XCTAssertTrue(alert.buttons["Cancel"].isEnabled)
            XCTAssertTrue(alert.buttons["Quit Softmax"].isEnabled)
            for type in coverageTypes where type != .button {
                XCTAssertEqual(alert.descendants(matching: type).count, 0, "unexpected OS alert actionable role")
            }
            // Specifically identified OS-owned dialog, not app semantic controls.
            // NEVER click Quit Softmax: Cancel must preserve the process and state.
            alert.buttons["Cancel"].click()
            XCTAssertTrue(alert.waitForNonExistence(timeout: 5))
            XCTAssertTrue(app.state == .runningForeground || app.state == .runningBackground)
            let live = try XCTUnwrap(try freshProbe("quit-" + tag + "-cancel-live"))
            try snapshotHUD(live.probe, state: "thinking", visible: true)
            XCTAssertFalse(live.probe.registrations.contains { $0.window == "quit_confirmation" },
                "OS alert must not leave fabricated semantic mounts")
        }
    }

    // MARK: - sign_out_confirmation (startup error only, Cancel only)

    private func assertSignOutStartupError(_ probe: CoverageProbe, tag: String) throws {
        let witness = try XCTUnwrap(probe.signOutFixture, "missing isolated startup-error witness: " + tag)
        XCTAssertEqual(witness.identityLoads, 1, tag)
        XCTAssertEqual(witness.storageMutations, 0, tag)
        XCTAssertEqual(witness.linkStarts, 0, tag)
        XCTAssertEqual(witness.linkConnects, 0, tag)
        // start() error cleanup and explicit stop(); no retry or confirm effect.
        XCTAssertEqual(witness.linkStops, 2, tag)
        XCTAssertTrue(witness.startupError, tag)
        XCTAssertTrue(witness.canSignOut, tag)
        XCTAssertTrue(witness.identityAbsent, tag)
        XCTAssertTrue(witness.pairingAbsent, tag)
        XCTAssertTrue(witness.offline, tag)
    }

    @MainActor
    func testCatalogCoverageSignOutConfirmationCancelAndReopen() throws {
        let app = try launchProbed(["--catalog-sign-out-startup-error"])
        defer { finish(app) }
        guard let settings = openSettings(app) else { return }
        settings.buttons["settings.tab.hub"].click()
        let signOut = settings.buttons["settings.hub.sign_out"]
        guard signOut.waitForExistence(timeout: 5), signOut.isEnabled else {
            let evidence = XCTAttachment(string: settings.debugDescription)
            evidence.name = "sign-out-startup-error-entry"; evidence.lifetime = .keepAlways; add(evidence)
            return XCTFail("real startup error did not expose the actual Hub Sign out button")
        }
        let initial = try XCTUnwrap(try freshProbe("sign-out-startup-error"))
        try assertSignOutStartupError(initial.probe, tag: "before-sheet")
        XCTAssertFalse(initial.probe.registrations.contains { $0.window == "sign_out_confirmation" })
        let ids = ["hub.sign_out.cancel", "hub.sign_out.confirm"]
        let expecting: [String: (role: String, verbs: [String], sensitive: Bool)] = [
            ids[0]: (role: "button", verbs: ["press"], sensitive: false),
            ids[1]: (role: "button", verbs: ["press"], sensitive: true)]
        for tag in ["open", "reopened"] {
            // Real Settings/Hub user action, never an adapter-forced sheet.
            signOut.click()
            let sheet = app.sheets.firstMatch
            guard sheet.waitForExistence(timeout: 5) else {
                let evidence = XCTAttachment(string: app.debugDescription)
                evidence.name = "sign-out-" + tag + "-sheet-discovery"; evidence.lifetime = .keepAlways; add(evidence)
                return XCTFail("native Sign out button did not open its actual sheet")
            }
            let hierarchy = XCTAttachment(string: sheet.debugDescription)
            hierarchy.name = "sign-out-" + tag + "-native-hierarchy"; hierarchy.lifetime = .keepAlways; add(hierarchy)
            let result = try XCTUnwrap(try captureCoverage(scope: sheet, owner: "sign_out_confirmation",
                route: "sign_out", tag: tag, sentinel: sheet.buttons[ids[0]], anchors: ids, expecting: expecting))
            // Full independent actionable census: no type narrowing, registry
            // intersection, scrollbar exemption or missing/extra control waiver.
            XCTAssertEqual(result.actual.sorted(), ids.sorted(), tag)
            XCTAssertEqual(result.entries.map(\.id).sorted(), ids.sorted(), tag)
            XCTAssertEqual(sheet.descendants(matching: .button).allElementsBoundByIndex.map(\.identifier).sorted(),
                ids.sorted(), tag)
            for entry in result.entries { XCTAssertTrue(entry.visible && entry.enabled, tag) }
            try assertSignOutStartupError(result.probe, tag: tag)
            // The sensitive confirmation is inventoried only. NEVER click it.
            sheet.buttons[ids[0]].click()
            XCTAssertTrue(sheet.waitForNonExistence(timeout: 5), tag)
            let retired = try XCTUnwrap(try freshProbe("sign-out-" + tag + "-cancel-retired"))
            let evidence = XCTAttachment(data: retired.bytes, uniformTypeIdentifier: "public.json")
            evidence.name = "sign-out-" + tag + "-cancel-retired-registry"; evidence.lifetime = .keepAlways; add(evidence)
            XCTAssertFalse(retired.probe.registrationFailed, tag)
            XCTAssertEqual(retired.probe.registrations.filter { $0.window == "sign_out_confirmation" }.map(\.id), [],
                "Cancel must retire the mounts, not just mark them invisible: " + tag)
            try assertSignOutStartupError(retired.probe, tag: tag + "-cancelled")
            XCTAssertTrue(signOut.exists && signOut.isEnabled, tag)
        }
    }

    @MainActor
    func testCatalogSignOutFixtureIsNotSelectedByDefault() throws {
        let app = try launchProbed()
        defer { finish(app) }
        guard let settings = openSettings(app) else { return }
        settings.buttons["settings.tab.hub"].click()
        XCTAssertTrue(settings.buttons["settings.hub.pair"].waitForExistence(timeout: 5))
        let fresh = try XCTUnwrap(try freshProbe("sign-out-default-no-fixture"))
        XCTAssertNil(fresh.probe.signOutFixture)
        XCTAssertFalse(settings.buttons["settings.hub.sign_out"].exists)
        XCTAssertFalse(fresh.probe.registrations.contains { $0.window == "sign_out_confirmation" })
    }

    // MARK: - hub_pairing (sheet; expanded manual disclosure) from both hosts

    @MainActor
    private func pairingSheetCoverage(_ app: XCUIApplication, prefix: String, host: String) throws {
        let sheet = app.sheets.firstMatch
        let code = prefix + ".pairing.code", manualID = prefix + ".pairing.manual"
        let fixed = [code, manualID, prefix + ".pairing.import_qr", prefix + ".pairing.cancel", prefix + ".pairing.connect"]
        let manualFields = ["router_name", "router_node", "router_addresses", "relay_url", "invitation"]
            .map { prefix + ".pairing." + $0 }
        let verbs: (String, String, Bool) -> (role: String, verbs: [String], sensitive: Bool) = { ($0, [$1], $2) }
        let expecting: [String: (role: String, verbs: [String], sensitive: Bool)] = [
            code: verbs("secure_field", "type_text", true), manualID: verbs("disclosure", "toggle", true),
            prefix + ".pairing.import_qr": verbs("button", "press", true), prefix + ".pairing.cancel": verbs("button", "press", false),
            prefix + ".pairing.connect": verbs("button", "press", true)]
        try captureCoverage(scope: sheet, owner: "hub_pairing", route: "code", tag: host + "-collapsed",
            sentinel: sheet.staticTexts["Pair router"], anchors: fixed, absent: manualFields, expecting: expecting)
        // Expanded manual disclosure through its real native chevron (no adapter toggle).
        let identified = sheet.disclosureTriangles[manualID]
        let triangle = identified.exists ? identified
            : sheet.descendants(matching: .any).matching(identifier: manualID).firstMatch.disclosureTriangles.firstMatch
        guard toggleDisclosure(triangle, expect: 1) else { XCTFail("manual disclosure did not expand: " + host); return }
        XCTAssertEqual(sheet.textFields.matching(identifier: manualID).count, 0)
        XCTAssertEqual(sheet.secureTextFields.matching(identifier: manualID).count, 0)
        var manualExpecting = expecting
        for id in manualFields {
            manualExpecting[id] = verbs(id.hasSuffix("invitation") ? "secure_field" : "text_field", "type_text", true)
        }
        try captureCoverage(scope: sheet, owner: "hub_pairing", route: "manual", tag: host + "-expanded",
            sentinel: sheet.textFields[prefix + ".pairing.router_name"], anchors: fixed + manualFields,
            expecting: manualExpecting)
        guard toggleDisclosure(triangle, expect: 0) else { XCTFail("manual disclosure did not collapse: " + host); return }
        XCTAssertTrue(sheet.textFields[prefix + ".pairing.router_name"].waitForNonExistence(timeout: 5))
        try captureCoverage(scope: sheet, owner: "hub_pairing", route: "code", tag: host + "-collapsed-again",
            sentinel: sheet.staticTexts["Pair router"], anchors: fixed, absent: manualFields, expecting: expecting)
        // Nothing is typed, imported or connected: Cancel is the only action taken.
        sheet.buttons[prefix + ".pairing.cancel"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        try assertNoVisibleRegistrations(window: "hub_pairing", tag: host + "-cancel")
    }

    @MainActor
    func testCatalogCoveragePairingSheetFromOnboardingAndSettings() throws {
        let app = try launchProbed()
        defer { finish(app) }
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["onboarding.continue"].click()
        guard onboarding.staticTexts["Let Softmax hear you."].waitForExistence(timeout: 5) else {
            XCTFail("onboarding permissions step did not appear"); return
        }
        onboarding.buttons["onboarding.continue"].click()
        let onboardingPair = onboarding.buttons["onboarding.hub.pair"]
        guard onboardingPair.waitForExistence(timeout: 5) else { XCTFail("onboarding pairing entry missing"); return }
        onboardingPair.click()
        try pairingSheetCoverage(app, prefix: "onboarding.hub", host: "onboarding")
        onboarding.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.buttons["settings.tab.hub"].click()
        let settingsPair = settings.buttons["settings.hub.pair"]
        guard settingsPair.waitForExistence(timeout: 5) else { XCTFail("settings pairing entry missing"); return }
        settingsPair.click()
        try pairingSheetCoverage(app, prefix: "settings.hub", host: "settings")
    }
}

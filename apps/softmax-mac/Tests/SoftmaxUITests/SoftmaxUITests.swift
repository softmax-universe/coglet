import AppKit
import CryptoKit
import XCTest

final class SoftmaxUITests: XCTestCase {
    private func browserOriginRemovalID(_ origin: String, list: String = "origin") -> String {
        "settings.connectedapps.\(list).remove." + SHA256.hash(data: Data(origin.utf8))
            .map { String(format: "%02x", $0) }.joined()
    }
    // Local debug-test evidence, NOT a product wire model or an observation grant.
    private struct CatalogProbe: Decodable {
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
    }

    private func catalogMembershipFailures(actual: [String], registered: Set<String>) -> [String] {
        var failures: [String] = []
        let occurrences = Dictionary(grouping: actual, by: { $0 })
        if occurrences[""] != nil { failures.append("empty-id") }
        for (id, instances) in occurrences where instances.count != 1 { failures.append("duplicate:" + id) }
        for id in Set(actual).subtracting(registered) { failures.append("unregistered:" + id) }
        for id in registered.subtracting(actual) { failures.append("missing-ax:" + id) }
        return failures.sorted()
    }

    /// Exercise the exact join used by native route captures. This manifest is
    /// not an exclusion list: every actual node still reaches the old comparator.
    func testMCPNativeOnlyCensusRejectsBoundaryAndMembershipMutations() {
        typealias Node = MCPNativeControlCensus.Node
        let native = MCPNativeControlCensus.expectedDefault(owner: "settings", route: "connectedapps", expanded: true)
        let check = "settings.coglets.mcp.check_installed"
        let disable = "settings.coglets.mcp.disable"
        let ordinary = Node(id: "settings.coglets.restart_runtime", role: "button", enabled: true)
        let good = native + [ordinary]
        func failures(_ actual: [Node], registered: Set<String> = ["settings.coglets.restart_runtime"],
                      expected: [Node]? = nil) -> [String] {
            let expected = expected ?? native
            return (catalogMembershipFailures(actual: actual.map(\.id),
                registered: registered.union(expected.map(\.id))) + MCPNativeControlCensus.failures(
                    actual: actual, allRegisteredIDs: registered, expected: expected)).sorted()
        }
        XCTAssertEqual(native.map(\.id).sorted(), [check, disable])
        XCTAssertEqual(failures(good), [])
        XCTAssertEqual(failures(good.filter { $0.id != disable }),
            ["missing-ax:" + disable, "native-only-count:" + disable])
        XCTAssertEqual(failures(good + [native[0]]),
            ["duplicate:" + check, "native-only-count:" + check])
        XCTAssertEqual(failures(good.map { $0.id == check ? Node(id: check, role: "textView", enabled: true) : $0 }),
            ["native-only-role:" + check])
        XCTAssertEqual(failures(good.map { $0.id == disable ? Node(id: disable, role: "button", enabled: true) : $0 }),
            ["native-only-enabled:" + disable])
        let unknown = "settings.coglets.mcp.not_reviewed"
        XCTAssertEqual(failures(good + [Node(id: unknown, role: "button", enabled: true)]),
            ["unregistered:" + unknown])
        XCTAssertEqual(failures(good, registered: [ordinary.id, check]), ["native-only-registered:" + check])
        // Also reject hidden/wrong-route registry entries, even when no native
        // control is expected in the census's current route.
        for id in MCPNativeControlCensus.allIDs {
            XCTAssertEqual(MCPNativeControlCensus.failures(actual: [], allRegisteredIDs: [id], expected: []),
                ["native-only-registered:" + id])
        }
        XCTAssertEqual(failures(good, registered: []), ["unregistered:" + ordinary.id])
        XCTAssertEqual(failures(good + [Node(id: "", role: "button", enabled: false)]), ["empty-id", "unregistered:"])
        let unmounted = "settings.coglets.mcp.review_enable"
        XCTAssertEqual(failures(good + [Node(id: unmounted, role: "button", enabled: false)]),
            ["unexpected-native-only:" + unmounted, "unregistered:" + unmounted])
        let checked = MCPNativeControlCensus.expectedChecked(runtimeRunning: true)
        let reviewed = Node(id: unmounted, role: "button", enabled: true)
        XCTAssertEqual(failures(good + [reviewed], expected: checked), [])
        XCTAssertEqual(failures(good + [reviewed], registered: [ordinary.id, reviewed.id], expected: checked),
            ["native-only-registered:" + reviewed.id])
        XCTAssertEqual(MCPNativeControlCensus.expectedDefault(owner: "settings", route: "general"), [])
        XCTAssertEqual(MCPNativeControlCensus.expectedDefault(owner: "onboarding", route: "connectedapps"), [])
    }

    /// macOS proof for an administrator-installed signed app with a fresh pinned
    /// runtime. The operator opens Settings and completes real device-owner auth.
    @MainActor func testSignedInstalledMCPSettingsAttachesUnconfiguredMetadata() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["SOFTMAX_MCP_NATIVE_UI"] == "1",
                          "requires the signed installed app and a person to authenticate")
        let app = XCUIApplication(bundleIdentifier: "com.softmax.app")
        app.activate()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 20), "Open Settings in the installed app")
        settings.buttons["settings.tab.connections"].click()
        let mcpDisclosure = settings.buttons["settings.connections.mcp_disclosure"]
        reveal(mcpDisclosure, in: settings.scrollViews.firstMatch)
        mcpDisclosure.click()
        let check = settings.buttons["settings.coglets.mcp.check_installed"]
        let review = settings.buttons["settings.coglets.mcp.review_enable"]
        let disable = settings.buttons["settings.coglets.mcp.disable"]
        XCTAssertFalse(review.exists)
        XCTAssertFalse(disable.isEnabled)
        reveal(check, in: settings.scrollViews.firstMatch)
        check.click()
        XCTAssertTrue(review.waitForExistence(timeout: 5))
        XCTAssertTrue(review.isEnabled, "the pinned runtime must be running")
        XCTAssertFalse(settings.buttons["settings.coglets.mcp.request_writes"].exists)
        reveal(review, in: settings.scrollViews.firstMatch)
        review.click()
        let sheet = settings.sheets.firstMatch
        XCTAssertTrue(sheet.buttons["Continue to authentication"].waitForExistence(timeout: 5))
        XCTAssertTrue(sheet.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "mcp.accounts, mcp.catalog")).firstMatch.exists)
        XCTAssertFalse(settings.staticTexts["Attached — no MCP servers or accounts configured"].exists)
        sheet.buttons["Cancel"].click()
        XCTAssertFalse(disable.isEnabled)
        reveal(review, in: settings.scrollViews.firstMatch)
        review.click()
        sheet.buttons["Continue to authentication"].click()
        let status = settings.staticTexts["Attached — no MCP servers or accounts configured"]
        XCTAssertTrue(status.waitForExistence(timeout: 60), "Complete device-owner authentication when prompted")
        XCTAssertTrue(disable.isEnabled)
        disable.click()
        XCTAssertTrue(settings.staticTexts["Off — local MCP is disabled"].waitForExistence(timeout: 5))
        XCTAssertFalse(disable.isEnabled)
    }

    /// Capture a fresh native presentation, never a mutation of prior evidence.
    @MainActor
    private func captureWelcomeCatalog(omitContinueRegistration: Bool = false) throws
        -> (probe: CatalogProbe, actual: [String]) {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-catalog-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--catalog-probe-directory", directory.path]
        if omitContinueRegistration {
            app.launchArguments.append("--catalog-omit-welcome-continue-registration")
        }
        app.launchEnvironment["TMPDIR"] = FileManager.default.temporaryDirectory.path
        app.launch()
        defer { app.terminate() }
        let window = app.windows["Welcome to Softmax"]
        XCTAssertTrue(window.waitForExistence(timeout: 10))
        let continueButton = window.buttons["onboarding.continue"]
        XCTAssertTrue(continueButton.waitForExistence(timeout: 5))
        XCTAssertEqual(window.buttons.matching(identifier: "onboarding.continue").count, 1)
        XCTAssertEqual(continueButton.label, "Continue")
        XCTAssertTrue(continueButton.isEnabled)
        XCTAssertTrue(continueButton.isHittable)
        func captureProbe(_ name: String) throws -> CatalogProbe {
            let nonce = UUID().uuidString
            try Data(nonce.utf8).write(to: directory.appendingPathComponent("request"), options: .atomic)
            let predicate = NSPredicate { _, _ in
                guard let data = try? Data(contentsOf: directory.appendingPathComponent("response.json")),
                      let probe = try? JSONDecoder().decode(CatalogProbe.self, from: data) else { return false }
                return probe.request == nonce
            }
            let waiter = XCTNSPredicateExpectation(predicate: predicate, object: nil)
            XCTAssertEqual(XCTWaiter.wait(for: [waiter], timeout: 5), .completed)
            let bytes = try Data(contentsOf: directory.appendingPathComponent("response.json"))
            let probe = try JSONDecoder().decode(CatalogProbe.self, from: bytes)
            XCTAssertEqual(probe.request, nonce)
            XCTAssertFalse(probe.registrationFailed, "an AX id cannot hide a refused registry mount")
            XCTAssertEqual(Set(probe.registrations.map(\.id)).count, probe.registrations.count)
            let attachment = XCTAttachment(data: bytes, uniformTypeIdentifier: "public.json")
            attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
            return probe
        }
        let mode = omitContinueRegistration ? "omitted" : "normal"
        let probe = try captureProbe("onboarding-welcome-" + mode + "-registry")
        let entries = probe.registrations.filter { $0.window == "onboarding" && $0.route == "welcome" }
        let ids = Set(entries.map(\.id))
        XCTAssertFalse(ids.isEmpty)
        let chrome = ["_XCUI:CloseWindow": "onboarding.titlebar.close",
                      "_XCUI:MinimizeWindow": "onboarding.titlebar.minimize",
                      "_XCUI:ZoomWindow": "onboarding.titlebar.zoom"]
        var seen: [String] = []
        let interactive: [XCUIElement.ElementType] = [.button, .checkBox, .switch, .segmentedControl, .radioButton, .popUpButton,
            .comboBox, .textField, .secureTextField, .textView, .slider, .stepper, .link, .disclosureTriangle]
        for type in interactive {
            for element in window.descendants(matching: type).allElementsBoundByIndex {
                let id = chrome[element.identifier] ?? element.identifier
                XCTAssertFalse(id.isEmpty, "interactive AX element lacks stable id: \(element.label)")
                // Missing native membership is diagnosed by the shared comparator,
                // not an early unwrap that would bypass the negative control.
                if type == .button, let registration = entries.first(where: { $0.id == id }) {
                    XCTAssertEqual(registration.role, "button")
                    XCTAssertTrue(registration.verbs.contains("press"))
                }
                seen.append(id)
            }
        }
        XCTAssertTrue(seen.contains("onboarding.continue"), "must exercise a real product control")
        // The SAME native button works by mouse and default Return, and its
        // registration follows each mounted route rather than leaking the hook.
        window.buttons["onboarding.continue"].click()
        XCTAssertTrue(window.staticTexts["Let Softmax hear you."].waitForExistence(timeout: 5))
        let permissions = try captureProbe("onboarding-permissions-" + mode + "-registry")
        XCTAssertFalse(permissions.registrations.contains { $0.window == "onboarding" && $0.route == "welcome" })
        XCTAssertEqual(permissions.registrations.filter {
            $0.id == "onboarding.continue" && $0.route == "permissions" && $0.visible && $0.enabled
        }.count, 1)
        window.buttons["onboarding.back"].click()
        XCTAssertTrue(window.staticTexts["Speak without switching apps."].waitForExistence(timeout: 5))
        let returned = try captureProbe("onboarding-returned-" + mode + "-registry")
        XCTAssertFalse(returned.registrations.contains { $0.window == "onboarding" && $0.route == "permissions" })
        XCTAssertEqual(returned.registrations.filter { $0.id == "onboarding.continue" }.count,
            omitContinueRegistration ? 0 : 1)
        window.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(window.staticTexts["Let Softmax hear you."].waitForExistence(timeout: 5))
        return (probe, seen)
    }

    /// First real AX/live-registry join, not full all-state catalog coverage.
    @MainActor
    func testCatalogCoverageOnboardingWelcome() throws {
        let capture = try captureWelcomeCatalog()
        let entries = capture.probe.registrations.filter { $0.window == "onboarding" && $0.route == "welcome" }
        let seen = capture.actual
        let visible = Set(entries.filter(\.visible).map(\.id))
        XCTAssertEqual(catalogMembershipFailures(actual: seen, registered: visible), [],
            "visible registry entries and actual AX ids must agree, without duplicate collapse")
        // Mutation of captured evidence, NOT a claim that the native mount was
        // removed: exercise the SAME checker with a real AX id but no membership.
        let missingRegistration = visible.subtracting(["onboarding.continue"])
        XCTAssertEqual(catalogMembershipFailures(actual: seen, registered: missingRegistration),
            ["unregistered:onboarding.continue"])
        XCTAssertEqual(catalogMembershipFailures(actual: seen + ["onboarding.continue"], registered: visible),
            ["duplicate:onboarding.continue"])
    }

    /// A real omitted mount must fail the exact checker used by the positive case.
    /// The fresh app still exposes and operates the native button; only membership differs.
    @MainActor
    func testCatalogCoverageDetectsNativeOmittedRegistration() throws {
        let normal = try captureWelcomeCatalog()
        let omitted = try captureWelcomeCatalog(omitContinueRegistration: true)
        func visible(_ probe: CatalogProbe) -> Set<String> {
            Set(probe.registrations.filter {
                $0.window == "onboarding" && $0.route == "welcome" && $0.visible
            }.map(\.id))
        }
        XCTAssertEqual(normal.actual.sorted(), omitted.actual.sorted(), "omission must preserve the complete AX multiset")
        XCTAssertEqual(catalogMembershipFailures(actual: normal.actual, registered: visible(normal.probe)), [])
        XCTAssertEqual(visible(omitted.probe), visible(normal.probe).subtracting(["onboarding.continue"]))
        XCTAssertEqual(catalogMembershipFailures(actual: omitted.actual, registered: visible(omitted.probe)),
            ["unregistered:onboarding.continue"])
    }

    @MainActor
    func testConnectedAppsNativePolicyControlsAndIsolation() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
        app.launch()
        defer { app.terminate() }
        let welcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 10))
        welcome.buttons["onboarding.continue"].click()
        welcome.buttons["onboarding.continue"].click()
        welcome.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.buttons["settings.tab.permissions"].click()
        XCTAssertFalse(settings.staticTexts["Browsers"].exists)
        settings.buttons["settings.tab.connections"].click()
        XCTAssertTrue(settings.staticTexts["Browsers"].waitForExistence(timeout: 5))
        for kind in ["chrome", "arc", "brave", "edge", "vivaldi"] {
            let toggle = settings.descendants(matching: .any)["settings.connectedapps.browser." + kind]
            XCTAssertTrue(toggle.exists, kind)
            // Only Chrome has verified release pins. Availability is not opt-in:
            // every browser still starts unchecked in this isolated policy fixture.
            XCTAssertEqual(toggle.isEnabled, kind == "chrome", kind)
            // Native AppKit checkboxes expose their AX value as NSNumber.
            XCTAssertEqual((toggle.value as? NSNumber)?.intValue, 0, kind)
        }
        // Every site is allowed by default, so only the blocked list is offered.
        XCTAssertFalse(settings.textFields["settings.connectedapps.origin"].exists)
        let origin = settings.textFields["settings.connectedapps.blocked"]
        reveal(origin, in: settings.scrollViews.firstMatch)
        origin.click(); origin.typeText("example.com")
        let blockSite = settings.buttons["settings.connectedapps.blocked.add"]
        reveal(blockSite, in: settings.scrollViews.firstMatch)
        blockSite.click()
        XCTAssertTrue(settings.staticTexts["https://example.com"].waitForExistence(timeout: 3))
        let remove = settings.buttons[browserOriginRemovalID("https://example.com", list: "blocked")]
        reveal(remove, in: settings.scrollViews.firstMatch)
        remove.click()
        XCTAssertFalse(settings.staticTexts["https://example.com"].exists)
        // A fresh app instance gets a fresh policy fixture, not the person's defaults.
        reveal(origin, in: settings.scrollViews.firstMatch)
        origin.click(); origin.typeText("https://example.org")
        settings.buttons["settings.connectedapps.blocked.add"].click()
        XCTAssertTrue(settings.staticTexts["https://example.org"].exists)
        app.terminate(); app.launch()
        let nextWelcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(nextWelcome.waitForExistence(timeout: 10))
        nextWelcome.buttons["onboarding.continue"].click()
        nextWelcome.buttons["onboarding.continue"].click()
        nextWelcome.buttons["onboarding.open_settings"].click()
        settings.buttons["settings.tab.connections"].click()
        XCTAssertTrue(settings.staticTexts["Browsers"].waitForExistence(timeout: 5))
        XCTAssertFalse(settings.staticTexts["https://example.org"].exists)
    }

    @MainActor
    func testConnectedAppsLargestTextSidebarWraps() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.6"]
        app.launch()
        defer { app.terminate() }
        let welcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 10))
        welcome.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        let connected = settings.buttons["settings.tab.connections"]
        XCTAssertTrue(connected.waitForExistence(timeout: 5))
        XCTAssertTrue(connected.isHittable)
        XCTAssertGreaterThan(connected.frame.height, 40, "Largest-text label must wrap rather than truncate")
        let shortcuts = settings.buttons["settings.shortcuts.open"]
        XCTAssertLessThanOrEqual(connected.frame.maxY, shortcuts.frame.minY)
        XCTAssertTrue(settings.frame.contains(shortcuts.frame), "Wrapping must not clip the fixed sidebar footer")
        connected.click()
        XCTAssertTrue(settings.staticTexts["Browsers"].waitForExistence(timeout: 5))
        let image = XCTAttachment(screenshot: settings.screenshot())
        image.name = "connected-apps-largest-sidebar"; image.lifetime = .keepAlways; add(image)
    }

    @MainActor
    func testGroupedPermissionsAndRuntimeDisclosure() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing"]
        app.launch()
        defer { app.terminate() }
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.buttons["settings.tab.voice"].click()
        XCTAssertFalse(settings.buttons["Input Monitoring Settings"].exists)
        XCTAssertFalse(settings.buttons["Microphone Settings"].exists)

        settings.buttons["settings.tab.permissions"].click()
        let grant = settings.buttons["settings.permissions.grant_all"]
        XCTAssertTrue(grant.waitForExistence(timeout: 5))
        grant.click() // The UI test guard keeps this on the app surface.
        XCTAssertFalse(settings.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "notGranted")).firstMatch.exists)
        XCTAssertFalse(settings.staticTexts.matching(NSPredicate(format: "label == %@", "granted")).firstMatch.exists)
        let permissionsImage = XCTAttachment(screenshot: settings.screenshot())
        permissionsImage.name = "permissions-readable-labels-primary-contrast"
        permissionsImage.lifetime = .keepAlways
        add(permissionsImage)
        XCTAssertTrue(settings.buttons["settings.connectedapps.macos.accessibility_settings"].exists)
        XCTAssertTrue(settings.buttons["settings.connectedapps.macos.input_monitoring_settings"].exists)
        XCTAssertTrue(settings.buttons["Grant Missing Permissions"].exists)
        XCTAssertFalse(settings.buttons["Grant All Permissions"].exists)

        settings.buttons["settings.tab.connections"].click()
        XCTAssertFalse(grant.exists)
        XCTAssertFalse(settings.buttons["settings.connectedapps.macos.accessibility_settings"].exists)
        let disclosure = settings.buttons["settings.connections.runtime_diagnostics"]
        let restart = settings.buttons["restartRuntime"]
        let scroll = settings.scrollViews.firstMatch
        XCTAssertFalse(restart.exists)
        reveal(disclosure, in: scroll)
        disclosure.click()
        XCTAssertTrue(restart.waitForExistence(timeout: 5))
        reveal(restart, in: scroll)
        XCTAssertTrue(settings.buttons["settings.coglets.open_logs"].exists)
        reveal(disclosure, in: scroll)
        disclosure.click()
        let collapsed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: restart)
        XCTAssertEqual(XCTWaiter.wait(for: [collapsed], timeout: 5), .completed)
    }

    /// Bounded default-state census, not all presentation/state coverage. Keep
    /// the welcome omission control above unchanged and use its SAME comparator.
    @MainActor
    func testCatalogCoverageDefaultOnboardingAndSettingsRoutes() throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-catalog-routes-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--catalog-probe-directory", directory.path,
            "-appearance", "Light", "-textScale", "1.0"]
        app.launchEnvironment["TMPDIR"] = FileManager.default.temporaryDirectory.path
        app.launch()
        defer { app.terminate() }
        var checkpoints: [String] = []

        func capture(window: XCUIElement, owner: String, route: String, sentinel: XCUIElement) throws {
            let checkpoint = owner + "." + route
            // A tab remains in the sidebar on every route, so use actual body
            // content instead. Readiness failures are not catalog mismatches.
            guard window.waitForExistence(timeout: 10), sentinel.waitForExistence(timeout: 5) else {
                XCTFail("native route readiness failed: " + checkpoint)
                return
            }
            let nonce = UUID().uuidString
            try Data(nonce.utf8).write(to: directory.appendingPathComponent("request"), options: .atomic)
            let ready = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
                guard let bytes = try? Data(contentsOf: directory.appendingPathComponent("response.json")),
                      let probe = try? JSONDecoder().decode(CatalogProbe.self, from: bytes) else { return false }
                return probe.request == nonce
            }, object: nil)
            guard XCTWaiter.wait(for: [ready], timeout: 5) == .completed else {
                XCTFail("fresh nonce response unavailable: " + checkpoint)
                return
            }
            let bytes = try Data(contentsOf: directory.appendingPathComponent("response.json"))
            let probe = try JSONDecoder().decode(CatalogProbe.self, from: bytes)
            let raw = XCTAttachment(data: bytes, uniformTypeIdentifier: "public.json")
            raw.name = checkpoint + "-registry"; raw.lifetime = .keepAlways; add(raw)
            let chrome = ["_XCUI:CloseWindow": owner + ".titlebar.close",
                          "_XCUI:MinimizeWindow": owner + ".titlebar.minimize",
                          "_XCUI:ZoomWindow": owner + ".titlebar.zoom"]
            // Include disabled/offscreen controls, radio parents AND children.
            // Text views are conservatively included, never silently excluded
            // because they lack a registration; native classification is retained.
            let types: [XCUIElement.ElementType] = [.button, .checkBox, .switch, .segmentedControl, .radioGroup, .radioButton,
                .popUpButton, .comboBox, .textField, .secureTextField, .textView,
                .slider, .stepper, .link, .disclosureTriangle, .menuButton]
            var actual: [String] = []
            var nativeNodes: [MCPNativeControlCensus.Node] = []
            var records: [[String: Any]] = []
            var census: [NativeScrollbarCensus.CensusNode] = []
            for type in types {
                for element in window.descendants(matching: type).allElementsBoundByIndex {
                    let node = try NativeScrollbarCensus.censusNode(element)
                    let nativeID = node.rawID ?? ""
                    let id = chrome[nativeID] ?? nativeID
                    actual.append(id); census.append(node)
                    nativeNodes.append(.init(id: id, role: type == .button ? "button" : "non-button", enabled: node.enabled ?? false))
                    records.append(["type": String(describing: type), "raw_id": nativeID, "id": id,
                        "enabled": node.enabled ?? false, "hittable": node.hittable ?? false,
                        "frame": node.frame,
                        "classification": type == .textView ? "text-view-editability-unqualified-included" : "interactive"])
                }
            }
            let accounting = try NativeScrollbarCensus.account(scope: window, census: census, actual: actual, records: records)
            actual = accounting.actual; records = accounting.records
            let entries = probe.registrations.filter { $0.window == owner && $0.route == route }
            let native = MCPNativeControlCensus.expectedDefault(owner: owner, route: route)
            let visible = Set(entries.filter(\.visible).map(\.id))
            let failures = (catalogMembershipFailures(actual: actual,
                registered: visible.union(native.map(\.id))) + MCPNativeControlCensus.failures(
                    actual: nativeNodes, allRegisteredIDs: Set(probe.registrations.map(\.id)),
                    expected: native)).sorted()
            var evidence: [String: Any] = ["checkpoint": checkpoint, "request": nonce,
                "ax": records, "membership_failures": failures,
                "native_only_expected": native.map { ["id": $0.id, "role": $0.role, "enabled": $0.enabled] as [String: Any] }]
            evidence.merge(accounting.evidence) { _, new in new }
            let audit = XCTAttachment(data: try JSONSerialization.data(withJSONObject: evidence, options: [.sortedKeys]),
                uniformTypeIdentifier: "public.json")
            audit.name = checkpoint + "-ax-membership"; audit.lifetime = .keepAlways; add(audit)
            // Evidence precedes assertions. Nonfatal failures retain later routes.
            checkpoints.append(checkpoint)
            XCTAssertEqual(probe.request, nonce, checkpoint)
            XCTAssertFalse(probe.registrationFailed, checkpoint)
            XCTAssertEqual(Set(probe.registrations.map(\.id)).count, probe.registrations.count, checkpoint)
            XCTAssertFalse(entries.isEmpty, "no actual route registrations: " + checkpoint)
            XCTAssertFalse(actual.isEmpty, "no native interactive elements: " + checkpoint)
            XCTAssertFalse(probe.registrations.contains { $0.window == owner && $0.route != route },
                "stale same-window route mount: " + checkpoint)
            XCTAssertEqual(failures, [], checkpoint)
        }

        let onboarding = app.windows["Welcome to Softmax"]
        try capture(window: onboarding, owner: "onboarding", route: "welcome",
            sentinel: onboarding.staticTexts["Speak without switching apps."])
        onboarding.buttons["onboarding.continue"].click()
        try capture(window: onboarding, owner: "onboarding", route: "permissions",
            sentinel: onboarding.staticTexts["Let Softmax hear you."])
        onboarding.buttons["onboarding.continue"].click()
        try capture(window: onboarding, owner: "onboarding", route: "hub",
            sentinel: onboarding.staticTexts["Voice not set up · return to Settings to review permissions and connection."])
        // Do not Finish, enroll, change login, or grant permissions.
        onboarding.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        let routes: [(String, String, XCUIElement)] = [
            ("general", "settings.tab.general", settings.descendants(matching: .any)["settings.general.login_toggle"]),
            ("avatar", "settings.tab.avatar", settings.buttons["settings.avatar.bear.classic"]),
            ("hotkey", "settings.tab.voice", settings.buttons["settings.hotkey.record"]),
            ("privacy", "settings.tab.permissions", settings.buttons["settings.permissions.grant_all"]),
            ("plugins", "settings.tab.plugins", settings.descendants(matching: .any)["settings.plugins.voice.app-launcher.enabled"]),
            ("connectedapps", "settings.tab.connections", settings.staticTexts["hub.status"])]
        for (route, tabID, sentinel) in routes {
            settings.buttons[tabID].click()
            try capture(window: settings, owner: "settings", route: route, sentinel: sentinel)
        }
        XCTAssertEqual(checkpoints, ["onboarding.welcome", "onboarding.permissions", "onboarding.hub",
            "settings.general", "settings.avatar", "settings.hotkey", "settings.privacy", "settings.plugins", "settings.connectedapps"])
        // Exercise actual SwiftUI row identity / registry remounts, not just a
        // single-row fixture: removing first must preserve the second control id.
        let onlyChosen = settings.descendants(matching: .any)["settings.connectedapps.only_chosen"]
        reveal(onlyChosen, in: settings.scrollViews.firstMatch)
        onlyChosen.click()
        let origin = settings.textFields["settings.connectedapps.origin"]
        XCTAssertTrue(origin.waitForExistence(timeout: 3))
        func addOrigin(_ value: String) {
            reveal(origin, in: settings.scrollViews.firstMatch)
            origin.click(); origin.typeText(value)
            let allowSite = settings.buttons["settings.connectedapps.origin.add"]
            reveal(allowSite, in: settings.scrollViews.firstMatch)
            allowSite.click()
        }
        addOrigin("https://first.example")
        addOrigin("https://second.example")
        try capture(window: settings, owner: "settings", route: "connectedapps",
            sentinel: settings.buttons[browserOriginRemovalID("https://second.example")])
        reveal(settings.buttons[browserOriginRemovalID("https://first.example")], in: settings.scrollViews.firstMatch)
        settings.buttons[browserOriginRemovalID("https://first.example")].click()
        try capture(window: settings, owner: "settings", route: "connectedapps",
            sentinel: settings.buttons[browserOriginRemovalID("https://second.example")])
        addOrigin("https://third.example")
        try capture(window: settings, owner: "settings", route: "connectedapps",
            sentinel: settings.buttons[browserOriginRemovalID("https://third.example")])
    }

    @MainActor
    func testGeneralNativeSegmentedChoicesAndRouteRemount() throws {
        let app = XCUIApplication()
        // Do not pin mutable AppStorage keys in NSArgumentDomain: those
        // launch overrides outrank writes to the application's defaults.
        // The first real click establishes each group's starting selection.
        app.launchArguments = ["--ui-testing"]
        app.launch()
        defer { app.terminate() }
        let welcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 5))
        welcome.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        // At the minimum supported width, a switch must not steal the row's
        // label column. Test the real text frame, not merely control existence.
        let orbLabel = settings.staticTexts["Show floating orb"]
        XCTAssertTrue(orbLabel.waitForExistence(timeout: 5))
        XCTAssertGreaterThan(orbLabel.frame.width, 100, "Startup labels must not wrap into narrow vertical strips")
        XCTAssertLessThan(orbLabel.frame.height, 30)
        let groups = [("settings.general.appearance", ["system", "light", "dark"]),
                      ("settings.general.text_size", ["standard", "large", "largest"])]
        func assertSelection(_ parent: String, _ choices: [String], selected: String) {
            XCTAssertEqual(settings.radioGroups.count, 2, "AppKit exposes the segmented pickers as two radio groups")
            XCTAssertEqual(settings.radioGroups.matching(identifier: parent).count, 1)
            for choice in choices {
                let buttons = settings.radioGroups[parent].radioButtons.matching(identifier: parent + "." + choice)
                XCTAssertEqual(buttons.count, 1)
                XCTAssertTrue(buttons.element.isEnabled)
                XCTAssertEqual((buttons.element.value as? NSNumber)?.intValue,
                    choice == selected ? 1 : 0, parent + "." + choice)
            }
        }
        for (parent, choices) in groups {
            for choice in choices {
                let button = settings.radioButtons[parent + "." + choice]
                XCTAssertTrue(button.waitForExistence(timeout: 5))
                reveal(button, in: settings.scrollViews.firstMatch)
                button.click()
                assertSelection(parent, choices, selected: choice)
            }
        }
        // Route teardown and reconstruction must preserve the real model value
        // while returning exactly one native child per semantic identity.
        settings.buttons["settings.tab.voice"].click()
        let gone = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"),
            object: settings.radioGroups["settings.general.appearance"])
        XCTAssertEqual(XCTWaiter.wait(for: [gone], timeout: 5), .completed)
        let voiceGroup = "settings.audio.voice_route"
        XCTAssertEqual(settings.radioGroups.matching(identifier: voiceGroup).count, 1)
        XCTAssertEqual(settings.radioButtons.count, 4)
        for choice in ["local_mac", "openai_realtime", "gemini_live", "text"] {
            XCTAssertEqual(settings.radioButtons.matching(identifier: voiceGroup + "." + choice).count, 1)
        }
        settings.buttons["settings.tab.general"].click()
        XCTAssertTrue(settings.radioGroups["settings.general.appearance"].waitForExistence(timeout: 5))
        assertSelection(groups[0].0, groups[0].1, selected: "dark")
        assertSelection(groups[1].0, groups[1].1, selected: "largest")
        settings.radioButtons["settings.general.appearance.light"].click()
        let standard = settings.radioButtons["settings.general.text_size.standard"]
        reveal(standard, in: settings.scrollViews.firstMatch)
        standard.click()
    }

    /// Native CI on macOS 26 reports two OS-owned chrome defects:
    /// its disabled empty application Touch Bar, and the Zoom button's internal
    /// disabled 14 pt group. Never exempt a product control or any contrast issue.
    @MainActor
    private func isSystemChrome(_ issue: XCUIAccessibilityAuditIssue) -> Bool {
        guard let element = issue.element, !element.isEnabled else { return false }
        if issue.auditType == .sufficientElementDescription,
           element.elementType == .touchBar && element.children(matching: .any).count == 0 {
            return true
        }
        return issue.auditType == .parentChild && element.elementType == .group
            && element.frame.size == CGSize(width: 14, height: 14)
            && element.debugDescription.contains("identifier: '_XCUI:ZoomWindow'")
    }

    @MainActor
    func testOnboardingAndEverySettingsSectionAccessibilityAudit() throws {
        let restoreDisplay = try prepareAccessibilityAuditDisplay()
        defer { restoreDisplay() }
        try auditOnboardingAndSettings(appearance: "Light")
        try auditOnboardingAndSettings(appearance: "Dark")
    }

    @MainActor
    private func prepareAccessibilityAuditDisplay() throws -> () -> Void {
        // The hosted runner starts at 1024x768. Its 673pt usable window cannot
        // render this complete eager AX document, even at maximum window size.
        // Use a real supported display mode, never fake geometry or omit issues.
        let display = CGMainDisplayID()
        let original = try XCTUnwrap(CGDisplayCopyDisplayMode(display))
        if original.width >= 1024 && original.height >= 900 { return {} }
        let modes = CGDisplayCopyAllDisplayModes(display, nil) as? [CGDisplayMode] ?? []
        let mode = try XCTUnwrap(modes.filter {
            $0.width >= 1024 && $0.height >= 900 && $0.isUsableForDesktopGUI()
                && $0.pixelWidth == $0.width && $0.pixelHeight == $0.height
        }.min { $0.width * $0.height < $1.width * $1.height },
            "The complete native contrast audit requires a supported 1x display at least 1024x900")
        let changed = CGDisplaySetDisplayMode(display, mode, nil)
        guard changed == .success else {
            XCTFail("Could not configure native audit display: \(changed.rawValue)")
            throw NSError(domain: "SoftmaxAuditDisplay", code: Int(changed.rawValue))
        }
        let restore = {
            XCTAssertEqual(CGDisplaySetDisplayMode(display, original, nil), .success,
                "Restore the original native display mode after the audit")
        }
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            guard let visible = NSScreen.main?.visibleFrame else { return false }
            return visible.width >= 1024 && visible.height >= 800
        }, object: nil)
        guard XCTWaiter.wait(for: [ready], timeout: 5) == .completed else {
            restore()
            XCTFail("Native display did not expose the required usable audit viewport")
            throw NSError(domain: "SoftmaxAuditDisplay", code: 1)
        }
        print("Native audit display: \(mode.width)x\(mode.height), visible=\(String(describing: NSScreen.main?.visibleFrame))")
        return restore
    }

    /// Raster audits must sample the active app, not its inactive/disabled
    /// appearance. A key-looking accessory window can coexist with Finder as
    /// the frontmost application after the display mode changes.
    @MainActor
    private func activateForAudit(_ app: XCUIApplication) throws {
        app.activate()
        // The system's list of running apps can lag behind a launch.
        let listed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            !NSRunningApplication.runningApplications(withBundleIdentifier: "com.softmax.app.proof").isEmpty
        }, object: nil)
        _ = XCTWaiter.wait(for: [listed], timeout: 5)
        let native = try XCTUnwrap(NSRunningApplication.runningApplications(
            withBundleIdentifier: "com.softmax.app.proof").first)
        native.activate(options: [.activateIgnoringOtherApps])
        let active = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            native.isActive && NSWorkspace.shared.frontmostApplication?.processIdentifier == native.processIdentifier
        }, object: native)
        XCTAssertEqual(XCTWaiter.wait(for: [active], timeout: 5), .completed,
            "Native contrast auditing requires the product app, not Finder, to be frontmost")
    }

    @MainActor
    private func auditOnboardingAndSettings(appearance: String) throws {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", "1.0"]
        app.launch()
        defer { app.terminate() }
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        for step in 0..<3 {
            try activateForAudit(app)
            let beforeAudit = XCTAttachment(screenshot: onboarding.screenshot())
            beforeAudit.name = "\(appearance)-before-audit-onboarding-\(step)"; beforeAudit.lifetime = .keepAlways; add(beforeAudit)
            print("AX onboarding chapter \(step):\n\(app.debugDescription)")
            try app.performAccessibilityAudit { issue in
                print("AX audit issue: \(issue.detailedDescription); element: \(String(describing: issue.element))")
                let ignored = self.isSystemChrome(issue)
                if !ignored { self.recordContrastFailure(issue) }
                return ignored
            }
            let image = XCTAttachment(screenshot: onboarding.screenshot())
            image.name = "\(appearance)-onboarding-step-\(step)"; image.lifetime = .keepAlways; add(image)
            if step < 2 { onboarding.buttons["Continue"].click() }
        }
        onboarding.buttons["Back"].click()
        XCTAssertTrue(onboarding.buttons["Request Input Monitoring"].exists)
        onboarding.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        // Grouped forms have longer scrollable documents. Fit as much of each
        // page as the audit display allows, then audit the lower viewport too.
        let originalHeight = settings.frame.height
        let originalWidth = settings.frame.width
        resizeSettings(settings, height: originalHeight + 180, width: 1024)
        for (section, id) in [("General", "general"), ("Voice & Shortcuts", "voice"),
                              ("Permissions", "permissions"), ("Connections & Advanced", "connections")] {
            XCTAssertFalse(onboarding.exists, "Settings must not occlude unfinished onboarding")
            settings.buttons["settings.tab." + id].click()
            if id == "voice" {
                // The long disclosure extended to y=800 while the 1x viewport
                // ended at y=783. Calibration already audits its full pixels;
                // do the same in the real Form rather than sample clipped ink.
                let disclosure = settings.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@",
                    "Push-to-talk is the default. Hands-Free is an explicit opt-in")).firstMatch
                let voiceScroll = settings.scrollViews.firstMatch
                reveal(disclosure, in: voiceScroll)
                XCTAssertTrue(voiceScroll.frame.contains(disclosure.frame), "Audit the entire voice disclosure")
                XCTAssertTrue(voiceScroll.frame.contains(settings.buttons["settings.hotkey.record"].frame),
                    "Revealing the disclosure must retain the first voice control in the audit")
                let handsFree = settings.staticTexts["Hands-Free — live microphone"]
                XCTAssertTrue(handsFree.exists)
                XCTAssertTrue(voiceScroll.frame.contains(handsFree.frame), "Audit the entire Hands-Free title")
            }
            try activateForAudit(app)
            let beforeAudit = XCTAttachment(screenshot: settings.screenshot())
            beforeAudit.name = "\(appearance)-before-audit-settings-\(section)"; beforeAudit.lifetime = .keepAlways; add(beforeAudit)
            print("AX settings \(section):\n\(app.debugDescription)")
            try app.performAccessibilityAudit { issue in
                print("AX audit issue: \(issue.detailedDescription); element: \(String(describing: issue.element))")
                let ignored = self.isSystemChrome(issue)
                if !ignored { self.recordContrastFailure(issue) }
                return ignored
            }
            let image = XCTAttachment(screenshot: settings.screenshot())
            image.name = "\(appearance)-settings-\(section)"; image.lifetime = .keepAlways; add(image)
            let scroll = settings.scrollViews.firstMatch
            if id == "connections" {
                // Audit the production disclosure inside Settings too, not just
                // calibration or a clipped row at the end of the document.
                let picture = settings.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@",
                    "After some changes to a page, Softmax sends a small picture")).firstMatch
                reveal(picture, in: scroll)
                XCTAssertTrue(scroll.frame.contains(picture.frame), "Audit the entire provider disclosure")
                try activateForAudit(app)
                try app.performAccessibilityAudit(for: .contrast) { issue in
                    if self.isSystemChrome(issue) { return true }
                    self.recordContrastFailure(issue)
                    return false
                }
            }
            for _ in 0..<8 { scroll.scroll(byDeltaX: 0, deltaY: -180) }
            try activateForAudit(app)
            let scrolled = XCTAttachment(screenshot: settings.screenshot())
            scrolled.name = "\(appearance)-scrolled-settings-\(section)"
            scrolled.lifetime = .keepAlways; add(scrolled)
            try app.performAccessibilityAudit { issue in
                if self.isSystemChrome(issue) { return true }
                // Eager Form retains scrolled-away rows in AX. Audit only
                // rendered pixels; partly visible rows must still pass.
                let viewport = scroll.frame
                let frame = issue.element?.frame
                print("AX scrolled audit: \(issue.detailedDescription); frame: \(String(describing: frame)); viewport: \(viewport)")
                if issue.auditType == .contrast, let frame,
                   !frame.isEmpty, !frame.intersects(viewport) {
                    print("AX audit skipped outside-viewport contrast sample")
                    return true
                }
                self.recordContrastFailure(issue)
                return false
            }
        }
        resizeSettings(settings, height: originalHeight, width: originalWidth)
        // Accessibility auditing can leave AX ancestors disabled. Standard-size
        // interaction is a separate proof: use a fresh process, without a prior
        // audit or native resize, and preserve actual native hittability checks.
        app.terminate()
        app.launch()
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["Open Settings…"].click()
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        revealAutomationPolicy(in: settings, attachmentName: "\(appearance)-standard-automation-scrolled")
        settings.typeText("/")
        settings.typeText("microphone")
        XCTAssertTrue(settings.buttons["settings.tab.permissions"].exists)
        XCTAssertFalse(settings.buttons["General"].exists)
        settings.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(settings.buttons["settings.privacy.microphone_settings"].exists
            || settings.buttons["settings.audio.allow_microphone"].exists)
        settings.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(settings.buttons["General"].exists)
    }

    @MainActor
    private func resizeSettings(_ settings: XCUIElement, height: CGFloat, width: CGFloat? = nil) {
        // XCTest uses a top-left screen origin, AppKit a bottom-left origin.
        // A bottom-edge drag alone stops at the Dock on the small CI display.
        // Move to the usable top-left first, and never ask for offscreen size.
        guard let screen = NSScreen.main, let primary = NSScreen.screens.first else {
            XCTFail("Audit requires a native display"); return
        }
        let usable = screen.visibleFrame
        let visible = CGRect(x: usable.minX, y: primary.frame.maxY - usable.maxY,
                             width: usable.width, height: usable.height)
        let targetHeight = min(height, visible.height)
        let targetWidth = min(width ?? settings.frame.width, visible.width)
        let titlebar = settings.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0))
            .withOffset(CGVector(dx: 0, dy: 12))
        titlebar.press(forDuration: 0.1, thenDragTo: titlebar.withOffset(
            CGVector(dx: visible.minX - settings.frame.minX, dy: visible.minY - settings.frame.minY)))
        // The rounded lower-right corner can be transparent and miss the
        // resize hit region. Use straight edge midpoints for both directions.
        let right = settings.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5))
            .withOffset(CGVector(dx: -2, dy: 0))
        right.press(forDuration: 0.1, thenDragTo: right.withOffset(
            CGVector(dx: targetWidth - settings.frame.width, dy: 0)))
        let bottom = settings.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1))
            .withOffset(CGVector(dx: 0, dy: -2))
        bottom.press(forDuration: 0.1, thenDragTo: bottom.withOffset(
            CGVector(dx: 0, dy: targetHeight - settings.frame.height)))
        let resized = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            abs(settings.frame.height - targetHeight) < 5 && abs(settings.frame.width - targetWidth) < 5
        }, object: settings)
        XCTAssertEqual(XCTWaiter.wait(for: [resized], timeout: 5), .completed,
            "Native window must actually reach the display-bounded audit/scrolling size")
    }

    @MainActor
    private func revealAutomationPolicy(in settings: XCUIElement, attachmentName: String) {
        settings.buttons["settings.tab.connections"].click()
        let scroll = settings.scrollViews.firstMatch
        let title = settings.staticTexts.matching(identifier: "settings.detail.title").firstMatch
        let freshRoute = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            title.exists && settings.frame.contains(title.frame) && title.frame.maxY <= scroll.frame.minY
        }, object: title)
        XCTAssertEqual(XCTWaiter.wait(for: [freshRoute], timeout: 5), .completed,
            "The settings title must remain above the grouped form")
        for id in ["supervised_drive", "finder_window_counts"] {
            let toggle = settings.descendants(matching: .any)["settings.connectedapps.macos." + id]
            reveal(toggle, in: scroll)
            XCTAssertTrue(toggle.exists, id)
        }
        // Internal workflow-review audit prose is not part of the primary view.
        let warning = settings.staticTexts.matching(NSPredicate(format: "value CONTAINS %@ OR label CONTAINS %@",
            "immutable workflow effects", "immutable workflow effects")).firstMatch
        XCTAssertFalse(warning.exists, "Security-audit prose must not appear in the primary automation view")
        let image = XCTAttachment(screenshot: settings.screenshot())
        image.name = attachmentName; image.lifetime = .keepAlways; add(image)
        // Visibility only: never enable automation or request OS permissions.
    }

    @MainActor
    private func reveal(_ element: XCUIElement, in scroll: XCUIElement) {
        // Contained AX frames alone do not establish an interactive application:
        // failure evidence showed disabled app/window/scroll ancestors while all
        // three policy targets were fully rendered. Establish native activation
        // before testing hit reachability, without clicking permission controls.
        let app = XCUIApplication()
        app.activate()
        let foreground = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            app.state == .runningForeground
        }, object: app)
        XCTAssertEqual(XCTWaiter.wait(for: [foreground], timeout: 5), .completed,
            "Scrolling reachability requires the owning app in the foreground")
        for _ in 0..<12 {
            if element.exists && scroll.frame.contains(element.frame) && element.isHittable { break }
            // A clipped row can report the same frame across scroll events.
            // Keep scrolling toward the target within the bounded attempt count.
            let aboveCenter = element.exists && element.frame.midY < scroll.frame.midY
            scroll.scroll(byDeltaX: 0, deltaY: aboveCenter ? 240 : -240)
        }
        guard element.exists else {
            XCTFail("Could not find native text/control after scrolling: \(element)")
            return
        }
        XCTAssertTrue(scroll.frame.contains(element.frame), "Text/control must be fully reachable, not clipped: \(element)")
        // Preserve both full containment and native hittability throughout the
        // bounded observation. A timeout alone does not identify scroll timing
        // as the cause; retain activation, AX and desktop evidence on failure.
        let reachable = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            scroll.frame.contains(element.frame) && element.isHittable
        }, object: element)
        let result = XCTWaiter.wait(for: [reachable], timeout: 5)
        if result != .completed {
            let nativeApps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.softmax.app.proof")
                .map { "pid=\($0.processIdentifier) active=\($0.isActive) policy=\($0.activationPolicy.rawValue)" }
            print("Scrolling activation: state=\(app.state.rawValue) native=\(nativeApps) frontmost=\(NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "none")")
            print("Unreachable scrolling target: \(element.debugDescription)\n\(app.debugDescription)")
            let desktop = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            desktop.name = "unreachable-scrolling-desktop"; desktop.lifetime = .keepAlways; add(desktop)
        }
        XCTAssertEqual(result, .completed, "Fully visible text/control must become natively hittable: \(element)")
    }

    @MainActor
    func testLargestTextScrolling() {
        for appearance in ["Light", "Dark"] {
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", "1.6"]
            app.launch()
            let onboarding = app.windows["Welcome to Softmax"]
            XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
            onboarding.buttons["Continue"].click()
            let scroll = onboarding.scrollViews.firstMatch
            reveal(onboarding.buttons["Request Input Monitoring"], in: scroll)
            let image = XCTAttachment(screenshot: onboarding.screenshot())
            image.name = "\(appearance)-largest-voice-scrolled"; image.lifetime = .keepAlways; add(image)
            onboarding.buttons["Back"].click()
            onboarding.buttons["Continue"].click()
            XCTAssertTrue(onboarding.staticTexts["Let Softmax hear you."].exists)
            onboarding.buttons["Open Settings…"].click()
            let settings = app.windows["Softmax Settings"]
            XCTAssertTrue(settings.waitForExistence(timeout: 5))
            reveal(settings.descendants(matching: .any)["settings.general.login_toggle"], in: settings.scrollViews.firstMatch)
            let general = XCTAttachment(screenshot: settings.screenshot())
            general.name = "\(appearance)-largest-general-scrolled"; general.lifetime = .keepAlways; add(general)
            settings.buttons["settings.tab.connections"].click()
            let disclosure = settings.buttons["settings.connections.mcp_disclosure"]
            reveal(disclosure, in: settings.scrollViews.firstMatch)
            disclosure.click()
            let check = settings.buttons["settings.coglets.mcp.check_installed"]
            reveal(check, in: settings.scrollViews.firstMatch)
            XCTAssertTrue(check.exists)
            let disable = settings.buttons["settings.coglets.mcp.disable"]
            XCTAssertTrue(disable.exists)
            XCTAssertFalse(disable.isEnabled)
            XCTAssertTrue(settings.scrollViews.firstMatch.frame.contains(disable.frame))
            XCTAssertFalse(settings.buttons["settings.coglets.mcp.review_enable"].exists)
            let mcp = XCTAttachment(screenshot: settings.screenshot())
            mcp.name = "\(appearance)-largest-mcp-scrolled"; mcp.lifetime = .keepAlways; add(mcp)
            revealAutomationPolicy(in: settings, attachmentName: "\(appearance)-largest-automation-scrolled")
            // Do not invoke inventory validation, owner authentication or helpers.
            app.terminate()
        }
    }

    @MainActor
    func testGlobalCommandsAndFocusReturn() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
        app.launch()
        defer { app.terminate() }
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.typeKey("k", modifierFlags: .command)
        let palette = app.descendants(matching: .any).matching(identifier: "Softmax Commands").firstMatch
        XCTAssertTrue(palette.waitForExistence(timeout: 5))
        palette.typeText("privacy")
        XCTAssertTrue(palette.buttons["Settings → Permissions"].exists)
        XCTAssertFalse(palette.buttons["Settings → General"].exists)
        palette.typeKey(.escape, modifierFlags: [])
        XCTAssertFalse(palette.exists)
        onboarding.typeKey("k", modifierFlags: .command)
        XCTAssertTrue(palette.waitForExistence(timeout: 5))
        // Select the intended page explicitly: Avatar now follows General.
        palette.typeText("hotkey")
        XCTAssertTrue(palette.buttons["Settings → Voice & Shortcuts"].exists)
        palette.typeKey(.return, modifierFlags: [])
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        XCTAssertTrue(settings.buttons["settings.hotkey.record"].exists)
        settings.typeKey("k", modifierFlags: .command)
        palette.typeText("version")
        XCTAssertTrue(palette.buttons["Settings → General"].exists)
        XCTAssertTrue(palette.buttons["About Softmax"].exists)
        palette.typeKey(.downArrow, modifierFlags: [])
        palette.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(app.windows["About Softmax"].waitForExistence(timeout: 5))
        app.windows["About Softmax"].typeKey("k", modifierFlags: .command)
        palette.typeKey(.escape, modifierFlags: [])
        XCTAssertFalse(palette.exists)
        XCTAssertTrue(app.windows["About Softmax"].exists)
    }

    @MainActor
    func testCommandSelectionStaysVisible() {
        for scale in ["1.0", "1.6"] {
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", scale]
            app.launch()
            let onboarding = app.windows["Welcome to Softmax"]
            XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
            onboarding.typeKey("k", modifierFlags: .command)
            let palette = app.descendants(matching: .any).matching(identifier: "Softmax Commands").firstMatch
            XCTAssertTrue(palette.waitForExistence(timeout: 5))
            let scroll = palette.scrollViews.firstMatch
            // AX includes the native bezel's 1pt outsets above and below the
            // explicit SwiftUI layout frame (25/35pt); assert both scale anchors.
            let expectedSearchHeight: CGFloat = scale == "1.0" ? 27 : 37
            let search = palette.textFields["Search commands and settings"]
            XCTAssertTrue(search.exists)
            XCTAssertEqual(search.frame.height, expectedSearchHeight, accuracy: 0.5,
                           "Command search must use the reviewed scale-specific height")
            // Enumerate the real catalog, including offscreen rows. A new Settings
            // route must not silently leave this test one command short of About.
            let commandRows = palette.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "command_palette.command."))
            let commandCount = commandRows.count
            // The fresh fixture selects classic Babybear, whose colors cannot
            // change: Next bear is offered, but Next bear colors is not.
            // Six Settings routes plus Console, Show Babybear, Next bear,
            // Type to Babybear and About.
            XCTAssertEqual(commandCount, 11)
            XCTAssertTrue(palette.buttons["Next bear"].exists)
            XCTAssertFalse(palette.buttons["Next bear colors"].exists)
            // Keyboard input only: clicking a row would auto-scroll and hide the regression.
            for _ in 1..<max(1, commandCount) { palette.typeKey(.downArrow, modifierFlags: []) }
            let last = palette.buttons["About Softmax"]
            XCTAssertTrue(scroll.frame.contains(last.frame), "Last keyboard selection must be fully visible at scale \(scale)")
            XCTAssertTrue(last.isHittable)
            let image = XCTAttachment(screenshot: palette.screenshot())
            image.name = "commands-last-selected-\(scale)"; image.lifetime = .keepAlways; add(image)
            palette.typeKey(.upArrow, modifierFlags: [])
            XCTAssertTrue(scroll.frame.contains(palette.buttons["Type to Babybear"].frame))
            palette.typeKey(.downArrow, modifierFlags: [])
            palette.typeKey(.return, modifierFlags: [])
            let about = app.windows["About Softmax"]
            XCTAssertTrue(about.waitForExistence(timeout: 5), "Return must open the selected last command")
            about.typeKey("k", modifierFlags: .command)
            XCTAssertTrue(palette.waitForExistence(timeout: 5))
            for _ in 1..<max(1, commandCount) { palette.typeKey(.downArrow, modifierFlags: []) }
            palette.typeText("privacy")
            let filtered = palette.buttons["Settings → Permissions"]
            XCTAssertTrue(filtered.exists)
            XCTAssertTrue(scroll.frame.contains(filtered.frame), "Filtering from the bottom must reveal the first match")
            palette.typeKey(.return, modifierFlags: [])
            XCTAssertTrue(app.windows["Softmax Settings"].buttons["settings.permissions.grant_all"].waitForExistence(timeout: 5))
            let settingsSearch = app.windows["Softmax Settings"].textFields["Search settings"]
            XCTAssertTrue(settingsSearch.exists)
            XCTAssertEqual(settingsSearch.frame.height, expectedSearchHeight, accuracy: 0.5,
                           "Settings filter must share command search geometry")
            app.terminate()
        }
    }

    @MainActor
    func testPasteWorksInSettings() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing"]
        app.launch()
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["onboarding.open_settings"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        let field = settings.textFields["Search settings"]
        field.click()
        NSPasteboard.general.clearContents()
        XCTAssertTrue(NSPasteboard.general.setString("pasted text", forType: .string))
        field.typeKey("v", modifierFlags: .command)
        let pasted = expectation(for: NSPredicate(format: "value == %@", "pasted text"), evaluatedWith: field)
        wait(for: [pasted], timeout: 5)
        app.terminate()
    }

    @MainActor
    func testSettingsFocusedSearchArrowNavigation() {
        let app = XCUIApplication()
        let probe = FileManager.default.temporaryDirectory.appendingPathComponent("settings-arrow-\(UUID().uuidString).json")
        app.launchEnvironment["SOFTMAX_SETTINGS_ARROW_PROBE"] = probe.path
        var driver: [[String: Any]] = []
        driver.reserveCapacity(32)
        func input(_ operation: String, _ body: () -> Void) {
            func mark(_ edge: String) {
                guard driver.count < 32 else { XCTFail("Driver capture overflow"); return }
                driver.append(["sequence": driver.count, "uptime": ProcessInfo.processInfo.systemUptime,
                               "operation": operation, "edge": edge])
            }
            mark("begin")
            body()
            mark("end")
        }
        defer {
            defer { app.terminate(); try? FileManager.default.removeItem(at: probe) }
            let data = try? Data(contentsOf: probe)
            let document = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
            let records = document?["records"] as? [[String: Any]] ?? []
            let valid = document?["schema"] as? Int == 1
                && document?["boundary"] as? String == "finalEscapeBeforeDispatch"
                && document?["complete"] as? Bool == true
                && records.last?["phase"] as? String == "arrival"
                && records.last?["keyCode"] as? Int == 53
                && records.contains { $0["phase"] as? String == "arrival" }
                && driver.count == 32
            let dropped = document?["dropped"] as? Int
            let status = (dropped ?? 0) > 0 ? "overflow" : (valid && dropped == 0 ? "complete" : "missingOrInvalid")
            var envelope: [String: Any] = ["schema": 1, "captureStatus": status, "driver": driver]
            if let document { envelope["app"] = document }
            if let evidence = try? JSONSerialization.data(withJSONObject: envelope, options: [.sortedKeys]) {
                let attachment = XCTAttachment(data: evidence, uniformTypeIdentifier: "public.json")
                attachment.name = "settings-arrow-boundaries.json"
                attachment.lifetime = .keepAlways
                add(attachment)
            } else { XCTFail("Unable to encode diagnostic evidence") }
            XCTAssertEqual(status, "complete", "Incomplete boundary capture is inconclusive, not non-delivery proof")
        }
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
        app.launch()
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        input("slash") { settings.typeText("/") }
        // Slash transfers focus asynchronously through the existing native
        // notification. Witness that precondition before sending field keys;
        // never click the field or retry a lost arrow to conceal a failure.
        let search = settings.textFields["settings.search"]
        let focusedSearch = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            MainActor.assumeIsolated {
                search.exists && search.value(forKey: "hasKeyboardFocus") as? Bool == true
            }
        }, object: nil)
        guard XCTWaiter.wait(for: [focusedSearch], timeout: 5) == .completed else {
            XCTFail("Slash did not focus Settings search before keyboard navigation: \(settings.debugDescription)")
            return
        }
        input("filter") { settings.typeText("o") } // Matches all four grouped pages.
        XCTAssertTrue(settings.buttons["General"].exists)
        XCTAssertTrue(settings.buttons["Voice & Shortcuts"].exists)
        XCTAssertTrue(settings.buttons["settings.tab.permissions"].exists)
        input("firstDown") { settings.typeKey(.downArrow, modifierFlags: []) }
        input("firstReturn") { settings.typeKey(.return, modifierFlags: []) }
        let avatarTitle = settings.staticTexts["settings.detail.title"]
        let avatarSelected = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@ OR value == %@", "Avatar", "Avatar"),
            object: avatarTitle)
        XCTAssertEqual(XCTWaiter.wait(for: [avatarSelected], timeout: 5), .completed,
                       "Focused search Down must select Avatar")
        input("avatarDown") { settings.typeKey(.downArrow, modifierFlags: []) }
        input("avatarReturn") { settings.typeKey(.return, modifierFlags: []) }
        XCTAssertTrue(settings.buttons["settings.hotkey.record"].exists, "Next Down must select Voice & Shortcuts")
        input("secondDown") { settings.typeKey(.downArrow, modifierFlags: []) }
        input("secondReturn") { settings.typeKey(.return, modifierFlags: []) }
        XCTAssertTrue(settings.buttons["settings.permissions.grant_all"].exists, "Second Down must select Permissions")
        input("up") { settings.typeKey(.upArrow, modifierFlags: []) }
        input("upReturn") { settings.typeKey(.return, modifierFlags: []) }
        XCTAssertTrue(settings.buttons["settings.hotkey.record"].exists, "Up must return to Voice & Shortcuts")
        input("selectAll") { settings.typeKey("a", modifierFlags: .command) }
        input("noMatches") { settings.typeText("zz-no-matches") }
        XCTAssertTrue(settings.staticTexts["No matching settings"].exists)
        input("emptyDown") { settings.typeKey(.downArrow, modifierFlags: []) }
        input("emptyUp") { settings.typeKey(.upArrow, modifierFlags: []) }
        input("emptyReturn") { settings.typeKey(.return, modifierFlags: []) }
        XCTAssertTrue(settings.buttons["settings.hotkey.record"].exists, "Empty search must retain the current section")
        input("escape") { settings.typeKey(.escape, modifierFlags: []) }
        XCTAssertTrue(settings.buttons["General"].exists)
    }

    /// Matched enabled/default experiment for the AutoFill helper that appeared
    /// before every lost first Down in native failures. Phase E (argument domain
    /// re-enables AutoFill heuristics) qualifies the detector and records the
    /// same boundaries as Phase D, which must never start the helper and must
    /// navigate on immediate input. Mechanism evidence only; not a race reproducer.
    @MainActor
    func testSettingsSearchDoesNotStartAutoFillHelper() {
        let helperID = "com.apple.SafariPlatformSupport.Helper"
        func current() -> Set<Int32> {
            Set(NSRunningApplication.runningApplications(withBundleIdentifier: helperID).map(\.processIdentifier))
        }
        func waitUntil(_ seconds: TimeInterval, _ condition: () -> Bool) -> Bool {
            let deadline = ProcessInfo.processInfo.systemUptime + seconds
            while ProcessInfo.processInfo.systemUptime < deadline {
                if condition() { return true }
                RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.02))
            }
            return condition()
        }
        var evidence: [[String: Any]] = []
        defer {
            if let data = try? JSONSerialization.data(withJSONObject: ["schema": 1, "phases": evidence], options: [.sortedKeys]) {
                let attachment = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
                attachment.name = "settings-autofill-helper.json"; attachment.lifetime = .keepAlways; add(attachment)
            } else { XCTFail("Unable to encode AutoFill helper evidence") }
        }
        // Returns new helper PIDs (relative to the pre-launch baseline) and the
        // selection result after the original immediate Down/Return sequence.
        func phase(_ name: String, enableAutoFill: Bool) -> (helpers: Set<Int32>, hotkey: Bool) {
            let baseline = current()
            let sampler = AutoFillHelperSampler(bundleID: helperID)
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
                + (enableAutoFill ? ["-NSAutoFillHeuristicsEnabled", "YES"] : [])
            app.launch()
            var record: [String: Any] = ["phase": name, "baseline": baseline.sorted()]
            let onboarding = app.windows["Welcome to Softmax"]
            XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
            onboarding.buttons["Open Settings…"].click()
            let settings = app.windows["Softmax Settings"]
            XCTAssertTrue(settings.waitForExistence(timeout: 5))
            let field = settings.textFields["Search settings"]
            settings.typeText("/")
            // Select the intended route explicitly; "o" now also matches Avatar.
            settings.typeText("hotkey")
            let filterEnd = ProcessInfo.processInfo.systemUptime
            if enableAutoFill {
                // Positive control: aim Down at the helper start window seen in failures.
                let seen = waitUntil(5) { !current().subtracting(baseline).isEmpty }
                record["positiveControlSeen"] = seen
                XCTAssertTrue(seen, "Detector unqualified: re-enabled AutoFill never showed its helper")
            }
            record["focusBeforeDown"] = (field.value(forKey: "hasKeyboardFocus") as? Bool).map { $0 as Any } ?? NSNull()
            record["settingsExistsBeforeDown"] = settings.exists
            let downBegin = ProcessInfo.processInfo.systemUptime
            settings.typeKey(.downArrow, modifierFlags: [])
            let downEnd = ProcessInfo.processInfo.systemUptime
            settings.typeKey(.return, modifierFlags: [])
            let hotkey = settings.buttons["settings.hotkey.record"].exists
            record["filterToDown"] = downBegin - filterEnd
            record["downDuration"] = downEnd - downBegin
            record["hotkeySelected"] = hotkey
            // Equal 5 s observation window from the end of filter input.
            _ = waitUntil(max(0, filterEnd + 5 - ProcessInfo.processInfo.systemUptime)) { false }
            app.terminate()
            let (samples, overflow) = sampler.stop()
            let started = samples.reduce(into: Set<Int32>()) { $0.formUnion($1.pids) }.subtracting(baseline)
            let running = NSRunningApplication.runningApplications(withBundleIdentifier: helperID)
            record["newHelpers"] = started.sorted().map { pid -> [String: Any] in
                let launch = running.first { $0.processIdentifier == pid }?.launchDate?.timeIntervalSince1970
                return ["pid": pid, "launchDate": launch.map { $0 as Any } ?? NSNull(),
                        "firstSeenAfterFilter": (samples.first { $0.pids.contains(pid) }?.uptime ?? filterEnd) - filterEnd]
            }
            // Attribution: helpers started for this app exit after it terminates.
            let exited = waitUntil(10) { current().isDisjoint(with: started) }
            record["newHelpersExitedAfterTerminate"] = exited
            record["samples"] = samples.count
            record["samplerOverflow"] = overflow
            XCTAssertFalse(overflow, "Helper sampler overflow is inconclusive")
            if enableAutoFill { XCTAssertTrue(exited, "Positive-control helper not attributable to the app") }
            evidence.append(record)
            return (started, hotkey)
        }
        let enabled = phase("autoFillEnabled", enableAutoFill: true)
        XCTAssertFalse(enabled.helpers.isEmpty, "Detector unqualified: no helper sampled with AutoFill enabled")
        let product = phase("productDefault", enableAutoFill: false)
        XCTAssertTrue(product.helpers.isEmpty, "Settings search must not start the AutoFill helper")
        XCTAssertTrue(product.hotkey, "Immediate focused search Down must select Hotkey")
    }

    /// CI's macos-latest 1x audit remains authoritative. Preserve local Mini
    /// display geometry in xcresult activities AND failure text, not stdout only.
    @MainActor
    private func recordContrastFailure(_ issue: XCUIAccessibilityAuditIssue) {
        guard issue.auditType == .contrast else { return }
        let screens = NSScreen.screens.enumerated().map { index, screen in
            "screen[\(index)] bounds=\(screen.frame) visibleBounds=\(screen.visibleFrame) backingScaleFactor=\(screen.backingScaleFactor)"
        }.joined(separator: "; ")
        var pixels = "none"
        if let element = issue.element { pixels = AuditPixels.describe(element) }
        let details = "\(issue.detailedDescription); identifier=\(issue.element?.identifier ?? "nil"); frame=\(String(describing: issue.element?.frame)); pixels: \(pixels); NSScreen.screens: \(screens)"
        XCTContext.runActivity(named: "Contrast failure and display scale") { activity in
            let attachment = XCTAttachment(string: details)
            attachment.name = "contrast-display-diagnostics"
            attachment.lifetime = .keepAlways
            activity.add(attachment)
            XCTFail(details)
        }
    }

    @MainActor
    func testContrastCalibration() throws {
        for appearance in ["Light", "Dark"] {
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "--contrast-calibration", "-appearance", appearance]
            app.launch()
            defer { app.terminate() }
            let window = app.windows["Contrast calibration"]
            XCTAssertTrue(window.waitForExistence(timeout: 10))
            try activateForAudit(app)
            let footer = window.staticTexts["calibration-voice-privacy"]
            XCTAssertTrue(footer.exists, "Calibrate the complete production footer, not a short substitute")
            XCTAssertTrue(window.scrollViews.firstMatch.frame.contains(footer.frame),
                "Calibration must render every footer line inside the actual Form viewport")
            let picture = window.staticTexts["calibration-browser-picture"]
            XCTAssertTrue(picture.exists, "Calibrate the complete browser provider disclosure")
            XCTAssertTrue(window.scrollViews.firstMatch.frame.contains(picture.frame),
                "Calibration must render every disclosure line inside the Form viewport")
            let image = XCTAttachment(screenshot: window.screenshot())
            image.name = "\(appearance)-contrast-calibration"; image.lifetime = .keepAlways; add(image)
            try app.performAccessibilityAudit(for: .contrast) { issue in
                self.recordContrastFailure(issue)
                return false
            }
        }
    }

    @MainActor
    func testFacePanelOpensAttachedConversationAndEscape() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--show-face"]
        app.launch()
        let face = app.dialogs["Softmax Face"]
        XCTAssertTrue(face.waitForExistence(timeout: 10))
        XCTAssertFalse(face.buttons["Compact Face"].exists)
        XCTAssertFalse(app.dialogs["Softmax Chat"].exists)
        XCTAssertFalse(app.dialogs["softmax.hud"].exists)
        face.buttons["face.open_chat"].click()
        let chat = app.dialogs["Softmax Chat"]
        XCTAssertTrue(chat.buttons["chat.open_keyboard"].waitForExistence(timeout: 5))
        chat.buttons["chat.open_keyboard"].click()
        XCTAssertTrue(chat.textViews["chat.draft"].waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(face.frame.width, 140)
        XCTAssertTrue(chat.frame.minY >= face.frame.maxY || chat.frame.maxY <= face.frame.minY)
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(chat.waitForNonExistence(timeout: 5))
        XCTAssertTrue(face.exists)
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(face.exists, "Escape keeps idle Babybear visible")
        let status = app.menuBars.descendants(matching: .statusItem).firstMatch
        XCTAssertTrue(status.waitForExistence(timeout: 5))
        // Escape no longer hides the face. Exercise the visible-state menu
        // action first, then reopen the menu to prove Show restores it.
        status.click()
        let summon = app.menuItems["menu.summon_coglet"]
        XCTAssertTrue(summon.waitForExistence(timeout: 5))
        // Native NSMenuItem exposes AXTitle, not AXLabel.
        XCTAssertEqual(summon.title, "Hide Babybear")
        summon.click()
        XCTAssertTrue(face.waitForNonExistence(timeout: 5), "Hide Babybear dismisses the visible face")
        XCTAssertFalse(chat.exists)
        status.click()
        XCTAssertTrue(summon.waitForExistence(timeout: 5))
        XCTAssertEqual(summon.title, "Show Babybear")
        summon.click()
        XCTAssertTrue(face.waitForExistence(timeout: 5), "Show Babybear restores the dismissed face")
        XCTAssertTrue(face.buttons["face.open_chat"].exists)
        face.buttons["face.open_chat"].rightClick()
        let hide = app.menuItems["face.menu.hide"]
        XCTAssertTrue(hide.waitForExistence(timeout: 5))
        hide.click()
        XCTAssertTrue(face.waitForNonExistence(timeout: 5))
        app.terminate()
    }

    @MainActor
    func testOrbToggleChatVoiceAndHide() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing"]
        app.launch()
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        let toggle = settings.descendants(matching: .any)["floatingOrbToggle"]
        XCTAssertTrue(toggle.exists)
        toggle.click()
        let orb = app.buttons["Open Softmax chat"]
        XCTAssertTrue(orb.waitForExistence(timeout: 5))
        orb.click()
        // AppKit exposes NSPanel as AXDialog, not AXWindow.
        let chat = app.dialogs["Softmax Chat"]
        XCTAssertTrue(chat.waitForExistence(timeout: 5))
        XCTAssertTrue(chat.buttons["chat.open_keyboard"].exists)
        XCTAssertTrue(chat.buttons["chat.voice.talk"].exists)
        chat.buttons["chat.open_keyboard"].click()
        XCTAssertTrue(chat.textViews["chat.draft"].waitForExistence(timeout: 5))
        XCTAssertFalse(chat.buttons["chat.send"].isEnabled)
        XCTAssertFalse(chat.buttons["chat.voice.stop"].exists)
        chat.buttons["chat.pair_router"].click()
        XCTAssertTrue(settings.buttons["Pair router…"].waitForExistence(timeout: 5))
        orb.rightClick()
        orb.rightClick()
        XCTAssertTrue(chat.buttons["chat.voice.talk"].waitForExistence(timeout: 5))
        let screenshot = XCTAttachment(screenshot: app.screenshot())
        screenshot.name = "orb-voice-panel"
        screenshot.lifetime = .keepAlways
        add(screenshot)
        settings.click()
        settings.buttons["settings.tab.general"].click()
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        XCTAssertTrue(toggle.isHittable)
        toggle.click()
        XCTAssertFalse(orb.exists)
        XCTAssertFalse(chat.exists)
        app.terminate()
    }

    /// The shared configuration entry must exist in both host surfaces without
    /// changing Settings navigation or hiding onboarding's login/voice controls.
    @MainActor
    func testRouterEnrollmentConfigurationInOnboardingAndSettings() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
        app.launch()
        defer { app.terminate() }
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["Continue"].click()
        onboarding.buttons["Continue"].click()
        let pair = onboarding.buttons["Pair router…"]
        guard pair.waitForExistence(timeout: 5) else {
            XCTFail("Final onboarding must expose router enrollment"); return
        }
        XCTAssertTrue(onboarding.descendants(matching: .any)["onboarding.hub.login_toggle"].exists)
        XCTAssertTrue(onboarding.buttons["Finish"].exists)
        pair.click()
        let sheet = app.sheets.firstMatch
        XCTAssertTrue(sheet.waitForExistence(timeout: 5))
        XCTAssertTrue(sheet.secureTextFields["Pairing code"].exists)
        XCTAssertTrue(sheet.buttons["Import QR image…"].exists)
        XCTAssertFalse(sheet.buttons["Connect router"].isEnabled, "An empty code must never enroll")
        // AutoFill heuristics are off; the secure pairing field must still accept typed input.
        let code = sheet.secureTextFields["Pairing code"]
        code.click()
        code.typeText("abc")
        XCTAssertFalse((code.value as? String ?? "").isEmpty, "Pairing code must accept typed input")
        sheet.buttons["Cancel"].click()
        XCTAssertFalse(sheet.exists)
        onboarding.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.buttons["Connections & Advanced"].click()
        XCTAssertTrue(settings.textFields["Search settings"].exists)
        XCTAssertTrue(settings.buttons["Keyboard shortcuts  ?"].exists)
        XCTAssertTrue(settings.buttons["Pair router…"].exists)
        settings.buttons["Pair router…"].click()
        XCTAssertTrue(sheet.waitForExistence(timeout: 5))
        XCTAssertTrue(sheet.secureTextFields["Pairing code"].exists)
        XCTAssertTrue(sheet.buttons["Import QR image…"].exists)
        sheet.buttons["Cancel"].click()
        XCTAssertFalse(sheet.exists)
        XCTAssertTrue(settings.buttons["General"].exists)
    }

    @MainActor
    func testLaunchAndOpenSettings() {
        let app = XCUIApplication()
        // Fresh, isolated onboarding state; never touches production preferences or TCC.
        app.launchArguments = ["--ui-testing"]
        app.launch()
        let onboarding = app.windows["Welcome to Softmax"]
        XCTAssertTrue(onboarding.waitForExistence(timeout: 10))
        onboarding.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        for tab in ["general", "avatar", "voice", "permissions", "connections", "plugins"] {
            XCTAssertTrue(settings.buttons["settings.tab." + tab].exists, "Missing settings tab: \(tab)")
        }
        settings.buttons["General"].click()
        let scroll = settings.scrollViews.firstMatch
        for _ in 0..<8 { scroll.scroll(byDeltaX: 0, deltaY: -180) }
        let check = settings.buttons["Check for Updates…"]
        XCTAssertTrue(check.exists)
        XCTAssertFalse(check.isEnabled, "UI-test/development builds must not start updater requests")
        let automatic = settings.descendants(matching: .any)["settings.updates.automatic_checks"]
        XCTAssertTrue(automatic.exists)
        XCTAssertFalse(automatic.isEnabled)
        let installs = settings.descendants(matching: .any)["settings.updates.automatic_installs"]
        XCTAssertTrue(installs.exists)
        XCTAssertFalse(installs.isEnabled)
        app.terminate()
    }
}

/// Samples AutoFill helper PIDs off the XCUI input path (20 ms, bounded).
private final class AutoFillHelperSampler: @unchecked Sendable {
    private let lock = NSLock()
    private var samples: [(uptime: TimeInterval, pids: [Int32])] = []
    private var overflow = false
    private let timer = DispatchSource.makeTimerSource(queue: .global(qos: .userInitiated))

    init(bundleID: String) {
        samples.reserveCapacity(1024)
        timer.schedule(deadline: .now(), repeating: .milliseconds(20))
        timer.setEventHandler { [weak self] in
            let pids = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
                .map(\.processIdentifier).sorted()
            self?.append(ProcessInfo.processInfo.systemUptime, pids)
        }
        timer.resume()
    }

    private func append(_ uptime: TimeInterval, _ pids: [Int32]) {
        lock.lock(); defer { lock.unlock() }
        if samples.count < 1024 { samples.append((uptime, pids)) } else { overflow = true }
    }

    func stop() -> (samples: [(uptime: TimeInterval, pids: [Int32])], overflow: Bool) {
        timer.cancel()
        lock.lock(); defer { lock.unlock() }
        return (samples, overflow)
    }
}

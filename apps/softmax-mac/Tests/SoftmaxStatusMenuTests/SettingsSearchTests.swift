import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
final class SettingsSearchTests: XCTestCase {
    private func assertFinds(_ query: String, tab: SettingsTab, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(SettingsTab.matching(query).contains(tab), query, file: file, line: line)
        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {})
        XCTAssertTrue(SoftmaxCommand.matching(query, in: commands).contains {
            $0.id == "settings-\(tab.route.capitalized)"
        }, query, file: file, line: line)
    }

    func testEveryBuiltInPluginNameFindsPluginsInBothSearches() {
        XCTAssertFalse(BuiltInPlugins.descriptors.isEmpty)
        for descriptor in BuiltInPlugins.descriptors {
            assertFinds(descriptor.name, tab: .plugins)
        }
        for word in ["gmail", "google", "slack", "github", "calendar", "reminders", "timer",
                     "clipboard", "notes", "finder", "mail", "volume"] {
            assertFinds(word, tab: .plugins)
        }
    }

    /// Display surfaces is registered apart from the list, and a row's title can differ from
    /// the descriptor's name. Both still have to be found.
    func testDisplaySurfacesAndPluginRowTitlesFindPluginsInBothSearches() {
        assertFinds(DisplaySurfacesPlugin.descriptor.name, tab: .plugins)
        for descriptor in BuiltInPlugins.descriptors + [DisplaySurfacesPlugin.descriptor] {
            assertFinds(PluginPresentation(descriptor).title, tab: .plugins)
        }
    }

    func testRowNamesAndReorderedWordsFindTheirTab() {
        for query in ["dark mode", "light mode", "launch at login", "LOGIN at launch", " \t dark\n mode "] {
            assertFinds(query, tab: .general)
        }
        for query in ["microphone", "screen awareness", "screen capture", "looking"] {
            assertFinds(query, tab: .permissions)
        }
        for query in ["supervised drive", "finder window counts", "display surfaces", "mcp servers",
                      "device identity", "signed browser work session"] {
            assertFinds(query, tab: .connections)
        }
        assertFinds("sound cues", tab: .voice)
    }

    func testAvatarAndEveryBearNameFindThePage() {
        for query in ["avatar", "bear", "colors"] + BearCatalog.bears.map(\.name) {
            assertFinds(query, tab: .avatar)
        }
        XCTAssertEqual(SettingsTab(route: "avatar"), .avatar)
    }

    func testEmptyWhitespaceAndNonsense() {
        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {})
        for query in ["", " \n\t "] {
            XCTAssertEqual(SettingsTab.matching(query), SettingsTab.allCases)
            XCTAssertEqual(SoftmaxCommand.matching(query, in: commands).map(\.id), commands.map(\.id))
        }
        for query in ["zzzxqv", "gmail zzzxqv", "dark zzzxqv"] {
            XCTAssertTrue(SettingsTab.matching(query).isEmpty)
            XCTAssertTrue(SoftmaxCommand.matching(query, in: commands).isEmpty)
        }
    }

    func testHighlightRangesRetainVisiblePartsWithoutDuplicatingOverlaps() {
        let title = "Settings → Voice & Shortcuts"
        XCTAssertEqual(SearchMatch.ranges(in: title, query: "short VOICE").map { String(title[$0]) },
                       ["Voice", "Short"])
        let repeated = "General General"
        XCTAssertEqual(SearchMatch.ranges(in: repeated, query: "gen general").map { String(repeated[$0]) },
                       ["General", "General"])
        XCTAssertTrue(SearchMatch.ranges(in: title, query: "volume").isEmpty)
        XCTAssertTrue(SearchMatch.ranges(in: title, query: " \t ").isEmpty)
    }
}

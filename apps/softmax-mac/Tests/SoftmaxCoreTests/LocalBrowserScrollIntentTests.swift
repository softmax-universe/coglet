import XCTest
@testable import SoftmaxCore

final class LocalBrowserScrollIntentTests: XCTestCase {
    func testWholeRequestGrammarAndFixedBound() {
        for (text, direction) in [("scroll up", LocalBrowserScrollIntent.up), ("scroll down", .down),
                                  (" SCROLL THE PAGE DOWN. ", .down), ("Scroll the page up.", .up)] {
            XCTAssertEqual(LocalBrowserScrollIntent.parse(text), direction)
        }
        XCTAssertEqual(LocalBrowserScrollIntent.up.dy, -600)
        XCTAssertEqual(LocalBrowserScrollIntent.down.dy, 600)
    }
    func testRejectsAmbiguityCompoundsAndConfusables() {
        for text in ["", "scroll", "scroll up and down", "scroll down then click", "don't scroll down",
                     "please scroll down", "scroll down in Notes", "scroll down 500", "scroll down twice",
                     "scroll down?", "scroll  down", "scroll down..", "scroll\ndown", "scroll\tdown",
                     "scroll\u{a0}down", "ѕcroll down", "scroll dоwn", "scroll down\u{200b}",
                     "\u{202e}scroll down", "scroll down\n", String(repeating: " ", count: 65) + "scroll up"] {
            XCTAssertNil(LocalBrowserScrollIntent.parse(text), text)
        }
    }
}

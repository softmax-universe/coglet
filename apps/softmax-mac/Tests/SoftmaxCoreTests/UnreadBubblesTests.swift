import XCTest
@testable import SoftmaxCore

final class UnreadBubblesTests: XCTestCase {
    private func pending(_ ids: [String], count: Int? = nil) -> HubPendingDomainUpdate {
        .init(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: count ?? ids.count,
              items: ids.map { .init(id: $0, text: "Update \($0)") })
    }

    func testOneToThreeUpdatesAreAllBubbles() {
        for ids in [["1"], ["2", "1"], ["3", "2", "1"]] {
            let bubbles = UnreadBubbles(pending(ids))
            XCTAssertEqual(bubbles.shown.map(\.id), ids)
            XCTAssertEqual(bubbles.stacked, 0)
            XCTAssertFalse(bubbles.canExpand)
        }
        XCTAssertFalse(UnreadBubbles(pending(["1"]), expanded: true).isExpanded, "nothing was stacked")
    }

    func testTheRestStackBehindTheNewestThreeAndExpand() {
        let update = pending(["5", "4", "3", "2", "1"])
        let collapsed = UnreadBubbles(update)
        XCTAssertEqual(collapsed.shown.map(\.id), ["5", "4", "3"])
        XCTAssertEqual(collapsed.stacked, 2)
        XCTAssertTrue(collapsed.canExpand)
        let expanded = UnreadBubbles(update, expanded: true)
        XCTAssertEqual(expanded.shown.count, 5)
        XCTAssertEqual(expanded.stacked, 0)
        XCTAssertTrue(expanded.isExpanded)
    }

    func testUpdatesWithoutTextStayCounted() {
        let few = UnreadBubbles(pending(["9", "8"], count: 9))
        XCTAssertEqual(few.stacked, 7)
        XCTAssertFalse(few.canExpand, "there is no text to expand to")
        XCTAssertEqual(UnreadBubbles(pending(["5", "4", "3", "2"], count: 9), expanded: true).stacked, 5)

        let older = UnreadBubbles(pending([], count: 3))
        XCTAssertEqual(older.shown, [.init(id: "", text: "3 new updates from Minecraft")])
        XCTAssertEqual(older.stacked, 0)
        XCTAssertEqual(UnreadBubbles(pending([], count: 1)).shown[0].text, "1 new update from Minecraft")
    }

    func testRemovingClosedUpdatesAndNews() {
        let update = pending(["3", "2", "1"], count: 4)
        XCTAssertEqual(update.removing([]), update)
        let two = update.removing(["2", "unknown"])
        XCTAssertEqual(two, pending(["3", "1"], count: 3))
        XCTAssertNil(pending(["1"]).removing(["1"]))

        XCTAssertFalse(update.hasNews(since: update))
        XCTAssertFalse(pending(["2", "1"]).hasNews(since: update), "closing one is not news")
        XCTAssertTrue(pending(["4", "3", "2"], count: 4).hasNews(since: update), "a full list drops its oldest")
        XCTAssertTrue(pending([], count: 2).hasNews(since: pending([], count: 1)))
    }
}

import XCTest
@testable import SoftmaxCore

final class RemoteComputerEditsTests: XCTestCase {
    private let studio = RemoteComputer(id: "a", name: "Studio", aliases: ["desk"], host: "studio.local")
    private let laptop = RemoteComputer(id: "b", name: "Laptop", host: "10.0.0.7")
    private var suite = ""
    private var defaults: UserDefaults!
    private var store: RemoteComputerStore!

    override func setUpWithError() throws {
        suite = "RemoteComputerEditsTests.\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        store = RemoteComputerStore(defaults: defaults)
        store.save([studio, laptop])
    }

    override func tearDown() { defaults.removePersistentDomain(forName: suite) }

    func testInvalidRowKeepsSavedValuesAndTypedTextWhileOtherRowsSave() {
        for (name, host) in [("Studio", "vnc://studio"), ("Studio", ""), ("  ", "studio.local"),
                             (String(repeating: "n", count: 129), "studio.local")] {
            var bad = studio; bad.name = name; bad.host = host; bad.aliases = ["new"]
            var good = laptop; good.host = " laptop.local "
            let result = store.saveEdits([bad, good])
            var saved = laptop; saved.host = "laptop.local"
            XCTAssertEqual(store.load(), [studio, saved])
            XCTAssertEqual(result.shown, [bad, saved])
            XCTAssertEqual(result.problems, ["“Studio” keeps its last saved values. \(RemoteComputerStore.problem(bad) ?? "")"])
        }
    }

    func testEachProblemNamesWhatIsWrong() {
        var noName = studio; noName.name = ""
        var badHost = laptop; badHost.host = "user@laptop"
        let problems = store.saveEdits([noName, badHost]).problems
        XCTAssertEqual(problems.count, 2)
        XCTAssertTrue(problems[0].contains("Studio") && problems[0].contains("Enter a name."), problems[0])
        XCTAssertTrue(problems[1].contains("Laptop") && problems[1].contains("Host must be"), problems[1])
        XCTAssertEqual(store.load(), [studio, laptop])
    }

    func testCorrectedRowSavesAndClearsTheProblem() {
        var edited = studio; edited.host = "vnc://studio"
        var shown = store.saveEdits([edited, laptop]).shown
        shown[0].host = "studio-2.local"
        let result = store.saveEdits(shown)
        XCTAssertTrue(result.problems.isEmpty)
        XCTAssertEqual(store.load().map(\.host), ["studio-2.local", "10.0.0.7"])
    }

    func testOnlyLeavingARowOutDeletesIt() {
        var bad = laptop; bad.name = ""
        let result = store.saveEdits([bad])
        XCTAssertEqual(store.load(), [laptop])
        XCTAssertEqual(result.shown, [bad])
        XCTAssertTrue(store.saveEdits([]).shown.isEmpty)
        XCTAssertTrue(store.load().isEmpty)
    }

    func testInvalidRowThatWasNeverSavedIsNotWritten() {
        let bad = RemoteComputer(id: "c", name: "New", host: "vnc://new")
        let result = store.saveEdits([studio, laptop, bad])
        XCTAssertEqual(store.load(), [studio, laptop])
        XCTAssertEqual(result.shown, [studio, laptop, bad])
        XCTAssertEqual(result.problems.count, 1)
    }
}

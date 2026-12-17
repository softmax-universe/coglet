import XCTest
@testable import CogletSurface

final class MemoryViewProjectionTests: XCTestCase {
    private let records = [
        MemoryViewRecord(id: "m1", writerID: "ann", witnessIDs: ["ann", "bob"]),
        MemoryViewRecord(id: "m2", writerID: "cy", witnessIDs: ["cy"])
    ]
    private func crew(_ members: [String], _ sharing: MemoryViewSharing = .shared) -> [MemoryViewGroup] {
        [MemoryViewGroup(id: "crew", sharing: sharing, memberIDs: members)]
    }
    private func view(_ reader: String, _ groups: [MemoryViewGroup]) throws -> [String] {
        try MemoryViewProjection.project(records: records, readerID: reader, groups: groups)
    }

    func testSharedViewAndDepartureMatchRust() throws {
        let before = crew(["ann", "bob", "cy"])
        for reader in ["ann", "bob", "cy"] {
            XCTAssertEqual(try view(reader, before), ["m1", "m2"])
        }
        let after = crew(["ann", "bob"])
        XCTAssertEqual(try view("cy", after), ["m2"])
        XCTAssertEqual(try view("ann", after), ["m1"])
        XCTAssertEqual(try view("bob", after), ["m1"])
        XCTAssertEqual(records[0].witnessIDs, ["ann", "bob"])
        XCTAssertEqual(records[1].witnessIDs, ["cy"])
        XCTAssertEqual(try view("ann", before), ["m1", "m2"], "no retained departure state")
    }

    func testPerCharacterNeverShares() throws {
        let groups = crew(["ann", "bob", "cy"], .perCharacter)
        XCTAssertEqual(try view("ann", groups), ["m1"])
        XCTAssertEqual(try view("cy", groups), ["m2"])
        XCTAssertEqual(try view("outsider", groups), [])
        XCTAssertEqual(try view("outsider", crew(["ann", "cy"])), [])
    }

    func testWriterCountsAsWitness() throws {
        let snapshot = [MemoryViewRecord(id: "r", writerID: "ann")]
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "ann"), ["r"])
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "bob",
            groups: crew(["ann", "bob"])), ["r"])
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "bob"), [])
        XCTAssertTrue(snapshot[0].witnessIDs.isEmpty)
    }

    func testMultipleGroupsDoNotTransferWitnesses() throws {
        let groups = [
            MemoryViewGroup(id: "ab", sharing: .shared, memberIDs: ["ann", "bob"]),
            MemoryViewGroup(id: "bc", sharing: .shared, memberIDs: ["bob", "cy"])
        ]
        let snapshot = [MemoryViewRecord(id: "a", writerID: "ann")]
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "bob", groups: groups), ["a"])
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "cy", groups: groups), [])
        XCTAssertEqual(try MemoryViewProjection.project(records: snapshot, readerID: "bob",
            groups: Array(groups.dropFirst())), [])
        XCTAssertTrue(snapshot[0].witnessIDs.isEmpty)
    }

    func testRawUTF8IdentityAndDeterministicOrder() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        let snapshot = [
            MemoryViewRecord(id: composed, writerID: composed),
            MemoryViewRecord(id: decomposed, writerID: decomposed),
            MemoryViewRecord(id: "A", writerID: composed),
            MemoryViewRecord(id: "a", writerID: composed)
        ]
        func bytes(_ ids: [String]) -> [[UInt8]] { ids.map { Array($0.utf8) } }
        XCTAssertEqual(bytes(try MemoryViewProjection.project(records: snapshot, readerID: composed)),
                       bytes(["A", "a", composed]))
        XCTAssertEqual(bytes(try MemoryViewProjection.project(records: snapshot, readerID: decomposed)),
                       bytes([decomposed]))
        let groups = [MemoryViewGroup(id: composed, sharing: .shared, memberIDs: [composed, decomposed]),
                      MemoryViewGroup(id: decomposed, sharing: .perCharacter, memberIDs: [])]
        let expected = bytes(["A", "a", decomposed, composed])
        XCTAssertEqual(bytes(try MemoryViewProjection.project(records: snapshot, readerID: composed, groups: groups)), expected)
        XCTAssertEqual(bytes(try MemoryViewProjection.project(records: snapshot.reversed(), readerID: composed,
            groups: groups.reversed())), expected)
        XCTAssertEqual(try MemoryViewProjection.project(records: [
            MemoryViewRecord(id: "r", writerID: "x", witnessIDs: [composed, decomposed])
        ], readerID: decomposed), ["r"])
    }

    func testWholeSnapshotValidationAndBounds() throws {
        typealias P = MemoryViewProjection
        let good = MemoryViewRecord(id: "r", writerID: "ann")
        func refuses(_ records: [MemoryViewRecord] = [], _ groups: [MemoryViewGroup] = [],
                     reader: String = "outsider", file: StaticString = #filePath, line: UInt = #line) {
            XCTAssertThrowsError(try P.project(records: records, readerID: reader, groups: groups), file: file, line: line)
        }
        let maxID = String(repeating: "é", count: 64)
        XCTAssertEqual(try P.project(records: [.init(id: maxID, writerID: maxID)], readerID: maxID), [maxID])
        for invalid in ["", "\u{0}", "x\n", "\u{7f}", "\u{85}", maxID + "a"] {
            refuses(reader: invalid)
            refuses([.init(id: invalid, writerID: "ann")])
            refuses([.init(id: "r", writerID: invalid)])
            refuses([.init(id: "r", writerID: "ann", witnessIDs: [invalid])])
            refuses([], [.init(id: invalid, sharing: .perCharacter, memberIDs: [])])
            refuses([], [.init(id: "g", sharing: .perCharacter, memberIDs: [invalid])])
        }
        refuses([good, good])
        refuses([.init(id: "r", writerID: "ann", witnessIDs: ["bob", "bob"])])
        refuses([], [.init(id: "g", sharing: .perCharacter, memberIDs: ["ann", "ann"])])
        let group = MemoryViewGroup(id: "g", sharing: .perCharacter, memberIDs: [])
        refuses([], [group, group])
        let witnesses = (0..<64).map { "w\($0)" }
        let atWitnessLimit = MemoryViewRecord(id: "r", writerID: "w0", witnessIDs: witnesses)
        XCTAssertEqual(try P.project(records: [atWitnessLimit], readerID: "w63"), ["r"])
        refuses([.init(id: "r", writerID: "w0", witnessIDs: witnesses + ["extra"])])
        refuses([.init(id: "r", writerID: "extra", witnessIDs: witnesses)])
        XCTAssertEqual(try P.project(records: [.init(id: "r", writerID: "extra",
            witnessIDs: Array(witnesses.prefix(63)))], readerID: "extra"), ["r"])
        let memberGroup = MemoryViewGroup(id: "g", sharing: .shared, memberIDs: witnesses)
        XCTAssertEqual(try P.project(records: [atWitnessLimit], readerID: "w1", groups: [memberGroup]), ["r"])
        refuses([], [.init(id: "g", sharing: .perCharacter, memberIDs: witnesses + ["extra"])])
        let groups = (0..<64).map { MemoryViewGroup(id: "g\($0)", sharing: .perCharacter, memberIDs: []) }
        XCTAssertEqual(try P.project(records: [], readerID: "ann", groups: groups), [])
        refuses([], groups + [.init(id: "extra", sharing: .perCharacter, memberIDs: [])])
        let many = (0..<2048).map { MemoryViewRecord(id: "r\($0)", writerID: "ann") }
        XCTAssertEqual(try P.project(records: many, readerID: "ann").count, 2048)
        refuses(many + [.init(id: "extra", writerID: "ann")])
        XCTAssertEqual(try P.project(records: [good], readerID: "ann"), ["r"], "refusals retain no state")
    }

    func testOfflineProjectionRecallAndRendering() throws {
        // Explicit composition; no projection result is written into witness metadata.
        let payloads = [
            RecallRecord(id: "m1", text: "{ann} gave {bob} the lantern and said \"{ann} is kind\"",
                         lastUsedMS: 0, stabilityMS: 1, pinned: true),
            RecallRecord(id: "m2", text: "lantern oil is stored in the cellar",
                         lastUsedMS: 0, stabilityMS: 1, pinned: true)
        ]
        func replay(_ reader: String, _ groups: [MemoryViewGroup]) throws -> [String] {
            let ids = Set(try view(reader, groups).map { Array($0.utf8) })
            let selected = try RecallSelection.select(payloads.filter { ids.contains(Array($0.id.utf8)) },
                query: RecallQuery(text: "lantern", nowMS: 0, seed: 1))
            return try selected.map { try ReaderPerspective.render(text: $0.record.text, reader: reader,
                names: [.init(id: "ann", displayName: "Annie")]) }
        }
        let before = crew(["ann", "bob", "cy"])
        XCTAssertEqual(try replay("ann", before).first, "You gave bob the lantern and said \"{ann} is kind\"")
        XCTAssertEqual(try replay("bob", before).first, "Annie gave you the lantern and said \"{ann} is kind\"")
        XCTAssertEqual(try replay("bob", before), try replay("bob", before))
        XCTAssertEqual(try replay("cy", crew(["ann", "bob"])), ["lantern oil is stored in the cellar"])
        XCTAssertEqual(try replay("ann", crew(["ann", "bob"])).count, 1)
    }
}

import XCTest
import Foundation
@testable import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class LedgerSizeTests: XCTestCase {
    private func fixture(_ body: (URL, FileSurfaceLedger) throws -> Void) throws {
        let parent = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: parent) }
        let directory = parent.appendingPathComponent("identity")
        try body(directory, FileSurfaceLedger(directory: directory, newIdentity: true))
    }

    private func assertExhausted(_ body: () throws -> Void, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try body(), file: file, line: line) { error in
            guard case SurfaceFailure.exhausted = error else {
                return XCTFail("expected exhausted, got \(error)", file: file, line: line)
            }
        }
    }

    func testSizePolicyBoundariesWithoutLargeAllocation() {
        XCTAssertEqual(LedgerSizePolicy.maximumBytes, 268_435_456)
        for limit: Int64 in [8, LedgerSizePolicy.maximumBytes] {
            for count: Int64 in [Int64.min, -1, 0, limit + 1, Int64.max] {
                XCTAssertFalse(LedgerSizePolicy.accepts(count, maximum: limit))
            }
            XCTAssertTrue(LedgerSizePolicy.accepts(1, maximum: limit))
            XCTAssertTrue(LedgerSizePolicy.accepts(limit, maximum: limit))
        }
        XCTAssertFalse(LedgerSizePolicy.accepts(1, maximum: 0))
        XCTAssertFalse(LedgerSizePolicy.accepts(1, maximum: -1))
        XCTAssertFalse(LedgerSizePolicy.accepts(1, maximum: LedgerSizePolicy.maximumBytes + 1))
    }

    func testRejectedFileSavesPreserveBytesAndCreateNoTemporaryFile() throws {
        try fixture { directory, store in
            let prior: [UInt8] = [0xa1, 0x61, 0x61, 0x01]
            try store.save(prior)
            let ledger = directory.appendingPathComponent("ledger.cbor")
            let before = try FileManager.default.attributesOfItem(atPath: ledger.path)
            assertExhausted { try store.save([]) }
            assertExhausted { try store.save([UInt8](repeating: 0, count: 9), maximumBytes: 8) }
            XCTAssertEqual(try Data(contentsOf: ledger), Data(prior))
            XCTAssertEqual(try FileSurfaceLedger(directory: directory).load(), prior)
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), ["ledger.cbor"])
            let after = try FileManager.default.attributesOfItem(atPath: ledger.path)
            XCTAssertEqual(before[.systemFileNumber] as? NSNumber, after[.systemFileNumber] as? NSNumber)
            XCTAssertEqual(before[.modificationDate] as? Date, after[.modificationDate] as? Date)
        }
    }

    func testInvalidSizeIsRejectedBeforeAttemptingOpen() throws {
        try fixture { directory, store in
            let moved = directory.appendingPathExtension("moved")
            try FileManager.default.moveItem(at: directory, to: moved)
            // A valid-size write now fails at open; invalid sizes must fail first.
            assertExhausted { try store.save([]) }
            assertExhausted { try store.save([UInt8](repeating: 1, count: 9), maximumBytes: 8) }
            XCTAssertThrowsError(try store.save([0xa0])) { error in
                guard case SurfaceFailure.system = error else { return XCTFail("expected open failure") }
            }
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: moved.path), ["ledger.cbor"])
        }
    }

    func testValidBoundarySaveAndPublicSaveReopen() throws {
        try fixture { directory, store in
            let bytes: [UInt8] = [0xa1, 0x61, 0x61, 0x01]
            try store.save(bytes, maximumBytes: Int64(bytes.count))
            XCTAssertEqual(try FileSurfaceLedger(directory: directory).load(), bytes)
            try store.save([0xa0])
            XCTAssertEqual(try FileSurfaceLedger(directory: directory).load(), [0xa0])
            let attrs = try FileManager.default.attributesOfItem(atPath: directory.appendingPathComponent("ledger.cbor").path)
            XCTAssertEqual((attrs[.posixPermissions] as? NSNumber)?.intValue, 0o600)
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), ["ledger.cbor"])
        }
    }

    func testRenameFailureCleansTemporaryFileAndDoesNotResetLedger() throws {
        try fixture { directory, store in
            let ledger = directory.appendingPathComponent("ledger.cbor")
            let retained = directory.appendingPathComponent("retained")
            let prior = try store.load()
            try FileManager.default.moveItem(at: ledger, to: retained)
            try FileManager.default.createDirectory(at: ledger, withIntermediateDirectories: false)
            XCTAssertThrowsError(try store.save([0xa1, 0x61, 0x61, 0x01]))
            XCTAssertEqual(try Data(contentsOf: retained), Data(prior))
            XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: directory.path)), ["ledger.cbor", "retained"])
            XCTAssertThrowsError(try FileSurfaceLedger(directory: directory).load())
            try FileManager.default.removeItem(at: ledger)
            try FileManager.default.moveItem(at: retained, to: ledger)
            XCTAssertEqual(try FileSurfaceLedger(directory: directory).load(), prior)
        }
    }

    func testLoadStillRejectsEmptyOversizedSymlinkAndInsecureFiles() throws {
        try fixture { directory, store in
            let ledger = directory.appendingPathComponent("ledger.cbor")
            let prior = try store.load()
            try Data().write(to: ledger)
            XCTAssertThrowsError(try store.load())
            // Sparse oversized file proves the production reader's bound without a huge buffer.
            XCTAssertEqual(truncate(ledger.path, off_t(LedgerSizePolicy.maximumBytes + 1)), 0)
            XCTAssertThrowsError(try store.load())
            try store.save(prior)
            XCTAssertEqual(chmod(ledger.path, 0o644), 0)
            XCTAssertThrowsError(try store.load())
            XCTAssertEqual(chmod(ledger.path, 0o600), 0)
            let retained = directory.appendingPathComponent("retained")
            try FileManager.default.moveItem(at: ledger, to: retained)
            try FileManager.default.createSymbolicLink(at: ledger, withDestinationURL: retained)
            XCTAssertThrowsError(try store.load())
            try FileManager.default.removeItem(at: ledger)
            XCTAssertThrowsError(try FileSurfaceLedger(directory: directory))
        }
    }
}

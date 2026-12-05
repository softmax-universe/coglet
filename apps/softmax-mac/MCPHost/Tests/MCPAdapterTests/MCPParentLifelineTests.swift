import XCTest
@testable import MCPHostCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class MCPParentLifelineTests: XCTestCase {
    func testEmptyLivePipeIsNonblockingAndEOFIsSticky() throws {
        let pipe = Pipe()
        let lifeline = try MCPParentLifeline(descriptor: pipe.fileHandleForReading.fileDescriptor)
        // The monitor owns its duplicate; closing the original cannot turn it
        // into a later-reused descriptor or make it lose parent EOF custody.
        try pipe.fileHandleForReading.close()
        let began = ProcessInfo.processInfo.systemUptime
        for _ in 0..<100 { XCTAssertTrue(lifeline.isAlive()) }
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - began, 1)
        try pipe.fileHandleForWriting.close()
        XCTAssertFalse(lifeline.isAlive())
        XCTAssertFalse(lifeline.isAlive())
    }

    func testUnexpectedParentBytesRevokeRatherThanRenewCustody() throws {
        let pipe = Pipe()
        defer { try? pipe.fileHandleForReading.close(); try? pipe.fileHandleForWriting.close() }
        let lifeline = try MCPParentLifeline(descriptor: pipe.fileHandleForReading.fileDescriptor)
        try pipe.fileHandleForWriting.write(contentsOf: Data([1]))
        XCTAssertFalse(lifeline.isAlive())
        XCTAssertFalse(lifeline.isAlive(), "draining unexpected bytes must not restore custody")
    }

    func testRejectsNullRegularFileWriteEndAndSocket() throws {
        XCTAssertThrowsError(try MCPParentLifeline(descriptor: -1))
        let null = try FileHandle(forReadingFrom: URL(fileURLWithPath: "/dev/null"))
        defer { try? null.close() }
        XCTAssertThrowsError(try MCPParentLifeline(descriptor: null.fileDescriptor))
        let regular = try FileHandle(forReadingFrom: URL(fileURLWithPath: #filePath))
        defer { try? regular.close() }
        XCTAssertThrowsError(try MCPParentLifeline(descriptor: regular.fileDescriptor))
        let pipe = Pipe()
        defer { try? pipe.fileHandleForReading.close(); try? pipe.fileHandleForWriting.close() }
        XCTAssertThrowsError(try MCPParentLifeline(descriptor: pipe.fileHandleForWriting.fileDescriptor))
        var sockets: [Int32] = [-1, -1]
        #if canImport(Darwin)
        let stream = SOCK_STREAM
        #else
        let stream = Int32(SOCK_STREAM.rawValue)
        #endif
        XCTAssertEqual(socketpair(AF_UNIX, stream, 0, &sockets), 0)
        defer { close(sockets[0]); close(sockets[1]) }
        XCTAssertThrowsError(try MCPParentLifeline(descriptor: sockets[0]))
    }

    func testActualWriterProcessSIGKILLClosesCustodyWithoutShutdownCallback() throws {
        // The shell owns the only remaining write end while blocked on a
        // separate stdin pipe. SIGKILL cannot execute a shutdown callback.
        let output = Pipe(), control = Pipe()
        let lifeline = try MCPParentLifeline(descriptor: output.fileHandleForReading.fileDescriptor)
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/sh")
        child.arguments = ["-c", "read line"]
        child.environment = [:]
        child.standardInput = control
        child.standardOutput = output
        child.standardError = FileHandle.nullDevice
        defer {
            if child.isRunning { kill(child.processIdentifier, SIGKILL); child.waitUntilExit() }
            try? output.fileHandleForReading.close(); try? output.fileHandleForWriting.close()
            try? control.fileHandleForReading.close(); try? control.fileHandleForWriting.close()
        }
        try child.run()
        try? output.fileHandleForWriting.close()
        XCTAssertTrue(lifeline.isAlive(), "actual pre-exit live writer control")
        XCTAssertEqual(kill(child.processIdentifier, SIGKILL), 0)
        child.waitUntilExit()
        XCTAssertFalse(lifeline.isAlive(), "kernel EOF revokes custody on owner death")
        XCTAssertFalse(lifeline.isAlive())
    }

    func testContinuousIngressCannotStarveOwnerLossOrControlLoop() throws {
        let pipe = Pipe()
        defer { try? pipe.fileHandleForReading.close(); try? pipe.fileHandleForWriting.close() }
        let lifeline = try MCPParentLifeline(descriptor: pipe.fileHandleForReading.fileDescriptor)
        var received = 0
        XCTAssertTrue(MCPControlBatch.drain(parent: lifeline) {
            received += 1
            return true // Continuously readable, never an idle receive.
        })
        XCTAssertEqual(received, 32, "signals/consent must regain control even under continuous ingress")
        received = 0
        let live = try MCPControlBatch.drain(parent: lifeline) {
            received += 1
            if received == 7 { try pipe.fileHandleForWriting.close() }
            return true
        }
        XCTAssertFalse(live, "EOF must exit the outer helper loop, not just its current batch")
        XCTAssertEqual(received, 7, "no additional frame may be processed after observed owner loss")
        XCTAssertFalse(MCPControlBatch.drain(parent: lifeline) { XCTFail("revoked owner dispatched a frame"); return true })
    }
}

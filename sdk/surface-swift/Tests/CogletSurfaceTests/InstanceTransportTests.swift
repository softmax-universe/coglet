// Opt-in linked-native qualification. No dynamic symbol loading or mock runtime.
#if COGLET_EMBEDDED_NATIVE_TESTS
import XCTest
import Foundation
import CogletTypes
import CogletSurface

@_silgen_name("coglet_runtime_instance_create")
private func instanceCreate(_ bytes: UnsafePointer<UInt8>?, _ n: Int, _ out: UnsafeMutablePointer<OpaquePointer?>?) -> Int32
@_silgen_name("coglet_runtime_instance_start")
private func instanceStart(_ p: OpaquePointer?, _ bytes: UnsafePointer<UInt8>?, _ n: Int) -> Int32
@_silgen_name("coglet_runtime_instance_status")
private func instanceStatus(_ p: OpaquePointer?) -> Int32
@_silgen_name("coglet_runtime_instance_stop")
private func instanceStop(_ p: OpaquePointer?) -> Int32
@_silgen_name("coglet_runtime_instance_destroy")
private func instanceDestroy(_ p: OpaquePointer?) -> Int32
@_silgen_name("coglet_surface_open_instance")
private func instanceOpen(_ p: OpaquePointer?, _ version: UInt32, _ out: UnsafeMutablePointer<OpaquePointer?>?) -> Int32
@_silgen_name("coglet_surface_send")
private func linkSend(_ p: OpaquePointer?, _ bytes: UnsafePointer<UInt8>?, _ n: Int) -> Int32
@_silgen_name("coglet_surface_recv")
private func linkRecv(_ p: OpaquePointer?, _ bytes: UnsafeMutablePointer<UInt8>?, _ cap: Int, _ n: UnsafeMutablePointer<Int>?) -> Int32
@_silgen_name("coglet_surface_close")
private func linkClose(_ p: OpaquePointer?)

final class InstanceTransportTests: XCTestCase {
    private func abi(failOpen: Bool = false) -> SurfaceRuntimeInstanceABI {
        let open: SurfaceRuntimeInstanceABI.Open
        if failOpen {
            // Fault AFTER a real native allocation: owner destroy will remain
            // busy if the SDK fails to close the returned link on this path.
            open = { p, v, out in
                let result = instanceOpen(p, v, out)
                return result == 0 ? -2 : result
            }
        } else { open = { instanceOpen($0, $1, $2) } }
        return .init(create: { instanceCreate($0, $1, $2) },
                     start: { instanceStart($0, $1, $2) }, status: { instanceStatus($0) },
                     stop: { instanceStop($0) }, destroy: { instanceDestroy($0) }, open: open,
                     send: { linkSend($0, $1, $2) }, recv: { linkRecv($0, $1, $2, $3) },
                     close: { linkClose($0) })
    }
    private func surface(_ i: Int) -> String { "surface:" + String(repeating: i == 0 ? "b" : "d", count: 64) }
    private func coglet(_ i: Int) -> String { "coglet:" + String(repeating: i == 0 ? "a" : "c", count: 64) }
    private func owner(_ i: Int, failOpen: Bool = false) throws -> EmbeddedRuntimeInstance {
        let binding = try JSONSerialization.data(withJSONObject: ["surface": surface(i), "permitted_coglets": [coglet(i)]])
        return try EmbeddedRuntimeInstance(abi: abi(failOpen: failOpen), bindingJSON: Array(binding))
    }
    private func start(_ owner: EmbeddedRuntimeInstance, _ i: Int, _ root: URL) throws {
        let repo = try XCTUnwrap(ProcessInfo.processInfo.environment["COGLET_EMBEDDED_FIXTURE_ROOT"])
        let cases = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: repo)
            .appendingPathComponent("conformance/abi/cases.json"))) as! [[String: Any]]
        let fixture = try XCTUnwrap(cases.first { $0["name"] as? String == "no-effects" })
        let steps = fixture["steps"] as! [[String: Any]]
        var setup = steps[0]["send"] as! [String: Any]
        var manifest = setup["manifest"] as! [String: Any]
        manifest["id"] = coglet(i); setup["manifest"] = manifest
        let config = try JSONSerialization.data(withJSONObject: ["wal": root.appendingPathComponent("\(i).wal").path, "setup": setup])
        try owner.start(configurationJSON: Array(config))
        XCTAssertEqual(try owner.status(), 0)
    }
    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("swift-instances-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }
    private func hello(_ link: EmbeddedSurfaceTransport, _ i: Int) throws {
        let bytes = try SurfaceWire.encode(.message("hello", .record([
            ("surface", .text(surface(i))), ("offer", .record([("versions", .array([.text("0.1")]))])),
            ("clock", .unsigned(1000)), ("correlation_id", .text(String(repeating: "1", count: 32)))
        ])), from: .surface)
        XCTAssertTrue(try link.send(bytes))
    }
    private func receive(_ link: EmbeddedSurfaceTransport, kind: String) throws -> CBORValue {
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            if let bytes = try link.receive() {
                let message = try SurfaceWire.decode(bytes, from: .runtime)
                if message["type"] == .text(kind) { return message }
                XCTAssertEqual(message["type"], .text("health"))
            }
            Thread.sleep(forTimeInterval: 0.001)
        }
        XCTFail("native runtime did not return \(kind)")
        throw SurfaceFailure.closed
    }
    func testTwoInstanceTransportsNeverCrossRoute() throws {
        let root = try directory()
        let a = try owner(0), b = try owner(1)
        try start(a, 0, root); try start(b, 1, root)
        let la = try EmbeddedSurfaceTransport(instance: a), lb = try EmbeddedSurfaceTransport(instance: b)
        defer { la.close(); lb.close() }
        try hello(la, 1) // b's identity is not authenticated on a's link.
        let error = try receive(la, kind: "error")
        XCTAssertTrue(String(describing: error).contains("unauthenticated"))
        try hello(lb, 1)
        _ = try receive(lb, kind: "hello_reply")
        la.close()
        let replacement = try EmbeddedSurfaceTransport(instance: a)
        defer { replacement.close() }
        try hello(replacement, 0)
        _ = try receive(replacement, kind: "hello_reply")
    }
    func testCloseOneInstanceLeavesOtherUsable() throws {
        let root = try directory()
        let a = try owner(0), b = try owner(1)
        try start(a, 0, root); try start(b, 1, root)
        let la = try EmbeddedSurfaceTransport(instance: a), lb = try EmbeddedSurfaceTransport(instance: b)
        defer { la.close(); lb.close() }
        try hello(la, 0); _ = try receive(la, kind: "hello_reply")
        la.close(); XCTAssertTrue(try a.stop()); XCTAssertTrue(try a.destroy())
        XCTAssertThrowsError(try EmbeddedSurfaceTransport(instance: a))
        XCTAssertEqual(try b.status(), 0)
        try hello(lb, 1); _ = try receive(lb, kind: "hello_reply")
    }
    func testBusyStopRetainsOwnerUntilLinksClose() throws {
        var a: EmbeddedRuntimeInstance? = try owner(0)
        weak var retained = a
        let first = try EmbeddedSurfaceTransport(instance: a!)
        var second: EmbeddedSurfaceTransport? = try EmbeddedSurfaceTransport(instance: a!)
        XCTAssertFalse(try a!.stop()); XCTAssertFalse(try a!.destroy())
        XCTAssertEqual(try a!.status(), 1)
        a = nil
        XCTAssertNotNil(retained)
        first.close(); first.close()
        XCTAssertNotNil(retained)
        XCTAssertFalse(try retained!.destroy())
        second = nil // deinit closes the final link before destroying owner.
        XCTAssertNil(second)
        XCTAssertNil(retained)
        let retry = try owner(0)
        let link = try EmbeddedSurfaceTransport(instance: retry)
        XCTAssertFalse(try retry.destroy())
        link.close()
        XCTAssertTrue(try retry.stop()); XCTAssertTrue(try retry.destroy())
        XCTAssertTrue(try retry.destroy())
        XCTAssertThrowsError(try retry.status())
    }
    func testInstanceOpenFailureClosesReturnedLink() throws {
        let a = try owner(0, failOpen: true)
        XCTAssertThrowsError(try EmbeddedSurfaceTransport(instance: a)) { error in
            XCTAssertEqual(error as? SurfaceFailure, .protocolViolation("ABI instance open failed: -2"))
        }
        XCTAssertTrue(try a.destroy(), "returned native link must close before error escapes")
    }
}
#endif

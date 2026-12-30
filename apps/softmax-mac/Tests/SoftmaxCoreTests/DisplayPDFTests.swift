import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayPDFTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var closed = false
        var updates: [DisplayPDFUpdate] = []
        func close() { closed = true }
        func updatePDF(_ update: DisplayPDFUpdate) -> DisplayPDFState? {
            guard !closed, update.page.map({ $0 <= 2 }) ?? true else { return nil }
            updates.append(update)
            return DisplayPDFState(page: update.page ?? 1, pages: 2, selection: "selected", matches: 1, truncated: false)
        }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); return window
        }
    }
    private func file() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = folder.appendingPathComponent("fixture.pdf")
        try Data("%PDF-1.7\nfixture".utf8).write(to: url)
        addTeardownBlock { try FileManager.default.removeItem(at: folder) }
        return url
    }
    func testFileAdmissionBoundsSignatureAndSymlinkEscape() throws {
        let url = try file(), policy = DisplayURLPolicy(allowedFolders: [])
        XCTAssertThrowsError(try DisplayPDFFile.read(url, policy: policy))
        let allowed = policy.allowing(userChosen: url.deletingLastPathComponent())
        XCTAssertEqual(try DisplayPDFFile.read(url, policy: allowed).prefix(5), Data("%PDF-".utf8))
        XCTAssertThrowsError(try DisplayPDFFile.read(URL(string: "https://example.com/a.pdf")!, policy: allowed))
        try Data("not PDF".utf8).write(to: url)
        XCTAssertThrowsError(try DisplayPDFFile.read(url, policy: allowed))
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: UInt64(DisplayPDFFile.maxBytes + 1)); try handle.close()
        XCTAssertThrowsError(try DisplayPDFFile.read(url, policy: allowed))
        let outside = try file()
        let link = url.deletingLastPathComponent().appendingPathComponent("escape.pdf")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: outside)
        XCTAssertThrowsError(try DisplayPDFFile.read(link, policy: allowed))
    }
    func testUpdateValidation() throws {
        for update in [DisplayPDFUpdate(page: 0), .init(page: 2001), .init(search: String(repeating: "x", count: 257)),
                       .init(callout: "note"), .init(search: "", callout: "note"),
                       .init(search: "x", callout: String(repeating: "x", count: 1025))] {
            XCTAssertThrowsError(try update.validate())
        }
        try DisplayPDFUpdate(page: 2000, search: "text", callout: "note", sidebar: .outline).validate()
    }
    func testToolsOwnershipReadbackCloseDisableAndFailedShowCleanup() async throws {
        let url = try file(), host = Host()
        let manager = DisplaySurfaceManager(host: host, policy: .init(allowedFolders: [url]))
        let tools = DisplayTools(surfaces: manager)
        func call(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.toolSet.tools.first { $0.name == name }).perform(args)
        }
        let shown = try await call("display.show_pdf", ["url": url.absoluteString, "page": 2, "search": "hello"])
        let id = try XCTUnwrap(shown["id"] as? String)
        XCTAssertEqual((shown["state"] as? [String: Any])?["page"] as? Int, 2)
        let read = try await call("display.update_pdf", ["id": id])
        XCTAssertEqual((read["state"] as? [String: Any])?["selection"] as? String, "selected")
        let foreign = try manager.open(.pdf(url))
        let denied = try await call("display.update_pdf", ["id": foreign.uuidString])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        for value: Any in [true, "2", 1.5, 0, 2001] {
            do { _ = try await call("display.update_pdf", ["id": id, "page": value]); XCTFail("invalid page") } catch {}
        }
        let failed = try await call("display.show_pdf", ["url": url.absoluteString, "page": 3])
        XCTAssertEqual(failed["error"] as? String, "Denied")
        XCTAssertTrue(host.windows.last!.closed)
        XCTAssertEqual(manager.list().count, 2)
        _ = try await call("display.close", ["id": id])
        let stale = try await call("display.update_pdf", ["id": id])
        XCTAssertEqual(stale["error"] as? String, "Denied")
        manager.setEnabled(false)
        let disabled = try await call("display.show_pdf", ["url": url.absoluteString])
        XCTAssertEqual(disabled["error"] as? String, "Unavailable")
    }
}

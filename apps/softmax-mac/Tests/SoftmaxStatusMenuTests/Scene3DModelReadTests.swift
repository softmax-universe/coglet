import AppKit
import Darwin
import SceneKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class Scene3DModelReadTests: XCTestCase {
    private let limit = DisplayScene3D.maxModelBytes

    private func withFolder(_ body: (URL) throws -> Void) throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try body(folder)
    }

    /// Sparse padding keeps fixtures cheap; the reader must still account for every byte.
    private func resize(_ url: URL, to count: Int) throws {
        let handle = try FileHandle(forWritingTo: url)
        defer { try? handle.close() }
        try handle.truncate(atOffset: UInt64(count))
    }

    private func assertByteLimit(_ body: () throws -> Data,
                                 file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try body(), file: file, line: line) {
            XCTAssertEqual(($0 as? URLError)?.code, .dataLengthExceedsMaximum, file: file, line: line)
        }
    }

    func testExactLimitAcceptedByReaderAndLimitPlusOneRefusedBeforeRead() throws {
        try withFolder { folder in
            // Deliberately parser-invalid: this test measures file admission, not SceneKit decoding.
            let url = folder.appendingPathComponent("bytes.usdz")
            try Data([0x42]).write(to: url)
            try resize(url, to: limit)
            var consumed = 0
            let data = try Scene3DModelReader.read(url, didRead: { consumed = $0 })
            XCTAssertEqual(data.count, limit)
            XCTAssertEqual(consumed, limit)
            try resize(url, to: limit + 1)
            consumed = 0
            assertByteLimit { try Scene3DModelReader.read(url, didRead: { consumed = $0 }) }
            XCTAssertEqual(consumed, 0, "oversized descriptor metadata must refuse before allocation/read")
        }
    }

    func testGrowthAfterInspectionConsumesOnlyLimitAndOneSentinel() throws {
        try withFolder { folder in
            let url = folder.appendingPathComponent("growing.obj")
            try Data("v 0 0 0\n".utf8).write(to: url)
            var consumed = 0
            assertByteLimit {
                try Scene3DModelReader.read(url, didInspect: {
                    try self.resize(url, to: self.limit * 4)
                }, didRead: { consumed = $0 })
            }
            XCTAssertEqual(consumed, limit + 1, "never consume the rest of a growing inode")
        }
    }

    func testPathReplacementCannotSwitchTheOpenedFile() throws {
        try withFolder { folder in
            let url = folder.appendingPathComponent("original.obj")
            let replacement = folder.appendingPathComponent("replacement.obj")
            let original = Data("o original\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n".utf8)
            try original.write(to: url)
            try Data("different".utf8).write(to: replacement)
            try resize(replacement, to: limit * 4)
            let data = try Scene3DModelReader.read(url, didInspect: {
                XCTAssertEqual(rename(replacement.path, url.path), 0)
            })
            XCTAssertEqual(data, original)
            assertByteLimit { try Scene3DModelReader.read(url) }
        }
    }

    func testNonRegularFilesRefusedWithoutWaitingForAWriter() throws {
        try withFolder { folder in
            let fifo = folder.appendingPathComponent("pipe.obj")
            XCTAssertEqual(mkfifo(fifo.path, 0o600), 0)
            for url in [folder, fifo] {
                XCTAssertThrowsError(try Scene3DModelReader.read(url)) {
                    XCTAssertEqual(($0 as? URLError)?.code, .cannotOpenFile)
                }
            }
        }
    }

    func testByteLimitAndParserFailuresKeepShownSceneAndWindowsAtCapacity() async throws {
        final class Host: DisplaySurfaceHost {
            var windows: [AppKitDisplaySurfaceWindow] = []
            let policy: DisplayURLPolicy
            init(policy: DisplayURLPolicy) { self.policy = policy }
            func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                            onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
                let window = AppKitDisplaySurfaceWindow(id: id, content: content, title: title,
                    policy: policy, after: nil, onClosed: onClosed)
                windows.append(window)
                return window
            }
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        do {
            let tooLarge = folder.appendingPathComponent("large.obj")
            let invalid = folder.appendingPathComponent("invalid.obj")
            try Data([0]).write(to: tooLarge)
            try resize(tooLarge, to: limit + 1)
            try Data("v not-a-number 0 0\nf 1 2 3\n".utf8).write(to: invalid)
            assertByteLimit { try Scene3DModelReader.read(tooLarge) }
            XCTAssertFalse(try Scene3DModelReader.read(invalid).isEmpty,
                           "parser failure is not a reader byte-limit refusal")
            let shown = DisplayScene3D(parts: [.init(id: "keep", shape: .box)])
            let session = Scene3DSession(scene: shown)
            defer { session.release() }
            session.steer { $0.zoom(0.5) }
            let orbit = session.orbit
            let node = try XCTUnwrap(session.graph.rootNode.childNode(withName: "keep", recursively: true))
            let policy = DisplayURLPolicy(allowedFolders: [folder])
            let host = Host(policy: policy)
            let manager = DisplaySurfaceManager(host: host, policy: policy)
            defer { host.windows.forEach { $0.close() } }
            for index in 0..<(DisplaySurfaceManager.maxSurfaces - 1) { try manager.open(.text("Keep \(index)")) }
            let sceneID = try manager.open(.scene3d(shown))
            let surfaces = manager.list()
            let windows = host.windows.compactMap(\.window)
            XCTAssertEqual(windows.count, DisplaySurfaceManager.maxSurfaces)
            for url in [tooLarge, invalid] {
                let scene = DisplayScene3D(model: url.absoluteString)
                XCTAssertTrue(session.update(scene))
                await session.finishPreparation()
                XCTAssertNotNil(session.failure)
                XCTAssertEqual(session.description, shown)
                XCTAssertEqual(session.parts, ["keep"])
                XCTAssertEqual(session.orbit, orbit)
                XCTAssertTrue(session.graph.rootNode.childNode(withName: "keep", recursively: true) === node)
                XCTAssertTrue(try manager.updateScene(sceneID, scene: scene))
                await host.windows.last?.finishScenePreparation()
                XCTAssertEqual(host.windows.last?.sceneParts, ["keep"])
                XCTAssertEqual(manager.list().map(\.id), surfaces.map(\.id))
                for (surface, window) in zip(host.windows, windows) {
                    XCTAssertTrue(surface.window === window)
                    XCTAssertNotNil(window.contentView)
                }
            }
        }
    }
}

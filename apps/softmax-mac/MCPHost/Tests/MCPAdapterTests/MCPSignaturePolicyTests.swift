import Foundation
import XCTest
@testable import MCPHostCore
#if os(macOS)
import Security
#endif

final class MCPSignaturePolicyTests: MCPHostTestCase {
    let exceptions = ["com.apple.security.get-task-allow", "get-task-allow",
        "com.apple.security.cs.allow-dyld-environment-variables",
        "com.apple.security.cs.disable-library-validation", "com.apple.security.cs.allow-jit",
        "com.apple.security.cs.allow-unsigned-executable-memory",
        "com.apple.security.cs.disable-executable-page-protection", "future.unreviewed.entitlement"]

    func testUnhardenedAndExceptionSignaturesCannotReachCredentialLoader() throws {
        var attempts = 0
        for role: MCPSignaturePolicy.Role in [.app, .helper, .runtime] {
            for flags: UInt32 in [0, 2, 0x2000] {
                XCTAssertThrowsError(try MCPDeploymentAuthority.loadCredential(authorize: {
                    try MCPSignaturePolicy.validate(flags: flags, entitlementKeys: [], role: role)
                }, load: { attempts += 1; return "fixture-only" }))
            }
            for key in exceptions {
                // Even an explicitly false exception key is outside the closed
                // product entitlement profile; its value cannot waive review.
                XCTAssertThrowsError(try MCPDeploymentAuthority.loadCredential(authorize: {
                    try MCPSignaturePolicy.validate(flags: 0x10000, entitlementKeys: [key], role: role)
                }, load: { attempts += 1; return "fixture-only" }), key)
            }
        }
        XCTAssertEqual(attempts, 0)
        XCTAssertEqual(try MCPDeploymentAuthority.loadCredential(authorize: {
            try MCPSignaturePolicy.validate(flags: 0x10000, entitlementKeys: [], role: .helper)
        }, load: { attempts += 1; return "fixture-only" }), "fixture-only")
        XCTAssertEqual(attempts, 1)
    }

    func testOnlyReviewedAppEntitlementsAllowed() throws {
        let keys: Set<String> = ["com.apple.security.device.audio-input", "com.apple.security.network.client",
            "com.apple.security.network.server", "com.apple.application-identifier", "com.apple.developer.team-identifier"]
        XCTAssertNoThrow(try MCPSignaturePolicy.validate(flags: 0x10000, entitlementKeys: keys, role: .app))
        XCTAssertThrowsError(try MCPSignaturePolicy.validate(flags: 0x10000, entitlementKeys: keys, role: .helper))
        XCTAssertThrowsError(try MCPSignaturePolicy.validate(flags: 0x10000, entitlementKeys: keys, role: .runtime))
    }

    func testUniversalHeaderBoundsAndAllOffsets() throws {
        func header(_ offsets: [UInt32], sizes: [UInt32] = [32, 32]) -> Data {
            var words: [UInt32] = [0xcafebabe, UInt32(offsets.count)]
            for (i, offset) in offsets.enumerated() { words += [0x0100000c, UInt32(i), offset, sizes[i], 0] }
            return Data(words.flatMap { value in [UInt8(value >> 24), UInt8((value >> 16) & 255), UInt8((value >> 8) & 255), UInt8(value & 255)] })
        }
        XCTAssertEqual(try MCPSignaturePolicy.sliceOffsets(header: header([64, 128]), fileSize: 160), [64, 128])
        XCTAssertThrowsError(try MCPSignaturePolicy.sliceOffsets(header: header([64, 80]), fileSize: 160))
        XCTAssertThrowsError(try MCPSignaturePolicy.sliceOffsets(header: header([4, 128]), fileSize: 160))
        XCTAssertThrowsError(try MCPSignaturePolicy.sliceOffsets(header: header([64, 144]), fileSize: 160))
        XCTAssertThrowsError(try MCPSignaturePolicy.sliceOffsets(header: Data([0xca, 0xfe, 0xba, 0xbe]), fileSize: 160))
        XCTAssertNil(try MCPSignaturePolicy.sliceOffsets(header: Data([0xcf, 0xfa, 0xed, 0xfe]), fileSize: 32))
    }

    #if os(macOS)
    private func run(_ executable: String, _ arguments: [String], environment: [String: String]? = nil) throws -> Int32 {
        let process = Process(); process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments; process.environment = environment
        try process.run(); process.waitUntilExit(); return process.terminationStatus
    }
    private func code(_ path: URL) throws -> SecStaticCode {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(path as CFURL, [], &code) == errSecSuccess, let code else {
            throw MCPFailure("unavailable", "fixture signature unavailable")
        }
        XCTAssertEqual(SecStaticCodeCheckValidity(code, [], nil), errSecSuccess)
        return code
    }
    func testNativeMixedUniversalSlicesCannotHideUnhardenedCode() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-fat-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("main.c")
        try Data("int main(void) { return 0; }\n".utf8).write(to: source)
        var hardened: [URL] = [], weak: [URL] = []
        for arch in ["arm64", "x86_64"] {
            let binary = root.appendingPathComponent(arch), secure = root.appendingPathComponent(arch + "-hard")
            XCTAssertEqual(try run("/usr/bin/clang", ["-arch", arch, source.path, "-o", binary.path]), 0)
            XCTAssertEqual(try run("/usr/bin/codesign", ["--force", "--sign", "-", "--timestamp=none", binary.path]), 0)
            try FileManager.default.copyItem(at: binary, to: secure)
            XCTAssertEqual(try run("/usr/bin/codesign", ["--force", "--sign", "-", "--options", "runtime", "--timestamp=none", secure.path]), 0)
            weak.append(binary); hardened.append(secure)
        }
        for index in 0..<2 {
            let mixed = root.appendingPathComponent("mixed-\(index)")
            var paths = hardened.map(\.path); paths[index] = weak[index].path
            XCTAssertEqual(try run("/usr/bin/lipo", ["-create"] + paths + ["-output", mixed.path]), 0)
            XCTAssertThrowsError(try MCPSignaturePolicy.validateAllSlices(code: code(mixed), role: .helper))
        }
        let good = root.appendingPathComponent("all-hardened")
        XCTAssertEqual(try run("/usr/bin/lipo", ["-create"] + hardened.map(\.path) + ["-output", good.path]), 0)
        XCTAssertNoThrow(try MCPSignaturePolicy.validateAllSlices(code: code(good), role: .helper))
    }
    func testNativeCodeDirectoryAndEntitlementsAreActuallyInspected() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-signature-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("main.c"), binary = root.appendingPathComponent("peer")
        try Data("int main(void) { return 0; }\n".utf8).write(to: source)
        XCTAssertEqual(try run("/usr/bin/clang", [source.path, "-o", binary.path]), 0)
        XCTAssertEqual(try run("/usr/bin/codesign", ["--force", "--sign", "-", "--timestamp=none", binary.path]), 0)
        XCTAssertThrowsError(try MCPSignaturePolicy.validate(code: code(binary), role: .helper))
        let hardened = root.appendingPathComponent("hardened")
        try FileManager.default.copyItem(at: binary, to: hardened)
        XCTAssertEqual(try run("/usr/bin/codesign", ["--force", "--sign", "-", "--options", "runtime", "--timestamp=none", hardened.path]), 0)
        let hardenedCode = try code(hardened)
        // Inspect the CodeDirectory written by the real codesign tool rather
        // than relying on a C enum constant that Security does not export to Swift.
        var information: CFDictionary?
        XCTAssertEqual(SecCodeCopySigningInformation(hardenedCode, [], &information), errSecSuccess)
        let flags = try XCTUnwrap((information as? [String: Any])?[kSecCodeInfoFlags as String] as? NSNumber)
        XCTAssertEqual(flags.uint32Value & MCPSignaturePolicy.hardenedRuntime, MCPSignaturePolicy.hardenedRuntime)
        XCTAssertNoThrow(try MCPSignaturePolicy.validate(code: hardenedCode, role: .helper))
        XCTAssertEqual(try run(hardened.path, []), 0, "hardened positive fixture must really execute")
        for (index, key) in exceptions.enumerated() {
            let changed = root.appendingPathComponent("exception-\(index)")
            try FileManager.default.copyItem(at: binary, to: changed)
            let entitlements = root.appendingPathComponent("entitlements.plist")
            try PropertyListSerialization.data(fromPropertyList: [key: true], format: .xml, options: 0).write(to: entitlements)
            XCTAssertEqual(try run("/usr/bin/codesign", ["--force", "--sign", "-", "--options", "runtime", "--timestamp=none", "--entitlements", entitlements.path, changed.path]), 0)
            XCTAssertThrowsError(try MCPSignaturePolicy.validate(code: code(changed), role: .helper), key)
        }
    }
    #endif
}

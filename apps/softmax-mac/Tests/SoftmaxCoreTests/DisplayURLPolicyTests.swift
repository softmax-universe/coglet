import XCTest
@testable import SoftmaxCore

final class DisplayURLPolicyTests: XCTestCase {
    private var root: URL!
    private var policy: DisplayURLPolicy!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("surfaces-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        policy = DisplayURLPolicy(allowedFolders: [root])
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: root) }

    private func rejection(_ raw: String) -> DisplayURLRejection? {
        if case .failure(let failure) = policy.validate(raw) { return failure }
        return nil
    }

    func testHTTPSAllowed() {
        XCTAssertNil(rejection("https://example.com/a.png"))
        XCTAssertNil(rejection("HTTPS://example.com:8443/x?y=1#z"))
    }

    func testHTTPOnlyForLoopback() {
        for ok in ["http://localhost:3000/", "http://127.0.0.1/", "http://127.1.2.3:80/", "http://[::1]:8080/", "http://app.localhost/"] {
            XCTAssertNil(rejection(ok), ok)
        }
        for bad in ["http://example.com/", "http://127.0.0.1.evil.com/", "http://10.0.0.1/", "http://localhost.evil.com/"] {
            XCTAssertEqual(rejection(bad), .insecureHTTP, bad)
        }
    }

    func testCredentialsRejected() {
        XCTAssertEqual(rejection("https://user:pw@example.com/"), .hasCredentials)
        XCTAssertEqual(rejection("https://user@example.com/"), .hasCredentials)
        XCTAssertEqual(rejection("http://admin:x@localhost/"), .hasCredentials)
    }

    func testOverlongURLRejected() {
        let long = "https://example.com/" + String(repeating: "a", count: DisplayURLPolicy.maxURLBytes)
        XCTAssertEqual(rejection(long), .tooLong)
        let atLimit = "https://example.com/" + String(repeating: "a", count: DisplayURLPolicy.maxURLBytes - 20)
        XCTAssertNil(rejection(atLimit))
    }

    func testDangerousAndCustomSchemesRejected() {
        for raw in ["javascript:alert(1)", "data:text/html,x", "blob:https://example.com/x", "ftp://example.com/",
                    "about:blank", "softmax-console://app/", "vbscript:x", "/just/a/path", "example.com"] {
            XCTAssertNotNil(rejection(raw), raw)
        }
    }

    func testHTTPSWithoutHostRejected() {
        XCTAssertNotNil(rejection("https:///path"))
    }

    func testFileInsideAllowedFolder() throws {
        let file = root.appendingPathComponent("pic.png")
        try Data().write(to: file)
        XCTAssertNil(rejection(file.absoluteString))
        let nested = root.appendingPathComponent("a/b", isDirectory: true)
        try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: true)
        XCTAssertNil(rejection(nested.appendingPathComponent("x.mov").absoluteString))
    }

    func testFileOutsideAllowedFolderRejected() {
        XCTAssertEqual(rejection("file:///etc/passwd"), .fileOutsideAllowedFolders)
        XCTAssertEqual(rejection("file://" + root.path + "/../escape.png"), .fileOutsideAllowedFolders)
        // A sibling that merely shares the folder's name prefix is not inside it.
        XCTAssertEqual(rejection("file://" + root.path + "-evil/x.png"), .fileOutsideAllowedFolders)
    }

    func testSymlinkEscapeRejected() throws {
        let link = root.appendingPathComponent("escape")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: URL(fileURLWithPath: "/etc"))
        XCTAssertEqual(rejection(link.appendingPathComponent("hosts").absoluteString), .fileOutsideAllowedFolders)
    }

    func testRemoteFileHostRejected() {
        XCTAssertEqual(rejection("file://evil.example/" + root.path + "/x.png"), .malformedFileURL)
    }

    func testUserChosenFolderExtendsPolicy() throws {
        let other = FileManager.default.temporaryDirectory.appendingPathComponent("chosen-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: other, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: other) }
        let file = other.appendingPathComponent("a.png")
        XCTAssertNotNil(rejection(file.absoluteString))
        policy = policy.allowing(userChosen: other)
        XCTAssertNil(rejection(file.absoluteString))
    }

    func testDefaultFolderIsApplicationSupportSoftmaxSurfaces() {
        let home = URL(fileURLWithPath: "/Users/test", isDirectory: true)
        XCTAssertEqual(DisplayURLPolicy.defaultSurfacesFolder(home: home).path,
                       "/Users/test/Library/Application Support/Softmax/surfaces")
    }

    func testNavigationDecisionMatchesPolicy() {
        XCTAssertTrue(policy.allowsNavigation(to: URL(string: "https://example.com/")))
        XCTAssertFalse(policy.allowsNavigation(to: URL(string: "javascript:alert(1)")))
        XCTAssertFalse(policy.allowsNavigation(to: URL(string: "http://example.com/")))
        XCTAssertFalse(policy.allowsNavigation(to: nil))
    }
}

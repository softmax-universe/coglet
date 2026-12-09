import XCTest
@testable import MCPHostCore

final class MCPStartupDiagnosticsTests: XCTestCase {
    func testFailureRetainsLastEnteredStageAndElapsedTime() {
        var trace = MCPStartupDiagnostics(nowNS: 1_000_000)
        trace.enter(.deploymentAuthorization)
        XCTAssertEqual(trace.record(.failed, nowNS: 6_001_000_000),
            "mcp-startup stage=deployment-authorization event=failed elapsed_ms=6000")
        trace.enter(.nodeCredential)
        XCTAssertEqual(trace.stage, .nodeCredential)
        XCTAssertEqual(trace.record(.failed, nowNS: 6_002_000_000),
            "mcp-startup stage=node-credential event=failed elapsed_ms=6001")
    }

    func testOnlyCredentialRefusalIncludesNumericSecurityStatus() {
        let trace = MCPStartupDiagnostics(stage: .nodeCredential, nowNS: 0)
        XCTAssertEqual(trace.record(.keychainRefused, status: -25308, nowNS: 1_000_000),
            "mcp-startup stage=node-credential event=keychain-refused elapsed_ms=1 osstatus=-25308")
        XCTAssertFalse(trace.record(.failed, status: -25308, nowNS: 0).contains("osstatus"))
        XCTAssertFalse(MCPStartupDiagnostics(stage: .review).record(.keychainRefused, status: -25308).contains("osstatus"))
    }

    func testAllDiagnosticRecordsHaveClosedBoundedVocabulary() {
        for stage in MCPStartupDiagnostics.Stage.allCases {
            for event in MCPStartupDiagnostics.Event.allCases {
                let trace = MCPStartupDiagnostics(stage: stage, nowNS: 0)
                let text = trace.record(event, status: Int32.min, nowNS: UInt64.max)
                XCTAssertLessThan(text.utf8.count, 160)
                XCTAssertNotNil(text.range(of: #"^mcp-startup stage=[a-z-]+ event=[a-z-]+ elapsed_ms=[0-9]+( osstatus=-?[0-9]+)?$"#,
                                           options: .regularExpression))
            }
        }
    }

    func testCredentialRefusalRetainsOriginalStartupOrigin() {
        var trace = MCPStartupDiagnostics(nowNS: 1_000_000)
        trace.enter(.deploymentAuthorization)
        trace.enter(.nodeCredential)
        // Credential loading receives this trace, not a fresh post-read clock.
        let credentialTrace = trace
        XCTAssertEqual(credentialTrace.record(.keychainRefused, status: -25308, nowNS: 6_002_000_000),
            "mcp-startup stage=node-credential event=keychain-refused elapsed_ms=6001 osstatus=-25308")
    }

    func testClockRollbackSaturatesInsteadOfUnderflowing() {
        let trace = MCPStartupDiagnostics(nowNS: UInt64.max)
        XCTAssertEqual(trace.record(.failed, nowNS: 0), "mcp-startup stage=review event=failed elapsed_ms=0")
    }
}

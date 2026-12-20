import XCTest
import MCPHostPlatform

/// XCTest's launcher, like Softmax.app, can give its child legacy registered
/// Mach rights. Mirror the dedicated helper's one-time startup preparation;
/// NEVER clear those rights implicitly around each spawn or after a test fault.
class MCPHostTestCase: XCTestCase {
    private static let startupResult = mcp_host_drop_registered_ports()
    override class func setUp() {
        super.setUp()
        XCTAssertEqual(startupResult, 0, "test helper host isolation startup failed")
    }
}

import Foundation
import Security
import XCTest
@testable import SoftmaxCore

@MainActor
final class HubKeychainTests: XCTestCase {
    func testSecurityBackendSelectsDeviceLocalDataProtectionKeychain() {
        let query = SecurityHubKeychain().query("test.hub.policy")
        // Accessibility classes apply to the Data Protection implementation,
        // not macOS's default legacy file-based Keychain shim (Apple TN3137).
        XCTAssertEqual(query[kSecUseDataProtectionKeychain as String] as? Bool, true)
        XCTAssertEqual(query[kSecAttrSynchronizable as String] as? Bool, false)
        XCTAssertEqual(query[kSecAttrService as String] as? String, "test.hub.policy")
        XCTAssertEqual(query[kSecAttrAccount as String] as? String, "iroh-device")
        XCTAssertEqual(HubKeyAccessibility.afterFirstUnlockThisDeviceOnly.secAttr,
                       kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly)
        // Let the signed app's default private access group apply.
        XCTAssertNil(query[kSecAttrAccessGroup as String])
    }
    func testMissingEntitlementIsToldApartFromOtherKeychainFailures() {
        guard case .missingEntitlement = SecurityHubKeychain.failure(errSecMissingEntitlement, during: "read") else {
            return XCTFail("-34018 must not look like a passing storage failure")
        }
        guard case .storage = SecurityHubKeychain.failure(errSecInteractionNotAllowed, during: "read") else {
            return XCTFail("other statuses stay retryable")
        }
    }
    func testDeviceOnlyKeychainPolicyAndSignOutWithMemoryBackend() throws {
        let backend = MemoryKeychain()
        let suite = "HubKeychainTests." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = KeychainHubStore(service: suite, defaults: defaults, keychain: backend)
        let account = HubAccount(store: store, generate: { Data(repeating: 42, count: 32) })
        let key = try account.identity()
        XCTAssertEqual(backend.policy, .afterFirstUnlockThisDeviceOnly)
        XCTAssertEqual(try HubAccount(store: store).identity(), key)
        let pairing = try HubPairing.parse(#"{"name":"Hub","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":[],"invite":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#)
        try store.saveHub(pairing)
        XCTAssertNil(try store.loadHub()?.invite)
        XCTAssertFalse(defaults.data(forKey: suite + ".configuration").map { String(decoding: $0, as: UTF8.self).contains(String(repeating: "b", count: 64)) } ?? true)
        try account.signOut()
        XCTAssertNil(try store.loadKey())
        XCTAssertNil(try store.loadHub())
    }
    func testKeychainFailureDoesNotGenerateOrOverwrite() throws {
        let backend = MemoryKeychain(); backend.fail = true
        let store = KeychainHubStore(service: UUID().uuidString, keychain: backend)
        let account = HubAccount(store: store, generate: { XCTFail("must not rotate"); return Data() })
        XCTAssertThrowsError(try account.identity())
        XCTAssertEqual(backend.adds, 0)
    }
}

@MainActor
private final class MemoryKeychain: HubKeychain {
    var value: Data?
    var policy: HubKeyAccessibility?
    var fail = false
    var adds = 0
    func read(service: String) throws -> Data? { if fail { throw HubError.storage }; return value }
    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws {
        if fail || value != nil { throw HubError.storage }
        adds += 1; value = data; policy = accessibility
    }
    func delete(service: String) throws { if fail { throw HubError.storage }; value = nil }
}

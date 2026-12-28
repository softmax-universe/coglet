import XCTest
@testable import SoftmaxCore

@MainActor final class ScreenSharingTests: XCTestCase {
    private final class FakeOpener: ScreenSharingOpening {
        private(set) var opened: [URL] = []
        var succeeds = true
        func open(_ url: URL) async -> Bool { opened.append(url); return succeeds }
    }

    private static let minis = [
        RemoteComputer(id: "m1", name: "Mac Mini 1", aliases: ["office mini"], host: "mac-mini-1.tail1234.ts.net"),
        RemoteComputer(id: "m2", name: "Mac Mini 2", host: "mac-mini-2.local"),
        RemoteComputer(id: "mb", name: "MacBook Pro", aliases: ["laptop"], host: "10.0.0.7")
    ]

    private func make(_ computers: [RemoteComputer] = ScreenSharingTests.minis, enabled: Bool = true) throws
        -> (VoiceCommandRouter, FakeOpener, PluginRegistry, () -> Void) {
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let store = RemoteComputerStore(defaults: defaults)
        store.save(computers)
        let registry = PluginRegistry(defaults: defaults)
        let opener = FakeOpener()
        let router = VoiceCommandRouter(registry: registry)
        router.register(ScreenSharingCore(opener: opener, store: store))
        if !enabled { registry.setEnabled(false, id: ScreenSharingCore.pluginID) }
        return (router, opener, registry, { defaults.removePersistentDomain(forName: suite) })
    }

    // MARK: host validation

    func testHostValidationRejectsSchemesCredentialsPathsAndSpaces() {
        for bad in ["vnc://x", "user:pw@x", "user@x", "host/path", "host?x=1", "host#frag", "my host", "", "  ",
                    "host:5900", "-bad.local", "bad-.local", "a..b", "under_score.local", "999.1.1.1", "1.2.3",
                    "http://x", "x.local/", String(repeating: "a", count: 254), "::g", "1:2:3", "[::1]"] {
            XCTAssertNil(RemoteComputerHost.validated(bad), bad)
            XCTAssertNil(RemoteComputerHost.vncURL(bad), bad)
        }
    }

    func testHostValidationAcceptsNamesAndAddresses() {
        for good in ["mac-mini-1", "mac-mini-1.local", "mac-mini-1.tail1234.ts.net", "10.0.0.7", "192.168.1.20",
                     "::1", "fe80::1", "fd7a:115c:a1e0::1", "2001:db8:0:0:0:0:0:1", "host.example.com."] {
            XCTAssertNotNil(RemoteComputerHost.validated(good), good)
        }
        XCTAssertEqual(RemoteComputerHost.validated("  mac-mini-1.local "), "mac-mini-1.local")
        XCTAssertEqual(RemoteComputerHost.vncURL("mac-mini-1.local")?.absoluteString, "vnc://mac-mini-1.local")
        XCTAssertEqual(RemoteComputerHost.vncURL("fd7a::1")?.absoluteString, "vnc://[fd7a::1]")
        XCTAssertNotNil(RemoteComputerHost.validated(String(repeating: "a", count: 63) + "." + String(repeating: "b", count: 63)))
    }

    func testStoreDropsInvalidHostsOnSaveAndLoad() throws {
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let store = RemoteComputerStore(defaults: defaults)
        store.save([RemoteComputer(id: "a", name: "Good", host: "good.local"),
                    RemoteComputer(id: "b", name: "Evil", host: "user:pw@evil.local"),
                    RemoteComputer(id: "c", name: "  ", host: "noname.local")])
        XCTAssertEqual(store.load().map(\.id), ["a"])
        let tampered = try JSONEncoder().encode([RemoteComputer(id: "x", name: "Tampered", host: "vnc://evil")])
        defaults.set(tampered, forKey: RemoteComputerStore.defaultsKey)
        XCTAssertTrue(store.load().isEmpty)
    }

    // MARK: default seed

    func testFreshStoreSeedsMacMiniOneAndConnectOpensExactlyItsVncURL() async throws {
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let store = RemoteComputerStore(defaults: defaults)
        XCTAssertNil(defaults.object(forKey: RemoteComputerStore.defaultsKey))
        let loaded = store.load()
        XCTAssertEqual(loaded.map(\.name), ["Mac Mini One"])
        XCTAssertEqual(loaded.first?.aliases, ["mac mini 1", "mini one", "daveey mini 1"])
        XCTAssertEqual(loaded.first?.host, "daveey-mini-1")
        let registry = PluginRegistry(defaults: defaults)
        let opener = FakeOpener()
        let router = VoiceCommandRouter(registry: registry)
        router.register(ScreenSharingCore(opener: opener, store: RemoteComputerStore(defaults: defaults)))
        let handled = await router.handle("connect to Mac Mini One")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "Connecting to Mac Mini One", succeeded: true))
        XCTAssertEqual(opener.opened.map(\.absoluteString), ["vnc://daveey-mini-1"])
        for alias in ["connect to mac mini 1", "connect to mini one", "remote into daveey mini 1"] {
            let viaAlias = await router.handle(alias)
            XCTAssertEqual(viaAlias?.result.succeeded, true, alias)
        }
        XCTAssertEqual(Set(opener.opened.map(\.absoluteString)), ["vnc://daveey-mini-1"])
    }

    func testDeletedSeedStaysDeletedAfterReload() throws {
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let store = RemoteComputerStore(defaults: defaults)
        XCTAssertEqual(store.load().count, 1)
        store.save([])
        XCTAssertTrue(store.load().isEmpty)
        XCTAssertTrue(RemoteComputerStore(defaults: defaults).load().isEmpty, "a reload must not re-seed")
    }

    func testSeedIsNotAddedToAnExistingList() throws {
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let store = RemoteComputerStore(defaults: defaults)
        store.save([RemoteComputer(id: "a", name: "Studio", host: "studio.local")])
        XCTAssertEqual(store.load().map(\.id), ["a"])
    }

    // MARK: spoken-name matching

    func testSpokenNumbersMatchDigitsAndHyphens() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        let handled = await router.handle("Connect to Mac Mini One.")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "Connecting to Mac Mini 1", succeeded: true))
        XCTAssertEqual(opener.opened.map(\.absoluteString), ["vnc://mac-mini-1.tail1234.ts.net"])
        let hyphenated = try make([RemoteComputer(id: "h", name: "mac-mini-1", host: "h.local")]); defer { hyphenated.3() }
        _ = await hyphenated.0.handle("connect to mac mini one")
        XCTAssertEqual(hyphenated.1.opened.map(\.absoluteString), ["vnc://h.local"])
    }

    func testVerbsAndFiller() async throws {
        for verb in ScreenSharingCore.verbs.map({ $0.joined(separator: " ") }) {
            XCTAssertEqual(ScreenSharingCore.target(of: verb + " my Editor's computer thanks!"), ["editors"])
        }
        XCTAssertEqual(ScreenSharingCore.target(of: "screen share with"), ["with"])
        XCTAssertEqual(ScreenSharingCore.target(of: "screen share to up app application"), ["up", "app", "application"])
        for text in ["connect to", "screen share please", "connect to my computer now"] { XCTAssertNil(ScreenSharingCore.target(of: text)) }
        for text in ["connect to one two three four five six", "please connect to one two three four five"] {
            XCTAssertNotNil(ScreenSharingCore.target(of: text)); XCTAssertNil(ScreenSharingCore.target(of: text + " seven"))
        }
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        for text in ["screen share mac mini two", "share screen with mac mini two", "open screen sharing to mac mini two",
                     "remote into mac mini two", "please connect to the mac mini two", "connect to mac mini 2 please"] {
            let handled = await router.handle(text)
            XCTAssertEqual(handled?.result.reply, "Connecting to Mac Mini 2", text)
        }
        XCTAssertEqual(Set(opener.opened.map(\.absoluteString)), ["vnc://mac-mini-2.local"])
        XCTAssertEqual(opener.opened.count, 6)
    }

    func testUniqueMacBookAndAlias() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        let book = await router.handle("connect to the MacBook")
        XCTAssertEqual(book?.result.reply, "Connecting to MacBook Pro")
        let laptop = await router.handle("connect to my laptop")
        XCTAssertEqual(laptop?.result.reply, "Connecting to MacBook Pro")
        let office = await router.handle("screen share the office mini")
        XCTAssertEqual(office?.result.reply, "Connecting to Mac Mini 1")
        XCTAssertEqual(opener.opened.map(\.absoluteString),
                       ["vnc://10.0.0.7", "vnc://10.0.0.7", "vnc://mac-mini-1.tail1234.ts.net"])
    }

    func testAmbiguousMinisAsksAndOpensNothing() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        let handled = await router.handle("connect to mac mini")
        XCTAssertEqual(handled?.result,
                       VoiceCommandResult(reply: "I found Mac Mini 1 and Mac Mini 2 \u{2014} which one?", succeeded: false))
        XCTAssertTrue(opener.opened.isEmpty)
    }

    func testWrongNumberDoesNotMatchTheOtherMini() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        let missing = await router.handle("connect to mac mini three")
        XCTAssertNil(missing)
        XCTAssertTrue(opener.opened.isEmpty)
    }

    // MARK: fall through

    func testNonCommandsFallThroughToHub() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        for text in ["what is the weather", "how do I connect to a mac mini one over ssh", "connect to", "screen share", "",
                     "connect to the wifi", "open safari", "remote into", "I want to connect to mac mini one",
                     "connect to mac mini one and then open the terminal and run the build"] {
            let handled = await router.handle(text)
            XCTAssertNil(handled, text)
        }
        XCTAssertTrue(opener.opened.isEmpty)
    }

    func testNoSavedComputersFallsThrough() async throws {
        let (router, opener, _, cleanup) = try make([]); defer { cleanup() }
        let handled = await router.handle("connect to mac mini one")
        XCTAssertNil(handled)
        XCTAssertTrue(opener.opened.isEmpty)
    }

    func testDisabledPluginFallsThrough() async throws {
        let (router, opener, registry, cleanup) = try make(enabled: false); defer { cleanup() }
        let off = await router.handle("connect to mac mini one")
        XCTAssertNil(off)
        XCTAssertTrue(opener.opened.isEmpty)
        registry.setEnabled(true, id: ScreenSharingCore.pluginID)
        let on = await router.handle("connect to mac mini one")
        XCTAssertNotNil(on)
        XCTAssertEqual(opener.opened.count, 1)
    }

    // MARK: perform

    func testPerformOpensExactlyVncHostAndReportsFailure() async throws {
        let (router, opener, _, cleanup) = try make(); defer { cleanup() }
        opener.succeeds = false
        let handled = await router.handle("connect to mac mini two")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "I couldn't connect to Mac Mini 2.", succeeded: false))
        XCTAssertEqual(opener.opened.map(\.absoluteString), ["vnc://mac-mini-2.local"])
    }

    func testPerformRefusesUnknownOrForgedPayload() async throws {
        let (_, opener, _, cleanup) = try make(); defer { cleanup() }
        let suite = "ScreenSharingTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let plugin = ScreenSharingCore(opener: opener, store: RemoteComputerStore(defaults: defaults))
        let forged = await plugin.perform(VoiceCommandMatch(pluginID: ScreenSharingCore.pluginID, payload: "computer\u{1F}evil.example.com"))
        XCTAssertFalse(forged.succeeded)
        XCTAssertTrue(opener.opened.isEmpty)
    }

    func testDescriptorDeclaresVoiceCommandAndAdapterKinds() {
        XCTAssertEqual(ScreenSharingCore.descriptor.kinds, [.voiceCommand, .adapter])
        XCTAssertEqual(ScreenSharingCore.descriptor.source, .builtIn)
    }

    // MARK: discovery

    func testTailscaleStatusParsing() throws {
        let json = """
        {"Self": {"HostName": "me", "DNSName": "me.tail1234.ts.net."},
         "Peer": {
           "k1": {"HostName": "mac-mini-1", "DNSName": "mac-mini-1.tail1234.ts.net."},
           "k2": {"HostName": "evil", "DNSName": "evil.ts.net/../x."},
           "k3": {"HostName": "", "DNSName": "studio.tail1234.ts.net."},
           "k4": {"HostName": "nodns", "DNSName": ""}}}
        """
        let peers = RemoteComputerDiscovery.parseTailscaleStatus(Data(json.utf8))
        XCTAssertEqual(peers.map(\.host), ["mac-mini-1.tail1234.ts.net", "studio.tail1234.ts.net"])
        XCTAssertEqual(peers.map(\.name), ["mac-mini-1", "studio"])
        XCTAssertTrue(RemoteComputerDiscovery.parseTailscaleStatus(Data("nope".utf8)).isEmpty)
    }

    func testBonjourHostDerivation() {
        XCTAssertEqual(RemoteComputerDiscovery.bonjourHost(serviceName: "David’s Mac mini"), "davids-mac-mini.local")
        XCTAssertEqual(RemoteComputerDiscovery.bonjourHost(serviceName: "Jane's Mac mini"), "janes-mac-mini.local")
        XCTAssertEqual(RemoteComputerDiscovery.bonjourHost(serviceName: "Jane’s Mac mini"), "janes-mac-mini.local")
        XCTAssertEqual(RemoteComputerDiscovery.bonjourHost(serviceName: "José’s MacBook Pro"), "joses-macbook-pro.local")
        XCTAssertNil(RemoteComputerDiscovery.bonjourHost(serviceName: ""))
        XCTAssertNil(RemoteComputerDiscovery.bonjourHost(serviceName: "!!!"))
    }
}

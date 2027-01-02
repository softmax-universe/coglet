import XCTest
@testable import SoftmaxCore

@MainActor final class AgentToolsTests: XCTestCase {
    func testOptionalDisplayTitle() throws {
        let limit = AgentToolArguments.maxTitleBytes
        let ascii = String(repeating: "a", count: limit), unicode = String(repeating: "é", count: limit / 2)
        let accepted: [(Any?, String)] = [(nil, "Fallback"), ("", "Fallback"), (" \n", " \n"),
            ("Custom", "Custom"), (ascii, ascii), (unicode, unicode)]
        for (raw, expected) in accepted {
            XCTAssertEqual(try AgentToolArguments.optionalTitle(raw, fallback: "Fallback"), expected)
        }
        for raw: Any in [ascii + "a", unicode + "a", unicode + "é", 1, true, NSNull(), [], [:]] {
            XCTAssertThrowsError(try AgentToolArguments.optionalTitle(raw, fallback: "Fallback")) {
                XCTAssertEqual($0 as? AgentToolArguments.Failure, .invalid)
            }
        }
    }

    private final class FakeWindow: DisplaySurfaceWindow { func close() {} }
    private final class FakeHost: DisplaySurfaceHost {
        private(set) var opened: [(content: DisplayContent, title: String)] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            opened.append((content, title)); return FakeWindow()
        }
    }
    private final class FakeLauncher: AppLaunching {
        var apps: [InstalledApp]
        private(set) var launched: [String] = []
        init(_ apps: [InstalledApp]) { self.apps = apps }
        func installedApps() -> [InstalledApp] { apps }
        func isRunning(bundleID: String) -> Bool { false }
        func activate(bundleID: String) -> Bool { false }
        func launch(_ app: InstalledApp) async -> Bool { launched.append(app.bundleID); return true }
    }
    private final class FakeOpener: ScreenSharingOpening {
        private(set) var opened: [URL] = []
        func open(_ url: URL) async -> Bool { opened.append(url); return true }
    }

    private final class FakeShooter: ScreenShooting {
        func shoot(_ request: ScreenShotRequest) async -> [String: Any] { [:] }
    }

    private final class FakeControl: UIControlling {
        func tree(app: String?) async -> [String: Any] { [:] }
        func query(app: String?, text: String?, role: String?, limit: Int) async -> [String: Any] { [:] }
        func action(element: String, action: String, value: String?) async -> [String: Any] { [:] }
        func step(_ step: UIStep) async -> [String: Any] { [:] }
    }

    private final class FakeClipboard: ClipboardWriting {
        private(set) var written: [String] = []
        func write(_ text: String) -> Bool { written.append(text); return true }
    }

    private struct Rig {
        let tools: AgentToolDispatcher
        let host: FakeHost
        let manager: DisplaySurfaceManager
        let launcher: FakeLauncher
        let opener: FakeOpener
        let music: FakeMusicPlayers
        let volume: FakeVolume
        let clipboard: FakeClipboard
        let registry: PluginRegistry
        let cleanup: () -> Void
    }

    private func make(apps: [InstalledApp] = []) throws -> Rig {
        let suite = "AgentToolsTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let store = RemoteComputerStore(defaults: defaults)
        store.save([RemoteComputer(id: "m1", name: "Mac Mini 1", host: "daveey-mini-1"),
                    RemoteComputer(id: "m2", name: "Studio", host: "studio.local")])
        let host = FakeHost()
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []))
        let launcher = FakeLauncher(apps), opener = FakeOpener(), music = FakeMusicPlayers(), volume = FakeVolume()
        let clipboard = FakeClipboard()
        let registry = PluginRegistry(defaults: defaults)
        for descriptor in [DisplaySurfacesPlugin.descriptor, AppLauncherCore.descriptor, ScreenSharingCore.descriptor,
                           MusicControlCore.descriptor, SystemVolumeCore.descriptor, RemindersCore.descriptor,
                           CalendarCore.descriptor, AppleScriptTools.descriptor,
                           ClipboardCore.descriptor, FileFindCore.descriptor, WindowArrangeCore.descriptor, WebTools.descriptor,
                           ImageGenerationCore.descriptor, MediaGenerationCore.descriptor,
                           ComputerUseCapability.screen.descriptor,
                           ComputerUseCapability.control.descriptor] + AccountService.allCases.map(\.descriptor) {
            registry.register(descriptor)
        }
        let tools = AgentToolDispatcher(surfaces: manager, launcher: { launcher }, opener: { opener }, music: music, spotify: FakeSpotify(),
                                        reminders: RemindersCore(defaults: defaults, isEnabled: { registry.isEnabled(RemindersCore.pluginID) }),
                                        calendar: CalendarCore(reader: FakeCalendar()), volume: volume, batteryDisk: FakeBatteryDisk(),
                                        clipboard: clipboard,
                                        files: FakeFileSearch(), appleScript: FakeAppleScripts(), windows: FakeWindows(),
                                        media: MediaGenerationCore(key: { nil }, send: { _ in (500, Data()) }), web: FixtureWeb(),
                                        screen: FakeShooter(), control: FakeControl(), computers: store, quitter: FakeQuitter(), plugins: registry)
        return Rig(tools: tools, host: host, manager: manager, launcher: launcher, opener: opener, music: music, volume: volume,
                   clipboard: clipboard,
                   registry: registry, cleanup: { defaults.removePersistentDomain(forName: suite) })
    }

    private func names(_ rig: Rig) -> [String] { rig.tools.catalog().compactMap { $0["name"] as? String } }

    // MARK: catalog gating

    /// Name, argument names and required ones, in the offered order.
    func testCatalogKeepsItsToolsOrderAndArguments() throws {
        let rig = try make(); defer { rig.cleanup() }
        for id in [SystemVolumeCore.pluginID, CalendarCore.pluginID, "slack", "github", "gmail", ClipboardCore.pluginID, FileFindCore.pluginID, WindowArrangeCore.pluginID,
                   MediaGenerationCore.pluginID, ComputerUseCapability.screen.pluginID, ComputerUseCapability.control.pluginID] {
            rig.registry.setEnabled(true, id: id)
        }
        rig.registry.setAppQuittingEnabled(true)
        let offered = rig.tools.catalog().map { entry -> String in
            let parameters = entry["parameters"] as? [String: Any]
            let properties = (parameters?["properties"] as? [String: Any])?.keys.sorted() ?? []
            let required = parameters?["required"] as? [String] ?? []
            return "\(entry["name"] as? String ?? "") \(properties.joined(separator: ","));\(required.joined(separator: ","))"
        }
        XCTAssertEqual(offered, [
            "display.show images,info,kind,replace_id,text,title,url;kind", "display.close id;", "display.list ;",
            "display.stage_files urls;urls",
            "display.pin_widget deadline,detail,metrics,progress,title;title",
            "display.update_widget deadline,detail,id,metrics,progress,title;id,title",
            "display.show_3d scene,title;scene", "display.update_3d id,scene;id,scene",
            "display.show_map map,title;map", "display.update_map id,map;id,map",
            "display.show_audio title,transcript,url;url", "display.seek_audio id,seconds,span;id,seconds",
            "display.show_pdf callout,page,search,sidebar,title,url;url", "display.update_pdf callout,id,page,search,sidebar;id",
            "display.annotate_screen marks,targetFrame,ttl;marks", "display.clear_annotations ;",
            "display.show_code language,line,text,title;text", "display.show_diff layout,review,text,title;text",
            "display.append_log id,text,title;text", "display.diff_decisions id;id",
            "display.draw commands,id,title;commands", "display.read_whiteboard id;id",
            "display.open_live_stream source_id;source_id", "display.kinds ;",
            "display.present kind,text,title,url;kind", "display.update_presentation id,kind,text,title,url;id,kind",
            "display.edit_image recipe,title,url;url", "display.annotate_image id,recipe;id,recipe",
            "display.show_ui html,state,title;html", "display.update_ui id,patch,state;id,state",
            "apps.launch name;name", "screen_share.connect computer;computer",
            "music.now_playing player;", "music.control action,player,volume;action", "music.play kind,query;query,kind",
            "system.volume level,muted;", "system.battery_disk ;", "apps.quit name;name",
            "reminders.set at,in_seconds,text;text", "reminders.list ;", "reminders.cancel id;id",
            "calendar.events from,to;",
            "media.generate_image aspect_ratio,prompt,size;prompt", "media.edit_image aspect_ratio,path,prompt,size;prompt,path",
            "slack.search hours,query;query", "github.notifications ;", "gmail.search query;query",
            "clipboard.write text;text", "files.find query;query", "window.arrange placement;placement",
            "media.generate_video aspect_ratio,duration_seconds,image_url,prompt;prompt",
            "media.generate_audio kind,prompt,voice;kind,prompt",
            "web.search limit,query;query", "web.search_images limit,query;query",
            "web.search_videos limit,query;query", "web.fetch url;url",
            "screen.capture annotate_elements,max_edge_px,scope,window_id;",
            "macos.ax_tree app;", "macos.ax_query app,limit,role,text;", "macos.ax_action action,element,value;element,action",
            "macos.step action,delta_x,delta_y,display_id,element,key,text,to_element,to_x,to_y,x,y;action"
        ])
        XCTAssertEqual(names(rig), AgentToolName.all.filter { !AppleScriptTools.toolNames.contains($0) })
    }

    func testCatalogOmitsToolsOfDisabledPlugins() throws {
        let rig = try make(); defer { rig.cleanup() }
        let optional = [SystemVolumeCore.pluginID, CalendarCore.pluginID, "slack", "github", "gmail", AppleScriptTools.pluginID,
                        ClipboardCore.pluginID, FileFindCore.pluginID, WindowArrangeCore.pluginID, MediaGenerationCore.pluginID, WebTools.pluginID,
                        ComputerUseCapability.screen.pluginID, ComputerUseCapability.control.pluginID]
        XCTAssertEqual(Set(names(rig)), Set(AgentToolName.all).subtracting(["system.volume", "system.battery_disk", "apps.quit", "calendar.events", "slack.search", "github.notifications", "gmail.search", "clipboard.write", "files.find", "window.arrange", "screen.capture"] + UIControlCore.toolNames + AppleScriptTools.toolNames + MediaGenerationCore.toolNames),
                       "volume, calendar, accounts, AppleScript, the clipboard, file search, windows and media are off until the person turns them on")
        for id in optional { rig.registry.setEnabled(true, id: id) }
        rig.registry.setAppQuittingEnabled(true)
        XCTAssertEqual(Set(names(rig)), Set(AgentToolName.all))
        for id in optional { rig.registry.setEnabled(false, id: id) }
        rig.registry.setEnabled(false, id: ImageGenerationCore.pluginID)
        rig.registry.setEnabled(false, id: DisplaySurfaceManager.pluginID)
        XCTAssertEqual(Set(names(rig)), ["apps.launch", "screen_share.connect", "music.now_playing", "music.control", "music.play",
                                         "reminders.set", "reminders.list", "reminders.cancel"])
        rig.registry.setEnabled(false, id: RemindersCore.pluginID)
        rig.registry.setEnabled(false, id: AppLauncherCore.pluginID)
        XCTAssertEqual(names(rig), ["screen_share.connect", "music.now_playing", "music.control", "music.play"])
        rig.registry.setEnabled(false, id: MusicControlCore.pluginID)
        XCTAssertEqual(names(rig), ["screen_share.connect"])
        rig.registry.setEnabled(false, id: ScreenSharingCore.pluginID)
        XCTAssertTrue(names(rig).isEmpty)
    }

    func testBatteryAndDiskFollowTheSystemSwitch() async throws {
        let rig = try make(); defer { rig.cleanup() }
        XCTAssertFalse(names(rig).contains("system.battery_disk"))
        let off = await rig.tools.perform("system.battery_disk", [:])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        XCTAssertNil(off["disk_free_bytes"])
        rig.registry.setEnabled(true, id: SystemVolumeCore.pluginID)
        let on = await rig.tools.perform("system.battery_disk", [:])
        XCTAssertEqual(on["battery_percent"] as? Int, 57)
        let denied = await rig.tools.perform("system.battery_disk", ["path": "/"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        rig.registry.setEnabled(false, id: SystemVolumeCore.pluginID)
        XCTAssertFalse(names(rig).contains("system.battery_disk"))
    }

    func testQuitRequiresSeparateConsentAndSystemEnablement() async throws {
        let rig = try make(); defer { rig.cleanup() }
        XCTAssertFalse(SystemVolumeCore.descriptor.enabledByDefault)
        XCTAssertFalse(names(rig).contains("apps.quit"))
        let off = await rig.tools.perform("apps.quit", ["name": "Editor"])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        rig.registry.setEnabled(true, id: SystemVolumeCore.pluginID)
        XCTAssertTrue(names(rig).contains("system.volume"))
        XCTAssertFalse(names(rig).contains("apps.quit"))
        let volumeOnly = await rig.tools.perform("apps.quit", ["name": "Editor"])
        XCTAssertEqual(volumeOnly["error"] as? String, "Unavailable")
        rig.registry.setAppQuittingEnabled(true)
        XCTAssertTrue(names(rig).contains("apps.quit"))
        let on = await rig.tools.perform("apps.quit", ["name": "Editor"])
        XCTAssertEqual(on["error"] as? String, "NotRunning")
        rig.registry.setAppQuittingEnabled(false)
        XCTAssertFalse(names(rig).contains("apps.quit"))
        let revoked = await rig.tools.perform("apps.quit", ["name": "Editor"])
        XCTAssertEqual(revoked["error"] as? String, "Unavailable")
        XCTAssertTrue(names(rig).contains("system.volume"))
        rig.registry.setAppQuittingEnabled(true)
        rig.registry.setEnabled(false, id: SystemVolumeCore.pluginID)
        XCTAssertFalse(names(rig).contains("apps.quit"))
        let systemOff = await rig.tools.perform("apps.quit", ["name": "Editor"])
        XCTAssertEqual(systemOff["error"] as? String, "Unavailable")
    }

    func testImageToolsRespectPluginSwitchAndStayHostOnly() async throws {
        let rig = try make(); defer { rig.cleanup() }
        XCTAssertTrue(Set(ImageGenerationCore.toolNames).isSubset(of: Set(names(rig))))
        for name in ImageGenerationCore.toolNames {
            let direct = await rig.tools.perform(name, ["prompt": "original landscape"])
            XCTAssertEqual(direct["error"] as? String, "Unavailable")
        }
        rig.registry.setEnabled(false, id: ImageGenerationCore.pluginID)
        for name in ImageGenerationCore.toolNames {
            XCTAssertFalse(names(rig).contains(name))
            let off = await rig.tools.perform(name, [:])
            XCTAssertEqual(off["error"] as? String, "Unavailable")
        }
    }

    func testCatalogSchemasAreClosedObjects() throws {
        let rig = try make(); defer { rig.cleanup() }
        for service in AccountService.allCases { rig.registry.setEnabled(true, id: service.pluginID) }
        for entry in rig.tools.catalog() {
            let parameters = try XCTUnwrap(entry["parameters"] as? [String: Any])
            XCTAssertEqual(parameters["type"] as? String, "object")
            XCTAssertEqual(parameters["additionalProperties"] as? Bool, false)
            XCTAssertLessThanOrEqual(try JSONSerialization.data(withJSONObject: entry).count, 8192)
        }
    }

    func testDisabledPluginToolCallIsUnavailable() async throws {
        let rig = try make(); defer { rig.cleanup() }
        rig.registry.setEnabled(false, id: DisplaySurfaceManager.pluginID)
        let result = await rig.tools.perform("display.show", ["kind": "web", "url": "https://example.com"])
        XCTAssertEqual(result["error"] as? String, "Unavailable")
        XCTAssertTrue(rig.host.opened.isEmpty)
    }

    func testAppleScriptOffMeansNotOfferedAndUnavailable() async throws {
        let rig = try make(); defer { rig.cleanup() }
        for name in AppleScriptTools.toolNames {
            XCTAssertFalse(names(rig).contains(name))
            let off = await rig.tools.perform(name, [:])
            XCTAssertEqual(off["error"] as? String, "Unavailable")
        }
        rig.registry.setEnabled(true, id: AppleScriptTools.pluginID)
        XCTAssertTrue(Set(AppleScriptTools.toolNames).isSubset(of: Set(names(rig))))
        let on = await rig.tools.perform("applescript.search_notes", ["query": "hello"])
        XCTAssertEqual(on["untrusted_text"] as? String, "a note")
        let bad = await rig.tools.perform("applescript.search_notes", ["query": String(repeating: "x", count: 257)])
        XCTAssertEqual(bad["error"] as? String, "Denied")
        rig.registry.setEnabled(false, id: AppleScriptTools.pluginID)
        let off = await rig.tools.perform("applescript.create_note", ["title": "x", "body": "y"])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
    }

    // MARK: clipboard.write

    func testClipboardIsWrittenOnlyWhileOnAndOnlyByABoundedClosedCall() async throws {
        let rig = try make(); defer { rig.cleanup() }
        XCTAssertFalse(names(rig).contains("clipboard.write"))
        let off = await rig.tools.perform("clipboard.write", ["text": "1 Infinite Loop"])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        rig.registry.setEnabled(true, id: ClipboardCore.pluginID)
        XCTAssertTrue(names(rig).contains("clipboard.write"))
        let bad: [[String: Any]] = [
            [:], ["text": ""], ["text": " \n"], ["text": 5], ["text": true], ["text": "a", "type": "html"],
            ["text": String(repeating: "a", count: 8193)], ["text": String(repeating: "\u{754C}", count: 2731)]
        ]
        for args in bad {
            let result = await rig.tools.perform("clipboard.write", args)
            XCTAssertEqual(result["error"] as? String, "Denied")
        }
        XCTAssertTrue(rig.clipboard.written.isEmpty)
        let longest = String(repeating: "a", count: 8192), spaced = "  two\nlines\n"
        for text in [longest, spaced] {
            let result = await rig.tools.perform("clipboard.write", ["text": text])
            XCTAssertEqual(result.keys.sorted(), ["copied"], "the answer never repeats the text")
            XCTAssertEqual(result["copied"] as? Bool, true)
        }
        XCTAssertEqual(rig.clipboard.written, [longest, spaced])
    }

    // MARK: display.show

    func testShowDeniesUnsafeURLsWithoutOpeningAWindow() async throws {
        let rig = try make(); defer { rig.cleanup() }
        for url in ["javascript:alert(1)", "file:///etc/passwd", "https://user:pw@example.com/",
                    "data:text/html,hi", "http://example.com/", "vnc://x", ""] {
            let result = await rig.tools.perform("display.show", ["kind": "web", "url": url])
            XCTAssertEqual(result["error"] as? String, "Denied", url)
        }
        XCTAssertTrue(rig.host.opened.isEmpty)
    }

    func testShowRejectsMalformedArguments() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let bad: [[String: Any]] = [
            [:], ["url": "https://example.com"], ["kind": "web"], ["kind": "audio", "url": "https://example.com"],
            ["kind": "web", "url": "https://example.com", "extra": 1], ["kind": "web", "url": 5],
            ["kind": "web", "url": "https://example.com", "title": String(repeating: "t", count: 201)],
            ["kind": "web", "url": "https://example.com/" + String(repeating: "a", count: 8192)]
        ]
        for args in bad {
            let result = await rig.tools.perform("display.show", args)
            XCTAssertEqual(result["error"] as? String, "Denied", "\(args)")
        }
        XCTAssertTrue(rig.host.opened.isEmpty)
    }

    func testShowOpensOnceMarksTitleAndListsAndCloses() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let shown = await rig.tools.perform("display.show",
            ["kind": "movie", "url": "https://example.com/trailer.mp4", "title": "Dune"])
        XCTAssertEqual(rig.host.opened.count, 1)
        XCTAssertEqual(rig.host.opened.first?.title, "Shown by Babybear \u{2014} Dune")
        XCTAssertEqual(shown["kind"] as? String, "movie")
        XCTAssertEqual(shown["url"] as? String, "https://example.com/trailer.mp4")
        let id = try XCTUnwrap(shown["id"] as? String)
        let list = await rig.tools.perform("display.list", [:])
        let rows = try XCTUnwrap(list["surfaces"] as? [[String: Any]])
        XCTAssertEqual(rows.map { $0["id"] as? String }, [id])
        let closed = await rig.tools.perform("display.close", ["id": id])
        XCTAssertEqual(closed["closed"] as? Int, 1)
        XCTAssertTrue(rig.manager.list().isEmpty)
    }

    func testAgentSurfacesCountTowardCapAndCloseAllLeavesUserWindows() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let userWindow = try rig.manager.open(.web(URL(string: "https://user.example/")!))
        for n in 0..<9 {
            _ = await rig.tools.perform("display.show", ["kind": "web", "url": "https://example.com/\(n)"])
        }
        XCTAssertEqual(rig.manager.list().count, DisplaySurfaceManager.maxSurfaces)
        let userStillOpen = rig.manager.list().contains { $0.id == userWindow }
        XCTAssertFalse(userStillOpen, "the oldest surface is evicted first, whoever opened it")
        let user2 = try rig.manager.open(.web(URL(string: "https://user2.example/")!))
        _ = await rig.tools.perform("display.close", [:])
        XCTAssertEqual(rig.manager.list().map(\.id), [user2], "close-all only closes agent-opened surfaces")
    }

    func testCloseByIdRefusesUserOrUnknownSurfaces() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let user = try rig.manager.open(.web(URL(string: "https://user.example/")!))
        for id in [user.uuidString, "nope", UUID().uuidString] {
            let result = await rig.tools.perform("display.close", ["id": id])
            XCTAssertEqual(result["error"] as? String, "Denied")
        }
        XCTAssertEqual(rig.manager.list().count, 1)
    }

    func testReplaceIdClosesOldOnlyAfterNewURLValidates() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let first = await rig.tools.perform("display.show", ["kind": "web", "url": "https://example.com/a"])
        let id = try XCTUnwrap(first["id"] as? String)
        let denied = await rig.tools.perform("display.show",
            ["kind": "web", "url": "javascript:1", "replace_id": id])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertEqual(rig.manager.list().count, 1)
        let second = await rig.tools.perform("display.show",
            ["kind": "web", "url": "https://example.com/b", "replace_id": id])
        XCTAssertNotNil(second["id"])
        XCTAssertEqual(rig.manager.list().count, 1)
        XCTAssertNotEqual(rig.manager.list().first?.id.uuidString, id)
    }

    // MARK: apps.launch

    func testLaunchResolvesInstalledAppAndRefusesAmbiguous() async throws {
        let rig = try make(apps: [
            InstalledApp(name: "Safari", bundleID: "com.apple.Safari", path: "/Applications/Safari.app"),
            InstalledApp(name: "Safari Beta", bundleID: "com.apple.SafariBeta", path: "/Applications/Safari Beta.app"),
            InstalledApp(name: "Notes", bundleID: "com.apple.Notes", path: "/Applications/Notes.app"),
            InstalledApp(name: "Note Taker", bundleID: "com.example.NoteTaker", path: "/Applications/Note Taker.app")
        ])
        defer { rig.cleanup() }
        let ambiguous = await rig.tools.perform("apps.launch", ["name": "note"])
        XCTAssertEqual(ambiguous["error"] as? String, "Ambiguous")
        XCTAssertLessThanOrEqual((ambiguous["candidates"] as? [String])?.count ?? 99, 5)
        XCTAssertTrue(rig.launcher.launched.isEmpty, "ambiguous never launches")
        let unknown = await rig.tools.perform("apps.launch", ["name": "definitely not installed"])
        XCTAssertEqual(unknown["error"] as? String, "NotFound")
        let ok = await rig.tools.perform("apps.launch", ["name": "Notes"])
        XCTAssertEqual(ok["launched"] as? String, "Notes")
        XCTAssertEqual(rig.launcher.launched, ["com.apple.Notes"])
        let denied = await rig.tools.perform("apps.launch", ["name": "Notes", "path": "/bin/sh"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertEqual(rig.launcher.launched.count, 1)
    }

    // MARK: screen_share.connect

    func testConnectOpensSavedComputerVncURLOnly() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let ok = await rig.tools.perform("screen_share.connect", ["computer": "Mac Mini One"])
        XCTAssertEqual(ok["connected_to"] as? String, "Mac Mini 1")
        XCTAssertEqual(rig.opener.opened.map(\.absoluteString), ["vnc://daveey-mini-1"])
        let unknown = await rig.tools.perform("screen_share.connect", ["computer": "evil.example.com"])
        XCTAssertEqual(unknown["error"] as? String, "Unknown")
        XCTAssertEqual((unknown["known"] as? [String])?.sorted(), ["Mac Mini 1", "Studio"])
        let denied = await rig.tools.perform("screen_share.connect", ["computer": "Studio", "host": "x"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertEqual(rig.opener.opened.count, 1)
    }

    func testCalendarIsUnavailableWhileOff() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let off = await rig.tools.perform("calendar.events", [:])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        rig.registry.setEnabled(true, id: CalendarCore.pluginID)
        let on = await rig.tools.perform("calendar.events", [:])
        XCTAssertNotNil(on["events"])
        let denied = await rig.tools.perform("calendar.events", ["calendar": "Work"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
    }

    func testTheAppNeverReadsAnAccountItself() async throws {
        let rig = try make(); defer { rig.cleanup() }
        for service in AccountService.allCases {
            rig.registry.setEnabled(true, id: service.pluginID)
            let result = await rig.tools.perform(service.tool, ["query": "x"])
            XCTAssertEqual(result["error"] as? String, "Unavailable")
        }
    }

    // MARK: music

    func testMusicToolsReachThePlayerOnlyWhileEnabledAndWellFormed() async throws {
        let rig = try make(); defer { rig.cleanup() }
        rig.music.open = [.spotify: .playing]
        let playing = await rig.tools.perform("music.now_playing", [:])
        XCTAssertEqual(playing["untrusted_title"] as? String, "Song on Spotify")
        let denied = await rig.tools.perform("music.control", ["action": "play", "uri": "spotify:track:1"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        rig.registry.setEnabled(false, id: MusicControlCore.pluginID)
        let off = await rig.tools.perform("music.control", ["action": "pause"])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        XCTAssertEqual(rig.music.ran, ["now_playing on spotify"])
    }

    // MARK: system volume

    func testVolumeToolIsOffUntilThePersonTurnsItOn() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let off = await rig.tools.perform("system.volume", ["muted": true])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
        XCTAssertFalse(names(rig).contains("system.volume"))
        XCTAssertTrue(rig.volume.changes.isEmpty)
        rig.registry.setEnabled(true, id: SystemVolumeCore.pluginID)
        let on = await rig.tools.perform("system.volume", ["muted": true])
        XCTAssertEqual(on["muted"] as? Bool, true)
        let denied = await rig.tools.perform("system.volume", ["level": 200])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertEqual(rig.volume.changes, [VolumeChange(muted: true)])
    }

    func testReminderToolsWorkOnlyWhileEnabled() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let set = await rig.tools.perform("reminders.set", ["text": "Tea", "in_seconds": 60])
        XCTAssertEqual(set["text"] as? String, "Tea")
        let denied = await rig.tools.perform("reminders.set", ["text": "Tea"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        rig.registry.setEnabled(false, id: RemindersCore.pluginID)
        let off = await rig.tools.perform("reminders.list", [:])
        XCTAssertEqual(off["error"] as? String, "Unavailable")
    }

    // MARK: ownership

    func testEveryToolOfASwitchedOffPluginIsUnavailableAndNotOffered() async throws {
        let rig = try make(); defer { rig.cleanup() }
        for descriptor in rig.registry.descriptors { rig.registry.setEnabled(false, id: descriptor.id) }
        XCTAssertTrue(names(rig).isEmpty)
        for name in AgentToolName.all {
            let result = await rig.tools.perform(name, [:])
            XCTAssertEqual(result["error"] as? String, "Unavailable", name)
        }
        XCTAssertTrue(rig.host.opened.isEmpty)
        XCTAssertTrue(rig.music.ran.isEmpty)
    }

    /// A tool that waits until it is cancelled, owned by the reminders plugin.
    private func slowTool(started: XCTestExpectation) -> PluginToolSet {
        PluginToolSet(pluginID: RemindersCore.pluginID, tools: [
            PluginTool(name: "test.wait", description: "Waits.", perform: { _ in
                started.fulfill()
                try await Task.sleep(for: .seconds(30))
                return ["finished": true]
            })
        ])
    }

    func testSwitchingAPluginOffCancelsItsRunningCall() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let started = expectation(description: "started")
        try rig.tools.register(slowTool(started: started))
        let tools = rig.tools
        let call = Task { @MainActor in await tools.perform("test.wait", [:])["error"] as? String }
        await fulfillment(of: [started], timeout: 5)
        rig.registry.setEnabled(false, id: AppLauncherCore.pluginID)
        rig.registry.setEnabled(false, id: RemindersCore.pluginID)
        let error = await call.value
        XCTAssertEqual(error, "Unavailable")
    }

    func testCancellingTheCallerCancelsTheCall() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let started = expectation(description: "started")
        try rig.tools.register(slowTool(started: started))
        let tools = rig.tools
        let call = Task { @MainActor in await tools.perform("test.wait", [:])["error"] as? String }
        await fulfillment(of: [started], timeout: 5)
        call.cancel()
        let error = await call.value
        XCTAssertEqual(error, "Denied")
    }

    func testDuplicateToolNamesAreRejectedWhole() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let before = names(rig)
        func tool(_ name: String) -> PluginTool { PluginTool(name: name, description: "", perform: { _ in [:] }) }
        for (set, taken) in [([tool("test.new"), tool("apps.launch")], "apps.launch"), ([tool("test.new"), tool("test.new")], "test.new")] {
            XCTAssertThrowsError(try rig.tools.register(PluginToolSet(pluginID: RemindersCore.pluginID, tools: set))) {
                XCTAssertEqual($0 as? PluginToolError, .duplicateName(taken))
            }
        }
        XCTAssertEqual(names(rig), before)
        let result = await rig.tools.perform("test.new", [:])
        XCTAssertEqual(result["error"] as? String, "Unsupported")
    }

    func testUnknownToolIsUnsupported() async throws {
        let rig = try make(); defer { rig.cleanup() }
        let result = await rig.tools.perform("display.explode", [:])
        XCTAssertEqual(result["error"] as? String, "Unsupported")
    }
}

@MainActor private final class FixtureWeb: WebReading {
    func search(_ query: String, kind: String, limit: Int) async throws -> [[String: Any]] { [] }
    func fetch(_ url: URL) async throws -> [String: Any] { ["untrusted_text": "fixture"] }
}

import Foundation

/// Plugin tools offered to the hub's Computer planner (`display.*`, `apps.launch`,
/// `screen_share.connect`, `music.*`, `reminders.*`, `calendar.events`, `slack.search`, `github.notifications`, `gmail.search`). They are deliberately *not* in the frozen surface catalog
/// (`apps/softmax-mac/Surface/catalog.v1.*`): arguments are checked by `AgentToolArguments`
/// (closed objects, types, byte limits) before any native effect, and a tool is offered only
/// while its plugin is enabled. See docs/design/softmax-mac-plugins.md ("Agent tools").
public enum AgentToolName {
    public static let displayShow = "display.show"
    public static let displayClose = "display.close"
    public static let displayList = "display.list"
    public static let appsLaunch = "apps.launch"
    public static let screenShareConnect = "screen_share.connect"
    public static let musicNowPlaying = "music.now_playing"
    public static let musicControl = "music.control"
    public static let musicPlay = "music.play"
    public static let remindersSet = "reminders.set"
    public static let remindersList = "reminders.list"
    public static let remindersCancel = "reminders.cancel"
    public static let calendarEvents = "calendar.events"
    public static let all: [String] = [displayShow, displayClose, displayList, appsLaunch, screenShareConnect,
                                       musicNowPlaying, musicControl, musicPlay, remindersSet, remindersList, remindersCancel,
                                       calendarEvents] + AccountService.allCases.map(\.tool)
    public static func handles(_ name: String) -> Bool { all.contains(name) }
}

/// Strict, dependency-free validation of a tool call's JSON arguments.
public enum AgentToolArguments {
    public static let maxURLBytes = 8192
    public static let maxTitleBytes = 200
    public static let maxNameBytes = 200
    public static let maxIDBytes = 64
    public static let kinds: Set<String> = ["image", "movie", "web"]

    public enum Failure: Error, Equatable { case invalid }

    /// Rejects unknown keys, missing required keys, non-strings and over-long values.
    /// Returns the validated string values.
    static func strings(_ args: [String: Any], required: [String: Int], optional: [String: Int] = [:]) throws -> [String: String] {
        let allowed = Set(required.keys).union(optional.keys)
        guard Set(args.keys).isSubset(of: allowed) else { throw Failure.invalid }
        var out: [String: String] = [:]
        for (key, limit) in required.merging(optional, uniquingKeysWith: { first, _ in first }) {
            guard let raw = args[key] else {
                if required[key] != nil { throw Failure.invalid }
                continue
            }
            guard let value = raw as? String, !(raw is NSNumber), value.utf8.count <= limit else { throw Failure.invalid }
            out[key] = value
        }
        for key in required.keys where (out[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { throw Failure.invalid }
        return out
    }

    public struct Show: Equatable { public let kind: String; public let url: String; public let title: String?; public let replaceID: String? }

    public static func show(_ args: [String: Any]) throws -> Show {
        let v = try strings(args, required: ["kind": 16, "url": maxURLBytes],
                            optional: ["title": maxTitleBytes, "replace_id": maxIDBytes])
        guard let kind = v["kind"], kinds.contains(kind), let url = v["url"] else { throw Failure.invalid }
        return Show(kind: kind, url: url, title: v["title"], replaceID: v["replace_id"])
    }

    public static func close(_ args: [String: Any]) throws -> String? {
        guard Set(args.keys).isSubset(of: ["id"]) else { throw Failure.invalid }
        guard let raw = args["id"] else { return nil }
        guard let id = raw as? String, !(raw is NSNumber), !id.isEmpty, id.utf8.count <= maxIDBytes else { throw Failure.invalid }
        return id
    }

    /// JSON numbers only: `true` and `"5"` are not integers.
    static func integer(_ raw: Any, in range: ClosedRange<Int>) throws -> Int {
        guard !(raw is String), let number = raw as? NSNumber, String(cString: number.objCType) != "c",
              (Double(range.lowerBound)...Double(range.upperBound)).contains(number.doubleValue),
              number.doubleValue == number.doubleValue.rounded() else { throw Failure.invalid }
        return number.intValue
    }

    public static func empty(_ args: [String: Any]) throws { guard args.isEmpty else { throw Failure.invalid } }

    public static func name(_ args: [String: Any], key: String) throws -> String {
        guard let value = try strings(args, required: [key: maxNameBytes])[key] else { throw Failure.invalid }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// Words that someone other than the person wrote: short, and on one line.
enum UntrustedText {
    static func line(_ text: String) -> String {
        let line = String(String.UnicodeScalarView(text.unicodeScalars.map {
            CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0) ? " " : $0
        }))
        // One character can hold any number of combining marks, so count both.
        let short = line.trimmingCharacters(in: .whitespaces).prefix(200)
        return String(String.UnicodeScalarView(short.unicodeScalars.prefix(400)))
    }
}

/// This Mac's own time, as the planner is told it. No offset, so the model cannot shift it.
struct LocalTime {
    static var invalid: [String: Any] { ["error": "InvalidTime", "note": "Not a time that exists here, written exactly as YYYY-MM-DDTHH:MM:SS."] }
    let timeZone: TimeZone

    func string(_ date: Date) -> String { formatter("yyyy-MM-dd'T'HH:mm:ss").string(from: date) }
    func day(_ date: Date) -> String { formatter("yyyy-MM-dd").string(from: date) }
    func date(_ raw: Any?) -> Date? {
        guard let text = raw as? String, let date = formatter("yyyy-MM-dd'T'HH:mm:ss").date(from: text),
              string(date) == text else { return nil }
        return date
    }

    /// Clocks can skip a time, in some places midnight itself. That means the same span after the skip: 00:30 becomes 01:30.
    func dateOrNext(_ raw: Any?) -> Date? {
        guard let utc = TimeZone(secondsFromGMT: 0), let written = LocalTime(timeZone: utc).date(raw) else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = utc
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: written)
        calendar.timeZone = timeZone
        return calendar.date(from: parts)
    }

    private func formatter(_ format: String) -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = format
        return formatter
    }
}

/// JSON-schema catalog entries for the enabled plugins (the Mac registers these with the hub).
public enum AgentToolCatalog {
    private static func entry(_ name: String, _ description: String, _ properties: [String: Any], required: [String] = []) -> [String: Any] {
        ["name": name, "description": description,
         "parameters": ["type": "object", "properties": properties, "required": required, "additionalProperties": false] as [String: Any]]
    }
    private static func string(_ max: Int) -> [String: Any] { ["type": "string", "maxLength": max] }

    public static func entries(displayEnabled: Bool, appLauncherEnabled: Bool, screenSharingEnabled: Bool,
                               musicEnabled: Bool, remindersEnabled: Bool, calendarEnabled: Bool,
                               accounts: [AccountService] = []) -> [[String: Any]] {
        var tools: [[String: Any]] = []
        if displayEnabled {
            tools.append(entry(AgentToolName.displayShow,
                "Show an image, video or web page in a Softmax window. https URLs only (or http loopback).",
                ["kind": ["type": "string", "enum": ["image", "movie", "web"]] as [String: Any],
                 "url": string(AgentToolArguments.maxURLBytes), "title": string(AgentToolArguments.maxTitleBytes),
                 "replace_id": string(AgentToolArguments.maxIDBytes)], required: ["kind", "url"]))
            tools.append(entry(AgentToolName.displayClose,
                "Close one window opened by display_show, or all of them when id is omitted.",
                ["id": string(AgentToolArguments.maxIDBytes)]))
            tools.append(entry(AgentToolName.displayList, "List windows opened by display_show.", [:]))
        }
        if appLauncherEnabled {
            tools.append(entry(AgentToolName.appsLaunch, "Open or switch to an installed Mac app by name.",
                ["name": string(AgentToolArguments.maxNameBytes)], required: ["name"]))
        }
        if screenSharingEnabled {
            tools.append(entry(AgentToolName.screenShareConnect,
                "Open Screen Sharing to a saved remote computer by name.",
                ["computer": string(AgentToolArguments.maxNameBytes)], required: ["computer"]))
        }
        if musicEnabled {
            let player: [String: Any] = ["type": "string", "enum": MusicPlayer.allCases.map(\.rawValue)]
            tools.append(entry(AgentToolName.musicNowPlaying,
                "What Spotify or Apple Music is playing, and its volume. Leave player out unless the person names one. Not for sound in a Chrome tab.",
                ["player": player]))
            tools.append(entry(AgentToolName.musicControl,
                "Resume, pause, skip or set the volume (0-100) in Spotify or Apple Music, whichever is open. For a song, album, artist or playlist by name use music_play. Leave player out unless the person names one. Not for sound in a Chrome tab.",
                ["action": ["type": "string", "enum": ["play", "pause", "next", "previous", "set_volume"]] as [String: Any],
                 "volume": ["type": "integer", "minimum": 0, "maximum": 100,
                            "description": "Only with set_volume, where it is required."] as [String: Any],
                 "player": player], required: ["action"]))
            tools.append(entry(AgentToolName.musicPlay,
                "Find a song, album, artist or playlist by name in Spotify and play the best match, which it returns. Only when the person asks for that music. It looks through the person's own playlists first. Say what is playing. If found is not what they asked for, say so.",
                ["query": ["type": "string", "maxLength": AgentToolArguments.maxNameBytes,
                           "description": "Just the name, with the artist for a song or album when known, for example \"Karma Police Radiohead\"."] as [String: Any],
                 "kind": ["type": "string", "enum": SpotifyKind.allCases.map(\.rawValue)] as [String: Any]],
                required: ["query", "kind"]))
        }
        if remindersEnabled {
            tools.append(entry(AgentToolName.remindersSet,
                "Set a timer or reminder on this Mac. Give in_seconds for \"in 20 minutes\", or at for a clock time in the person's local time, never both. Say the due time it returns. A reminder is one-time.",
                ["text": ["type": "string", "maxLength": AgentToolArguments.maxNameBytes,
                          "description": "What to show when it is due, for example \"Take the bread out\"."] as [String: Any],
                 "in_seconds": ["type": "integer", "minimum": 1, "maximum": Int(RemindersCore.maxDelay)] as [String: Any],
                 "at": ["type": "string", "description": "Local time, exactly YYYY-MM-DDTHH:MM:SS."] as [String: Any]],
                required: ["text"]))
            tools.append(entry(AgentToolName.remindersList, "List the timers and reminders that are waiting, with their ids and local due times.", [:]))
            tools.append(entry(AgentToolName.remindersCancel, "Cancel a timer or reminder. List them first to get its id.",
                ["id": ["type": "integer", "minimum": 1] as [String: Any]], required: ["id"]))
        }
        if calendarEnabled {
            let time: [String: Any] = ["type": "string", "description": "Local time, exactly YYYY-MM-DDTHH:MM:SS."]
            tools.append(entry(AgentToolName.calendarEvents,
                "Titles and times of the events on the person's calendar, in this Mac's local time, earliest first. Leave both out for the next 7 days. For one day, give its midnight and the next. At most 31 days. An event that has already started is included. It cannot add or change events.",
                ["from": time, "to": time]))
        }
        for account in accounts {
            switch account {
            case .slack:
                tools.append(entry(account.tool,
                    "Search the person's Slack messages, in channels and direct messages they can see, at most 20. Use a few words or a question. It cannot tell which messages are unread, and cannot send or change anything.",
                    ["query": ["type": "string", "maxLength": 500, "description": "What to look for."] as [String: Any],
                     "hours": ["type": "integer", "minimum": 1, "maximum": 8760,
                               "description": "Only messages from the last this many hours, newest first. Leave out to search all of them for the best match."] as [String: Any]],
                    required: ["query"]))
            case .github:
                tools.append(entry(account.tool,
                    "The person's unread GitHub notifications, at most 20: repository, title, and why they got each one. It cannot open, answer or mark them.", [:]))
            case .gmail:
                tools.append(entry(account.tool,
                    "Search the person's Gmail, newest first, at most 10: sender, subject, first words, time, and whether it is unread. It cannot open whole mails, send, or change anything.",
                    ["query": ["type": "string", "maxLength": 500,
                               "description": "As in Gmail's search box, for example \"from:ana newer_than:7d\" or \"is:unread in:inbox\"."] as [String: Any]],
                    required: ["query"]))
            }
        }
        return tools
    }
}

/// Executes validated agent tool calls against the plugin entry points. Errors are data:
/// `{"error": "Denied" | "Unsupported" | "Unavailable" | "Ambiguous" | "Unknown"}`.
@MainActor public final class AgentToolDispatcher {
    /// Marks windows the agent opened; they count toward the manager's 8-surface cap.
    public static let titlePrefix = "Shown by Babybear \u{2014} "
    public static let maxCandidates = 5

    private let surfaces: DisplaySurfaceManager
    private let launcher: () -> AppLaunching
    private let resolver: AppNameResolver
    private let opener: () -> ScreenSharingOpening
    private let computers: RemoteComputerStore
    private let music: MusicControlCore
    private let reminders: RemindersCore
    private let calendar: CalendarCore
    private let isEnabled: (String) -> Bool
    private var opened: [SurfaceID] = []

    public init(surfaces: DisplaySurfaceManager, launcher: @escaping () -> AppLaunching,
                opener: @escaping () -> ScreenSharingOpening, music: MusicControlling, spotify: SpotifyFinding, reminders: RemindersCore,
                calendar: CalendarCore,
                computers: RemoteComputerStore = RemoteComputerStore(),
                resolver: AppNameResolver = AppNameResolver(), isEnabled: @escaping (String) -> Bool) {
        self.surfaces = surfaces; self.launcher = launcher; self.opener = opener
        self.music = MusicControlCore(controller: music, spotify: spotify)
        self.reminders = reminders
        self.calendar = calendar
        self.computers = computers; self.resolver = resolver; self.isEnabled = isEnabled
    }

    public var displayEnabled: Bool { isEnabled(DisplaySurfaceManager.pluginID) }
    public var appLauncherEnabled: Bool { isEnabled(AppLauncherCore.pluginID) }
    public var screenSharingEnabled: Bool { isEnabled(ScreenSharingCore.pluginID) }
    public var musicEnabled: Bool { isEnabled(MusicControlCore.pluginID) }
    public var remindersEnabled: Bool { isEnabled(RemindersCore.pluginID) }
    public var calendarEnabled: Bool { isEnabled(CalendarCore.pluginID) }
    public var accounts: [AccountService] { AccountService.allCases.filter { isEnabled($0.pluginID) } }

    /// The catalog to register: only tools whose plugin is currently enabled.
    public func catalog() -> [[String: Any]] {
        AgentToolCatalog.entries(displayEnabled: displayEnabled, appLauncherEnabled: appLauncherEnabled,
                                 screenSharingEnabled: screenSharingEnabled, musicEnabled: musicEnabled,
                                 remindersEnabled: remindersEnabled, calendarEnabled: calendarEnabled,
                                 accounts: accounts)
    }

    public func perform(_ name: String, _ args: [String: Any]) async -> [String: Any] {
        do {
            switch name {
            case AgentToolName.displayShow:
                guard displayEnabled else { return ["error": "Unavailable"] }
                return try show(AgentToolArguments.show(args))
            case AgentToolName.displayClose:
                guard displayEnabled else { return ["error": "Unavailable"] }
                return close(try AgentToolArguments.close(args))
            case AgentToolName.displayList:
                guard displayEnabled else { return ["error": "Unavailable"] }
                try AgentToolArguments.empty(args)
                return ["surfaces": list()]
            case AgentToolName.appsLaunch:
                guard appLauncherEnabled else { return ["error": "Unavailable"] }
                return await launch(try AgentToolArguments.name(args, key: "name"))
            case AgentToolName.screenShareConnect:
                guard screenSharingEnabled else { return ["error": "Unavailable"] }
                return await connect(try AgentToolArguments.name(args, key: "computer"))
            case AgentToolName.musicNowPlaying:
                guard musicEnabled else { return ["error": "Unavailable"] }
                return try await music.nowPlaying(args)
            case AgentToolName.musicControl:
                guard musicEnabled else { return ["error": "Unavailable"] }
                return try await music.control(args)
            case AgentToolName.musicPlay:
                guard musicEnabled else { return ["error": "Unavailable"] }
                return try await music.play(args)
            case AgentToolName.remindersSet, AgentToolName.remindersList, AgentToolName.remindersCancel:
                guard remindersEnabled else { return ["error": "Unavailable"] }
                switch name {
                case AgentToolName.remindersSet: return try reminders.set(args)
                case AgentToolName.remindersList: return try reminders.list(args)
                default: return try reminders.cancel(args)
                }
            case AgentToolName.calendarEvents:
                guard calendarEnabled else { return ["error": "Unavailable"] }
                return try await calendar.events(args)
            // The hub reads accounts itself and never passes such a call on.
            case AccountService.slack.tool, AccountService.github.tool, AccountService.gmail.tool: return ["error": "Unavailable"]
            default:
                return ["error": "Unsupported"]
            }
        } catch { return ["error": "Denied"] }
    }

    // MARK: display

    private func prune() { let live = Set(surfaces.list().map(\.id)); opened.removeAll { !live.contains($0) } }

    private func show(_ request: AgentToolArguments.Show) throws -> [String: Any] {
        // Validate before replacing anything, so a bad URL never closes the old window.
        let url: URL
        switch surfaces.policy.validate(request.url) {
        case .failure: return ["error": "Denied"]
        case .success(let valid): url = valid
        }
        prune()
        if let replace = request.replaceID {
            guard let id = UUID(uuidString: replace), opened.contains(id) else { return ["error": "Denied"] }
            surfaces.close(id); opened.removeAll { $0 == id }
        }
        let content = DisplaySurfaceManager.content(for: url, kind: request.kind)
        let base = request.title.flatMap { $0.isEmpty ? nil : $0 } ?? DisplaySurfaceManager.title(nil, for: content)
        do {
            let id = try surfaces.open(content, title: Self.titlePrefix + base)
            prune(); opened.append(id)
            return ["id": id.uuidString, "kind": content.kindName, "url": url.absoluteString]
        } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        catch { return ["error": "Denied"] }
    }

    private func close(_ id: String?) -> [String: Any] {
        prune()
        guard let id else {
            let targets = opened; opened.removeAll()
            for target in targets { surfaces.close(target) }
            return ["closed": targets.count]
        }
        // Only agent-opened surfaces can be closed by id.
        guard let uuid = UUID(uuidString: id), opened.contains(uuid) else { return ["error": "Denied"] }
        opened.removeAll { $0 == uuid }
        return ["closed": surfaces.close(uuid) ? 1 : 0]
    }

    private func list() -> [[String: Any]] {
        prune()
        let byID = Dictionary(uniqueKeysWithValues: surfaces.list().map { ($0.id, $0) })
        return opened.compactMap { byID[$0] }.map {
            ["id": $0.id.uuidString, "kind": $0.content.kindName, "title": $0.title, "url": $0.content.url.absoluteString]
        }
    }

    // MARK: apps and screen sharing

    private func launch(_ name: String) async -> [String: Any] {
        let launcher = launcher()
        let spoken = VoiceCommandPrefilter.words(name)
        switch resolver.resolve(spoken, in: launcher.installedApps(), lookup: { launcher.lookUpApp(bundleID: $0) }) {
        case .notFound: return ["error": "Unknown"]
        case .ambiguous(let apps):
            return ["error": "Ambiguous", "candidates": Array(apps.prefix(Self.maxCandidates).map(\.name))]
        case .app(let app):
            if launcher.isRunning(bundleID: app.bundleID), launcher.activate(bundleID: app.bundleID) {
                return ["launched": app.name, "activated": true]
            }
            return await launcher.launch(app) ? ["launched": app.name] : ["error": "Unavailable"]
        }
    }

    private func connect(_ name: String) async -> [String: Any] {
        let saved = computers.load()
        switch RemoteComputerMatcher().resolve(RemoteComputerMatcher.tokens(name), in: saved) {
        case .notFound: return ["error": "Unknown", "known": saved.map(\.name)]
        case .ambiguous(let found): return ["error": "Ambiguous", "candidates": found.map(\.name)]
        case .computer(let computer):
            guard let url = RemoteComputerHost.vncURL(computer.host) else { return ["error": "Denied"] }
            return await opener().open(url) ? ["connected_to": computer.name] : ["error": "Unavailable"]
        }
    }
}

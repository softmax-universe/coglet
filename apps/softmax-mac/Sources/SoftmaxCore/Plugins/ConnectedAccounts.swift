import Combine
import Foundation

/// Accounts at other services that Softmax can read, each once the person has signed in to it.
/// The hub keeps no password and does the reading. This side holds the switch and the sign-in button.
public enum AccountService: String, CaseIterable, Sendable {
    case slack, github, gmail
    case googlecalendar, googledrive, googledocs, googlesheets, googleslides, googlecontacts, googletasks

    /// The Google products beside Gmail. The hub holds a switch of its own for each.
    public static let products: [AccountService] = [
        .googlecalendar, .googledrive, .googledocs, .googlesheets, .googleslides, .googlecontacts, .googletasks
    ]
    public var isProduct: Bool { Self.products.contains(self) }
    public var isGoogle: Bool { self == .gmail || isProduct }

    public var pluginID: String { rawValue }
    public var name: String {
        switch self {
        case .slack: return "Slack"
        case .github: return "GitHub"
        case .gmail: return "Gmail"
        case .googlecalendar: return "Google Calendar"
        case .googledrive: return "Google Drive"
        case .googledocs: return "Google Docs"
        case .googlesheets: return "Google Sheets"
        case .googleslides: return "Google Slides"
        case .googlecontacts: return "Google Contacts"
        case .googletasks: return "Google Tasks"
        }
    }
    public var tool: String {
        switch self {
        case .slack: return "slack.search"
        case .github: return "github.notifications"
        case .gmail: return "gmail.search"
        case .googlecalendar: return "googlecalendar.events"
        case .googledrive: return "googledrive.search"
        case .googledocs: return "googledocs.read"
        case .googlesheets: return "googlesheets.read"
        case .googleslides: return "googleslides.read"
        case .googlecontacts: return "googlecontacts.search"
        case .googletasks: return "googletasks.list"
        }
    }
    public var descriptor: PluginDescriptor {
        PluginDescriptor(id: pluginID, name: name, summary: summary, kinds: [.adapter], enabledByDefault: false)
    }
    /// What a product's switch lets Babybear read.
    public var reads: String {
        switch self {
        case .slack, .github, .gmail: return ""
        case .googlecalendar: return "Coming events in your main calendar."
        case .googledrive: return "Names of your files."
        case .googledocs: return "The text of a document you ask about."
        case .googlesheets: return "Cells of a spreadsheet you ask about."
        case .googleslides: return "The text of a presentation you ask about."
        case .googlecontacts: return "Names, addresses and phone numbers of your contacts."
        case .googletasks: return "Open tasks in your default list."
        }
    }
    /// What Google's sign-in page will ask, said before it opens.
    public var permission: String? {
        switch self {
        case .slack, .github: return nil
        case .gmail: return "Google will ask to let Composio read, send and delete your mail. Softmax only searches and reads."
        case .googlecalendar: return "Google will ask to let Composio see your calendars. It cannot change them."
        case .googledrive: return "Google will ask to let Composio see the names and details of your files. It cannot open or change them."
        case .googledocs: return "Google will ask to let Composio see your documents and the names of your files. It cannot change them."
        case .googlesheets: return "Google will ask to let Composio see your spreadsheets and the names of your files. It cannot change them."
        case .googleslides: return "Google will ask to let Composio see your presentations and the names of your files. It cannot change them."
        case .googlecontacts: return "Google will ask to let Composio see your contacts. It cannot change them."
        case .googletasks: return "Google will ask to let Composio see your tasks. It cannot change them."
        }
    }
    private var summary: String {
        switch self {
        case .slack:
            return "Ask about messages in your Slack, including private channels and direct messages. What it finds goes through Composio, which keeps your sign-in, to the AI model that answers you. Babybear can't post or change anything."
        case .github:
            return "Ask what's new on GitHub. Your unread notifications go through Composio, which keeps your sign-in, to the AI model that answers you. Babybear can't change anything."
        case .gmail:
            return "Ask about your mail. Senders, subjects and first lines go through Composio, which keeps your sign-in, to the AI model that answers you. When you sign in, Google lets Composio read, send and delete your mail. Babybear only searches and reads."
        case .googlecalendar, .googledrive, .googledocs, .googlesheets, .googleslides, .googlecontacts, .googletasks:
            return "\(reads) What it finds goes through Composio, which keeps your sign-in, to the AI model that answers you. The sign-in only allows reading."
        }
    }
}

/// `add`, `again` and `makeDefault` are for Google's services, which can have several accounts.
/// `enable` and `disable` are the hub's switch for a Google product beside Gmail.
public enum AccountAction: String, Sendable {
    case status, connect, disconnect, add, again, enable, disable, makeDefault = "default"
}

/// One of several accounts at a service, named by Composio's ID for its sign-in.
public struct LinkedAccount: Equatable, Sendable {
    public let id: String
    /// Empty when Google did not tell it.
    public let address: String
    public let expired: Bool
    public let isDefault: Bool
    public init(id: String, address: String, expired: Bool = false, isDefault: Bool = false) {
        self.id = id; self.address = address; self.expired = expired; self.isDefault = isDefault
    }
}

/// The hub's answer to one question about an account.
public enum AccountAnswer: Equatable, Sendable {
    /// `forgotten`: signed out here, but the service did not confirm it.
    case connected, notConnected, forgotten, signIn(URL), noKey, failed
    /// Every account at a Google service. `forgotten`: one was removed, but Google did not confirm it.
    case accounts([LinkedAccount], forgotten: Bool)

    /// Only Composio's own sign-in page is ever opened.
    public init(_ reply: [String: Any], for service: AccountService) {
        self = .failed
        guard reply["kind"] as? String == "account", reply["service"] as? String == service.rawValue else { return }
        if reply["error"] as? String == "no_key" { self = .noKey }
        if let listed = reply["accounts"] as? [[String: Any]] {
            let accounts = listed.compactMap { entry -> LinkedAccount? in
                guard let id = entry["id"] as? String, !id.isEmpty else { return nil }
                return LinkedAccount(id: id, address: entry["address"] as? String ?? "",
                                     expired: entry["expired"] as? Bool ?? true, isDefault: entry["default"] as? Bool ?? false)
            }
            self = .accounts(accounts, forgotten: reply["state"] as? String == "forgotten")
            return
        }
        switch reply["state"] as? String {
        case "connected": self = .connected
        case "not_connected": self = .notConnected
        case "forgotten": self = .forgotten
        case "sign_in":
            if let url = (reply["url"] as? String).flatMap(URL.init(string:)), url.scheme == "https",
               url.host == "connect.composio.dev", url.user == nil, url.port == nil { self = .signIn(url) }
        default: break
        }
    }
}

/// What Settings shows for each account.
@MainActor public final class ConnectedAccounts: ObservableObject {
    public typealias Ask = @MainActor (AccountService, AccountAction, String?) async -> AccountAnswer
    public enum State: Equatable, Sendable { case unknown, asking, connected, notConnected, forgotten, signingIn, noKey, failed }

    @Published public private(set) var states: [AccountService: State] = [:]
    @Published public private(set) var linked: [AccountService: [LinkedAccount]] = [:]
    private var work: [AccountService: Task<Void, Never>] = [:]
    private var pages: [AccountService: URL] = [:]
    private let ask: Ask
    private let open: @MainActor (URL) -> Void
    private let pause: Duration
    /// The sign-in page is good for about ten minutes.
    static let looks = 120

    public init(ask: @escaping Ask, open: @escaping @MainActor (URL) -> Void, pause: Duration = .seconds(5)) {
        self.ask = ask; self.open = open; self.pause = pause
    }

    public func state(_ service: AccountService) -> State { states[service] ?? .unknown }
    public func accounts(_ service: AccountService) -> [LinkedAccount] { linked[service] ?? [] }

    /// The row came into view. A sign-in that is under way goes on, and `forgotten` stays on show.
    public func look(_ service: AccountService) {
        guard ![.asking, .signingIn, .forgotten].contains(state(service)) else { return }
        // A row is only looked at while its switch is on, so the hub's is set to match.
        start(service, service.isProduct ? .enable : .status)
    }
    public func enable(_ service: AccountService) { start(service, .enable) }
    public func disable(_ service: AccountService) { start(service, .disable) }
    public func connect(_ service: AccountService) { start(service, .connect) }
    public func disconnect(_ service: AccountService, account: String? = nil) { start(service, .disconnect, account) }
    public func add(_ service: AccountService) { start(service, .add) }
    /// The same page again, without asking for another sign-in.
    public func openAgain(_ service: AccountService) { if let page = pages[service] { open(page) } }
    public func signInAgain(_ service: AccountService, account: String) { start(service, .again, account) }
    public func makeDefault(_ service: AccountService, account: String) { start(service, .makeDefault, account) }

    private func start(_ service: AccountService, _ action: AccountAction, _ account: String? = nil) {
        work[service]?.cancel()
        states[service] = .asking
        work[service] = Task { [weak self] in await self?.run(service, action, account) }
    }

    private func run(_ service: AccountService, _ action: AccountAction, _ account: String?) async {
        var answer = await ask(service, action, account)
        guard !Task.isCancelled else { return }
        // Choosing an account repairs a file the hub couldn't read, with its switch off. The button only
        // shows while the app's switch is on, so the hub's is set to match.
        if action == .makeDefault, service.isProduct, case .accounts = answer {
            answer = await ask(service, .enable, nil)
            guard !Task.isCancelled else { return }
        }
        guard case .signIn(let page) = answer else { show(service, answer); return }
        states[service] = .signingIn
        // With another account already working, only a new one ends the wait.
        let before = working(accounts(service))
        pages[service] = page
        open(page)
        for _ in 0..<Self.looks {
            try? await Task.sleep(for: pause)
            guard !Task.isCancelled else { return }
            let now = await ask(service, .status, nil)
            guard !Task.isCancelled else { return }
            if now == .connected { states[service] = .connected; return }
            if case .accounts(let listed, _) = now, !working(listed).subtracting(before).isEmpty {
                show(service, now); return
            }
        }
        states[service] = before.isEmpty ? .notConnected : .connected
    }

    private func working(_ accounts: [LinkedAccount]) -> Set<String> {
        Set(accounts.filter { !$0.expired }.map(\.id))
    }

    /// A failure keeps the accounts that were listed before.
    private func show(_ service: AccountService, _ answer: AccountAnswer) {
        if case .accounts(let listed, _) = answer { linked[service] = listed }
        if answer == .notConnected || answer == .forgotten { linked[service] = nil }
        states[service] = Self.state(answer)
    }

    private static func state(_ answer: AccountAnswer) -> State {
        switch answer {
        case .connected: return .connected
        case .notConnected: return .notConnected
        case .forgotten: return .forgotten
        case .noKey: return .noKey
        case .signIn, .failed: return .failed
        case .accounts(let listed, let forgotten):
            return forgotten ? .forgotten : listed.contains(where: { !$0.expired }) ? .connected : .notConnected
        }
    }
}

/// Each account's tool. The hub reads accounts itself and never passes such a call on, so the
/// Mac only offers it, and answers `Unavailable` if one arrives anyway.
extension AccountService {
    @MainActor var toolSet: PluginToolSet {
        let description: String
        var properties: [String: Any] = [:]
        var required: [String] = []
        switch self {
        case .slack:
            description = "Search the person's Slack messages, in channels and direct messages they can see, at most 20. Use a few words or a question. It cannot tell which messages are unread, and cannot send or change anything."
            properties = ["query": ["type": "string", "maxLength": 500, "description": "What to look for."] as [String: Any],
                          "hours": ["type": "integer", "minimum": 1, "maximum": 8760,
                                    "description": "Only messages from the last this many hours, newest first. Leave out to search all of them for the best match."] as [String: Any]]
            required = ["query"]
        case .github:
            description = "The person's unread GitHub notifications, at most 20: repository, title, and why they got each one. It cannot open, answer or mark them."
        case .gmail:
            description = "Search the person's Gmail, newest first, at most 10: sender, subject, first words, time, and whether it is unread. It cannot open whole mails, send, or change anything."
            properties = ["query": ["type": "string", "maxLength": 500,
                                    "description": "As in Gmail's search box, for example \"from:ana newer_than:7d\" or \"is:unread in:inbox\"."] as [String: Any]]
            required = ["query"]
        case .googlecalendar:
            description = "Events in the main Google Calendar from now on, at most 20: title, place, start and end. It cannot change them."
            properties = ["query": ["type": "string", "maxLength": 500, "description": "Only events with these words."] as [String: Any],
                          "days": ["type": "integer", "minimum": 1, "maximum": 31,
                                   "description": "How many days ahead. Leave out for 7."] as [String: Any]]
        case .googledrive:
            description = "Find Google Drive files by a part of their name, at most 20, last changed first: name, kind and time. It cannot open them."
        case .googledocs:
            description = "The text of the Google Docs document changed last whose name has these words, and other matching names."
        case .googlesheets:
            description = "Cells A1 to Z200 of the first sheet of the Google Sheets spreadsheet changed last whose name has these words. Each filled cell follows its address, such as C2."
        case .googleslides:
            description = "The text of the Google Slides presentation changed last whose name has these words."
        case .googlecontacts:
            description = "Search the person's Google contacts by name, address or number, at most 10."
        case .googletasks:
            description = "The open tasks in the person's default Google Tasks list, at most 20. It cannot add or complete them."
        }
        if [.googledrive, .googledocs, .googlesheets, .googleslides, .googlecontacts].contains(self) {
            properties = ["query": ["type": "string", "maxLength": 500, "description": "Words to look for."] as [String: Any]]
            required = ["query"]
        }
        return PluginToolSet(pluginID: pluginID, tools: [
            PluginTool(name: tool, description: description, properties: properties, required: required,
                       perform: { _ in ["error": "Unavailable"] })
        ])
    }
}

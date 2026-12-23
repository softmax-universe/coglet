import Foundation

public struct Reminder: Codable, Equatable, Sendable {
    public let id: Int
    public let text: String
    public let due: Date
}

/// Timers and reminders. Each one is saved before the tool answers, and stays saved until the
/// person closes it, so a restart or a reply that takes its place on screen cannot lose it.
@MainActor public final class RemindersCore {
    public nonisolated static let pluginID = "reminders"
    public nonisolated static let descriptor = PluginDescriptor(
        id: RemindersCore.pluginID, name: "Reminders",
        summary: "Say “remind me in 20 minutes” or “set a timer”. Babybear shows it when it's due, or as soon as this Mac is awake and Softmax is open.",
        kinds: [.adapter])
    static let maxPending = 50
    nonisolated static let maxDelay: TimeInterval = 366 * 24 * 60 * 60
    static let storageKey = "reminders.pending"
    /// Ids are never reused, so closing an old bubble cannot remove a newer reminder.
    static let lastIDKey = "reminders.lastID"
    /// How long to wait before showing a due reminder again when something else is on screen.
    private static let retry: TimeInterval = 5
    /// The wall clock can jump, and the Mac can sleep, so never trust one long wait.
    private static let longestWait: TimeInterval = 30

    /// Shows everything that is due, newest first. False when it has to wait. The flag is true
    /// until each of them has appeared once.
    public var present: (([Reminder], _ isNew: Bool) -> Bool)?
    /// Takes a reminder off the screen.
    public var withdraw: ((Int) -> Void)?
    /// Called when a reminder first appears, once per launch.
    public var chime: (() -> Void)?
    /// The wait for the next `tick` changed.
    public var onChange: (() -> Void)?
    public private(set) var pending: [Reminder]
    private var chimed: Set<Int> = []
    private let defaults: UserDefaults
    private let now: () -> Date
    private let timeZone: () -> TimeZone
    private let isEnabled: () -> Bool

    public init(defaults: UserDefaults = .standard, now: @escaping () -> Date = Date.init,
                timeZone: @escaping () -> TimeZone = { .autoupdatingCurrent }, isEnabled: @escaping () -> Bool) {
        self.defaults = defaults; self.now = now; self.timeZone = timeZone; self.isEnabled = isEnabled
        pending = defaults.data(forKey: Self.storageKey)
            .flatMap { try? JSONDecoder().decode([Reminder].self, from: $0) } ?? []
    }

    /// Seconds until `tick` has something to do, or nil when nothing is waiting.
    public var wait: TimeInterval? {
        guard isEnabled(), !pending.isEmpty else { return nil }
        let next = pending.lazy.map { $0.due.timeIntervalSince(self.now()) }.first { $0 > 0 }
        let isDue = pending.contains { $0.due <= now() }
        return min(max(next ?? .infinity, 0.1), isDue ? Self.retry : Self.longestWait)
    }

    /// A new reminder brings Babybear up. After that, hiding Babybear hides it too.
    public nonisolated static func mayShow(isNew: Bool, busy: Bool, babybearVisible: Bool) -> Bool {
        !busy && (isNew || babybearVisible)
    }

    /// Shows what is due. One bubble holds them all, so an unattended reminder never hides a later one.
    public func tick() {
        let due = pending.prefix { $0.due <= now() }
        let ids = Set(due.map(\.id)), isNew = !ids.isSubset(of: chimed)
        guard isEnabled(), !due.isEmpty, present?(due.reversed(), isNew) == true, isNew else { return }
        chimed.formUnion(ids)
        chime?()
    }

    /// The plugin was switched on or off. What is waiting is kept.
    public func enabledChanged() {
        if !isEnabled() { pending.forEach { withdraw?($0.id) } }
        onChange?()
    }

    /// The person closed them.
    public func done(_ ids: [Int]) { remove(Set(ids)) }

    // MARK: tools

    public func set(_ args: [String: Any]) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["text", "in_seconds", "at"]),
              (args["in_seconds"] == nil) != (args["at"] == nil) else { throw AgentToolArguments.Failure.invalid }
        if let text = args["text"] as? String, text.utf8.count > AgentToolArguments.maxNameBytes {
            return ["error": "TextTooLong", "limit_bytes": AgentToolArguments.maxNameBytes]
        }
        let text = try AgentToolArguments.name(args.filter { $0.key == "text" }, key: "text")
        let due: Date
        if let raw = args["in_seconds"] {
            due = now().addingTimeInterval(TimeInterval(try AgentToolArguments.integer(raw, in: 1...Int(Self.maxDelay))))
        } else {
            guard let at = args["at"] as? String, let date = local.date(from: at), local.string(from: date) == at else {
                return ["error": "InvalidTime", "note": "Not a time that exists here, written exactly as YYYY-MM-DDTHH:MM:SS."]
            }
            due = date
        }
        guard due > now() else { return ["error": "InThePast", "now": local.string(from: now())] }
        guard due.timeIntervalSince(now()) <= Self.maxDelay else { throw AgentToolArguments.Failure.invalid }
        guard pending.count < Self.maxPending else { return ["error": "TooMany", "limit": Self.maxPending] }
        let id = max(defaults.integer(forKey: Self.lastIDKey), pending.map(\.id).max() ?? 0) + 1
        defaults.set(id, forKey: Self.lastIDKey)
        let reminder = Reminder(id: id, text: text, due: due)
        pending.append(reminder)
        pending.sort { ($0.due, $0.id) < ($1.due, $1.id) }
        save()
        return describe(reminder)
    }

    public func list(_ args: [String: Any]) throws -> [String: Any] {
        try AgentToolArguments.empty(args)
        return ["now": local.string(from: now()), "reminders": pending.map(describe)]
    }

    public func cancel(_ args: [String: Any]) throws -> [String: Any] {
        guard Set(args.keys) == ["id"], let raw = args["id"] else { throw AgentToolArguments.Failure.invalid }
        let id = try AgentToolArguments.integer(raw, in: 1...Int(Int32.max))
        guard let reminder = pending.first(where: { $0.id == id }) else { return ["error": "Unknown"] }
        remove([id])
        withdraw?(id)
        return ["cancelled": describe(reminder)]
    }

    private func describe(_ reminder: Reminder) -> [String: Any] {
        ["id": reminder.id, "text": reminder.text, "due": local.string(from: reminder.due)]
    }

    private func remove(_ ids: Set<Int>) { pending.removeAll { ids.contains($0.id) }; save() }

    private func save() {
        if let data = try? JSONEncoder().encode(pending) { defaults.set(data, forKey: Self.storageKey) }
        onChange?()
    }

    /// This Mac's own time, as the planner is told it. No offset, so the model cannot shift it.
    private var local: DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone()
        formatter.dateFormat = "yyyy-MM-dd'T'HH:mm:ss"
        return formatter
    }
}

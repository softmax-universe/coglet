import Foundation

/// Only what the plugin's description promises to read: a title and times.
public struct CalendarEvent: Equatable, Sendable {
    public let title: String
    public let start: Date
    public let end: Date
    public let isAllDay: Bool
    public init(title: String, start: Date, end: Date, isAllDay: Bool) {
        self.title = title; self.start = start; self.end = end; self.isAllDay = isAllDay
    }
}

public enum CalendarAccess: Sendable { case notAsked, allowed, refused }

/// Seam over the system. EventKit lives only in the app target.
@MainActor public protocol CalendarReading: AnyObject {
    var access: CalendarAccess { get }
    /// Shows macOS's own question. Returns before the person answers.
    func ask()
    /// Events that touch the range, without the ones that were cancelled or that the person declined.
    func events(from: Date, to: Date) async -> [CalendarEvent]
}

/// The `calendar.events` agent tool. It reads, and has no way to add or change an event.
@MainActor public final class CalendarCore {
    public nonisolated static let pluginID = "calendar"
    public nonisolated static let descriptor = PluginDescriptor(
        id: CalendarCore.pluginID, name: "Calendar",
        summary: "Ask what's next on your calendar. The titles and times of your events go to the AI model that answers you. Babybear can't change your calendar. macOS asks for your permission when you turn this on.",
        kinds: [.adapter], enabledByDefault: false)
    static let maxEvents = 25
    static let day: TimeInterval = 24 * 60 * 60
    /// 31 days, and the hour that a clock change can add.
    static let maxRange: TimeInterval = 31 * day + 60 * 60
    private let reader: CalendarReading
    private let now: () -> Date
    private let timeZone: () -> TimeZone

    public init(reader: CalendarReading, now: @escaping () -> Date = Date.init,
                timeZone: @escaping () -> TimeZone = { .autoupdatingCurrent }) {
        self.reader = reader; self.now = now; self.timeZone = timeZone
    }

    /// The person switched the plugin on, so macOS's question makes sense to them now.
    public func switchedOn() { if reader.access == .notAsked { reader.ask() } }

    public func events(_ args: [String: Any]) async throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["from", "to"]) else { throw AgentToolArguments.Failure.invalid }
        let local = LocalTime(timeZone: timeZone())
        guard let from = args["from"] == nil ? now() : local.dateOrNext(args["from"]),
              let to = args["to"] == nil ? from.addingTimeInterval(7 * Self.day) : local.dateOrNext(args["to"]) else { return LocalTime.invalid }
        guard to > from, to.timeIntervalSince(from) <= Self.maxRange else {
            return ["error": "InvalidRange", "note": "to must be after from, by 31 days at most."]
        }
        switch reader.access {
        case .notAsked:
            reader.ask()
            return ["error": "NotAllowedYet", "note": "Nothing was read. macOS is asking the person to let Softmax read the calendar. They can ask again once they have allowed it."]
        case .refused:
            return ["error": "NotAllowed", "note": "macOS does not let Softmax read the calendar. The person can allow full access in System Settings, Privacy & Security, Calendars."]
        case .allowed: break
        }
        // An event that only touches an edge of the range belongs to the day before or after.
        let found = await reader.events(from: from, to: to)
            .filter { $0.start < to && ($0.end > from || $0.start >= from) }
            .sorted { ($0.start, $0.end, $0.title) < ($1.start, $1.end, $1.title) }
        var result: [String: Any] = ["now": local.string(now()), "from": local.string(from), "to": local.string(to),
                                     "events": found.prefix(Self.maxEvents).map { Self.describe($0, local) }]
        if found.count > Self.maxEvents { result["left_out"] = found.count - Self.maxEvents }
        return result
    }

    private static func describe(_ event: CalendarEvent, _ local: LocalTime) -> [String: Any] {
        var result: [String: Any] = ["untrusted_title": UntrustedText.line(event.title)]
        if event.isAllDay {
            result["all_day"] = true
            result["first_day"] = local.day(event.start)
            // The end can be the last second of the last day, or midnight after it.
            result["last_day"] = local.day(max(event.start, event.end.addingTimeInterval(-1)))
        } else {
            result["start"] = local.string(event.start)
            result["end"] = local.string(event.end)
        }
        return result
    }
}

/// The `calendar.events` tool as the planner is offered it.
extension CalendarCore {
    public nonisolated static let eventsTool = "calendar.events"

    var toolSet: PluginToolSet {
        let time: [String: Any] = ["type": "string", "description": "Local time, exactly YYYY-MM-DDTHH:MM:SS."]
        return PluginToolSet(pluginID: Self.pluginID, tools: [
            PluginTool(
                name: Self.eventsTool,
                description: "Titles and times of the events on the person's calendar, in this Mac's local time, earliest first. Leave both out for the next 7 days. For one day, give its midnight and the next. At most 31 days. An event that has already started is included. It cannot add or change events.",
                properties: ["from": time, "to": time],
                perform: { try await self.events($0) })
        ])
    }
}

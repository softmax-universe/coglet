import Foundation

/// How replies reach the person. Voice and text are independent choices.
public struct ReplyModes: Equatable, Sendable {
    public var voice: Bool
    public var text: Bool
    /// The Mac's output is muted, so speech could not be heard.
    public var outputMuted: Bool
    public init(voice: Bool = false, text: Bool = true, outputMuted: Bool = false) {
        self.voice = voice; self.text = text; self.outputMuted = outputMuted
    }
    public var speaks: Bool { voice && !outputMuted }
    /// A voice reply nobody could hear becomes text, even with text replies off.
    public var showsText: Bool { text || (voice && outputMuted) }
}

/// The words of the latest reply and how long they stay on screen. Words are kept even while
/// hidden, so muting the Mac halfway through a spoken reply reveals what it is saying.
@MainActor public final class ReplyPresenter {
    public static let audioOnlyNotice =
        "This router sent the reply as audio only. Turn on voice replies, or update the router, to get it."
    public var modes = ReplyModes() { didSet { if modes != oldValue { tick(); publish() } } }
    public var onChange: (() -> Void)?
    /// While true (speech still playing, pointer over the bubble) the reply does not expire.
    public var held: (() -> Bool)?
    public private(set) var turn: String?
    /// The reply to display now, if any.
    public private(set) var visibleText: String?
    private var chunks: [UInt64: String] = [:]
    private var dismissed = false
    private var isNotice = false
    /// The reminders on screen. They stay until the person closes them.
    private var reminders: [Int] = []
    public var onRemindersDismissed: (([Int]) -> Void)?
    private var finished = false
    private var expires: TimeInterval?
    /// The words and turn of the latest real reply, never a notice or a reminder. Memory only.
    private var last: (turn: String, text: String)?
    /// The person asked for this reply, so it shows even with text replies off.
    private var asked = false
    private let now: () -> TimeInterval
    public init(now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) { self.now = now }

    /// A new turn replaces the previous reply. Repeating the current turn changes nothing.
    public func begin(_ id: String) {
        guard id != turn else { return }
        reset(); turn = id; publish()
    }
    /// Sets the text of one chunk; a later text for the same chunk replaces it.
    public func set(_ text: String, chunk: UInt64, turn id: String) {
        begin(id); chunks[chunk] = text; touched()
    }
    /// Appends a streamed transcript fragment verbatim.
    public func append(_ fragment: String, turn id: String) {
        begin(id); chunks[0, default: ""] += fragment; touched()
    }
    /// Says that something went wrong, whatever the reply choices are. A reply on screen stays. A
    /// reminder gives way, because it is offered again.
    public func notice(_ text: String) {
        guard visibleText == nil || isNotice || !reminders.isEmpty else { return }
        reset(); isNotice = true; turn = "notice"; chunks[0] = text
        finish(); publish()
    }
    public var isShowingReminder: Bool { !reminders.isEmpty && visibleText != nil }
    /// Shows the due reminders together, whatever the reply choices are. False while something else is on
    /// screen; the caller must not offer it during a turn, which may not have any words yet. A new
    /// turn or a notice takes its place, so the caller offers it again until it is dismissed.
    public func remind(_ text: String, ids: [Int]) -> Bool {
        if reminders == ids { return true }
        guard visibleText == nil || isShowingReminder else { return false }
        reset(); reminders = ids; turn = "reminder"; chunks[0] = text
        publish()
        return true
    }
    public func withdrawReminder(_ id: Int) { if reminders.contains(id) { clear() } }
    public func finish(_ id: String? = nil) {
        guard turn != nil, reminders.isEmpty, id == nil || id == turn, !finished else { return }
        finished = true; expires = now() + Self.readingTime(joined)
    }
    /// The person closed the bubble: this reply stays closed even if more of it arrives.
    public func dismiss() {
        guard !reminders.isEmpty else { dismissed = true; publish(); return }
        let closed = reminders
        clear(); onRemindersDismissed?(closed)
    }
    public func clear() { reset(); publish() }
    /// Whether `showLast` has something to show. A reminder on screen and a reply that is coming in
    /// are never replaced.
    public var canShowLast: Bool {
        guard let last, reminders.isEmpty else { return false }
        return turn == nil || turn == last.turn || finished
    }
    /// Shows the latest real reply again, for its reading time.
    public func showLast() {
        guard canShowLast, let last else { return }
        if turn != last.turn {
            reset(); turn = "last"; chunks[0] = last.text; finished = true
            self.last = ("last", last.text)
        }
        asked = true; dismissed = false
        if finished { expires = now() + Self.readingTime(joined) }
        publish()
    }
    public func tick() {
        guard finished, let expires else { return }
        if held?() == true { self.expires = max(expires, now() + 2); return }
        if now() >= expires { clear() }
    }
    /// About 180 words a minute, at least 6 seconds and at most 2 minutes.
    public nonisolated static func readingTime(_ text: String) -> TimeInterval {
        min(120, max(6, Double(text.split(whereSeparator: \.isWhitespace).count) / 3 + 2))
    }
    private var joined: String { Self.join(chunks) }
    private static func join(_ chunks: [UInt64: String]) -> String {
        chunks.sorted { $0.key < $1.key }.map { $0.value.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }.joined(separator: " ")
    }
    private func touched() {
        let words = Self.join(chunks.filter { $0.value != Self.audioOnlyNotice })
        if let turn, !words.isEmpty { last = (turn, words) }
        if finished { expires = now() + Self.readingTime(joined) }
        publish()
    }
    private func reset() { turn = nil; chunks = [:]; dismissed = false; isNotice = false; reminders = []; finished = false; expires = nil; asked = false }
    private func publish() {
        let text = joined
        let next = (modes.showsText || asked || isNotice || !reminders.isEmpty) && !dismissed && !text.isEmpty ? text : nil
        guard next != visibleText else { return }
        visibleText = next; onChange?()
    }
}

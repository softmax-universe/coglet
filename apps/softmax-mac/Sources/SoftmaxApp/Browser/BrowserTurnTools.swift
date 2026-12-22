import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

/// Runs the paired router's Chrome calls through `BrowserBridgeAdapter`, which keeps the
/// site rules, task tabs and Stop. Each conversation turn is one browser task: its calls
/// work only while that turn is current, and Stop, a disconnect or a timeout ends
/// browsing for the rest of the turn. `browser.commit` is not offered on this route: three
/// operations below each stand for one kind of commit step, which asks the person every time.
@MainActor
public final class BrowserTurnTools {
    public nonisolated static let owner = "softmax-router"
    /// The router supplies its planner's argument schemas; only names matter here.
    public nonisolated static let operations: [String: String] = [
        "browser.open": "Open a page in a task tab",
        "browser.snapshot": "Read a task tab's text and controls",
        "browser.extract": "Read a task tab's content in full",
        "browser.batch": "Run steps in a task tab",
        "browser.keep": "Leave a task tab open after the task",
        "browser.close": "Close a task tab",
        "browser.downloads": "List this task's downloads",
        "browser.bookmarks": "Search bookmarks on sites Softmax can use",
        "browser.history": "Search history on sites Softmax can use, approved once per task",
        "browser.cookies": "List a site's cookies without values, approved once per task",
        "browser.start_download": "Download a file, approved each time",
        "browser.add_bookmark": "Add a bookmark, approved each time",
        "browser.delete_cookies": "Delete a site's cookies by name, approved each time"
    ]
    /// The commit step each of these stands for, and the arguments that belong to the step.
    private nonisolated static let commitSteps: [String: (kind: String, fields: [String])] = [
        "browser.start_download": ("download", ["url"]),
        "browser.add_bookmark": ("bookmark", ["url", "title"]),
        "browser.delete_cookies": ("delete_cookies", ["origin", "names"])
    ]
    /// The argument that names a site the person may still have to allow.
    private nonisolated static let siteArgument = [
        "browser.open": "url", "browser.start_download": "url", "browser.add_bookmark": "url",
        "browser.cookies": "origin", "browser.delete_cookies": "origin"
    ]
    public nonisolated static var catalog: [[String: Any]] {
        operations.sorted { $0.key < $1.key }.map {
            ["name": $0.key, "description": $0.value, "parameters": ["type": "object"]]
        }
    }

    private final class Fence: @unchecked Sendable {
        private let lock = NSLock()
        private var open = true
        func close() { lock.withLock { open = false } }
        var isOpen: Bool { lock.withLock { open } }
    }
    private final class ActiveTask {
        let turn: String
        let id = UUID().uuidString.lowercased()
        let fence = Fence()
        /// Set once the extension has accepted the task.
        var generation: UInt64?
        var callsInFlight = 0
        /// What the person said no to. Asking again would only wear them down.
        var declined: Set<String> = []
        init(turn: String) { self.turn = turn }
    }

    private let adapter: @MainActor () -> BrowserBridgeAdapter
    private let currentTurn: @MainActor () -> String?
    private var active: ActiveTask?
    private var closing: Task<Void, Never>?
    private struct Request { let text: String, turn: String, restarted: Bool }
    /// What the person last asked for, and what they were asking for when they pressed Stop.
    private var request: Request?
    private var stoppedRequest: String?

    public init(adapter: @escaping @MainActor () -> BrowserBridgeAdapter,
                currentTurn: @escaping @MainActor () -> String?) {
        self.adapter = adapter
        self.currentTurn = currentTurn
    }

    /// Call for each turn the person starts, with their own words.
    public func remember(request text: String, turn: String, restarted: Bool = false) {
        request = Request(text: text, turn: turn, restarted: restarted)
    }

    /// The person pressed Stop in Chrome. Returns true when that has to end the whole turn: a
    /// restarted one that has not reached Chrome yet would otherwise start there after the Stop.
    public func personStopped() -> Bool {
        if let active {
            active.fence.close()
            stoppedRequest = request?.turn == active.turn ? request?.text : nil
            return false
        }
        guard let request, request.restarted, request.turn == currentTurn() else { return false }
        stoppedRequest = request.text
        return true
    }

    /// The request to start again after a Stop, once. It has to run as a new turn, so that
    /// every approval is asked for again.
    public func takeStoppedRequest() -> String? {
        defer { stoppedRequest = nil }
        return stoppedRequest
    }

    /// Call whenever the conversation's turn changes. Ends the browser task of any other turn.
    public func turnChanged() {
        guard let task = active, task.turn != currentTurn() else { return }
        active = nil
        task.fence.close()
        let adapter = adapter(), interrupted = task.callsInFlight > 0, previous = closing
        closing = Task {
            await previous?.value
            if interrupted { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
            await adapter.endTask(cogletID: Self.owner, taskID: task.id)
        }
    }

    public func perform(_ operation: String, _ arguments: [String: Any], turn: String?) async -> [String: Any] {
        guard Self.operations[operation] != nil else { return Self.failure("unsupported") }
        guard let turn, turn == currentTurn() else { return Self.failure("cancelled") }
        guard JSONSerialization.isValidJSONObject(arguments),
              let data = try? JSONSerialization.data(withJSONObject: arguments),
              let args = try? BrowserJSON.parse(data, maxBytes: BrowserLimits.maxResultBytes) else {
            return Self.failure("invalid_argument")
        }
        let adapter = adapter()
        guard await adapter.isConnected else { return Self.failure("not_connected") }
        if let site = Self.siteArgument[operation], await adapter.needsAllowing(url: args[site]?.stringValue ?? "") {
            return Self.failure("site_not_allowed")
        }
        await closing?.value
        guard turn == currentTurn() else { return Self.failure("cancelled") }
        let task: ActiveTask
        if let active { task = active } else { task = ActiveTask(turn: turn); active = task }
        guard task.fence.isOpen else { return Self.failure("cancelled") }
        guard !task.declined.contains(operation) else { return Self.failure("declined") }
        task.callsInFlight += 1
        defer { task.callsInFlight -= 1 }
        do {
            let generation: UInt64
            if let started = task.generation { generation = started } else {
                generation = try await adapter.beginStoppableTask(cogletID: Self.owner, label: "Softmax", taskID: task.id,
                                                                   canRestart: request?.turn == task.turn)
                task.generation = generation
            }
            let fence = task.fence
            let call = try Self.adapterCall(operation, args)
            let result = try await adapter.perform(call.operation, args: call.args, cogletID: Self.owner, taskLabel: "Softmax",
                                                   taskID: task.id, unlessStoppedSince: generation,
                                                   authorized: { fence.isOpen })
            // A page read for a finished turn must not reach the router.
            guard fence.isOpen,
                  let object = try JSONSerialization.jsonObject(with: result.serialized()) as? [String: Any] else {
                return Self.failure("cancelled")
            }
            return object
        } catch {
            let code = Self.code(error, everySite: await adapter.allowsEverySite)
            if code == "declined" { task.declined.insert(operation) }
            guard code == "cancelled", task.fence.isOpen else { return Self.failure(code) }
            if let started = task.generation, await !adapter.stopped(since: started) {
                // Nobody stopped: the extension gave up this tab after a failed load.
                return Self.failure("tab_lost")
            }
            // Stopped, perhaps while the task was still starting: a retry must not start it again.
            task.fence.close()
            return Self.failure(code)
        }
    }

    /// The adapter still checks every argument. The step's kind never comes from the router.
    private static func adapterCall(_ operation: String, _ args: BrowserJSON) throws -> (operation: String, args: BrowserJSON) {
        guard let commit = commitSteps[operation] else { return (operation, args) }
        guard case .object(var fields) = args, fields["step"] == nil else { throw BrowserBridgeError.invalidArgument("args") }
        var step: [String: BrowserJSON] = ["kind": .string(commit.kind)]
        for name in commit.fields { step[name] = fields.removeValue(forKey: name) }
        fields["step"] = .object(step)
        return ("browser.commit", .object(fields))
    }

    /// The adapter's code, with the failures told apart that the person can do something about.
    /// The texts are the adapter's and the extension's own. An unknown one keeps its code.
    private static func code(_ error: Swift.Error, everySite: Bool) -> String {
        guard let error = error as? BrowserBridgeError else { return "internal" }
        if case .unavailable("some cookies could not be deleted") = error { return "partly_deleted" }
        guard case .permissionDenied(let reason) = error else { return error.code }
        if reason.hasPrefix("the person declined") { return "declined" }
        if reason.hasSuffix("is turned off in the extension") { return "turned_off" }
        if reason.hasSuffix("permitted in the extension") { return "not_permitted_in_chrome" }
        if reason == "origin is blocked" { return "site_blocked" }
        // Only an extension from before `all_sites` still asks for a list.
        if everySite, reason == "origin not allowed" { return "extension_outdated" }
        // The page changed while the card was open, so the extension dropped the approval.
        if reason == "native consent required" { return "conflict" }
        return reason == "no site is allowed" ? "site_not_allowed" : error.code
    }

    private static func failure(_ code: String) -> [String: Any] { ["error": code] }
}

import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

/// Runs the paired router's Chrome calls through `BrowserBridgeAdapter`, which keeps the
/// site list, task tabs and Stop. Each conversation turn is one browser task: its calls
/// work only while that turn is current, and Stop, a disconnect or a timeout ends
/// browsing for the rest of the turn. `browser.commit` is not offered on this route.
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
        "browser.close": "Close a task tab"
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
        init(turn: String) { self.turn = turn }
    }

    private let adapter: @MainActor () -> BrowserBridgeAdapter
    private let currentTurn: @MainActor () -> String?
    private var active: ActiveTask?
    private var closing: Task<Void, Never>?

    public init(adapter: @escaping @MainActor () -> BrowserBridgeAdapter,
                currentTurn: @escaping @MainActor () -> String?) {
        self.adapter = adapter
        self.currentTurn = currentTurn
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
        if operation == "browser.open", await adapter.needsAllowing(url: args["url"]?.stringValue ?? "") {
            return Self.failure("site_not_allowed")
        }
        await closing?.value
        guard turn == currentTurn() else { return Self.failure("cancelled") }
        let task: ActiveTask
        if let active { task = active } else { task = ActiveTask(turn: turn); active = task }
        guard task.fence.isOpen else { return Self.failure("cancelled") }
        task.callsInFlight += 1
        defer { task.callsInFlight -= 1 }
        do {
            let generation: UInt64
            if let started = task.generation { generation = started } else {
                generation = try await adapter.beginStoppableTask(cogletID: Self.owner, label: "Softmax", taskID: task.id)
                task.generation = generation
            }
            let fence = task.fence
            let result = try await adapter.perform(operation, args: args, cogletID: Self.owner, taskLabel: "Softmax",
                                                   taskID: task.id, unlessStoppedSince: generation,
                                                   authorized: { fence.isOpen })
            // A page read for a finished turn must not reach the router.
            guard fence.isOpen,
                  let object = try JSONSerialization.jsonObject(with: result.serialized()) as? [String: Any] else {
                return Self.failure("cancelled")
            }
            return object
        } catch {
            let code = (error as? BrowserBridgeError)?.code ?? "internal"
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

    private static func failure(_ code: String) -> [String: Any] { ["error": code] }
}

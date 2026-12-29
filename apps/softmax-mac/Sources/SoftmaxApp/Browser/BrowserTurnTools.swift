import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

/// Runs the paired router's Chrome calls through `BrowserBridgeAdapter`, which keeps the
/// site rules, task tabs and Stop. Each conversation turn is one browser task: its calls
/// work only while that turn is current, and Stop, a disconnect or a timeout ends
/// browsing for the rest of the turn. A tab from before the turn joins its task only through
/// `browser.use_open_tab` or `browser.continue_tab` (ADR-0061). `browser.commit` is not offered on this route: four
/// operations below each stand for one kind of commit step, which asks the person every time.
@MainActor
public final class BrowserTurnTools {
    public nonisolated static let owner = "softmax-router"
    /// The router supplies its planner's argument schemas; only names matter here.
    public nonisolated static let operations: [String: String] = [
        "browser.open": "Open a page in a task tab",
        "browser.use_open_tab": "Use the tab the person has in front, only as the first use of Chrome in a turn",
        "browser.continue_tab": "Use a tab that an earlier turn left open",
        "browser.list_tabs": "List the person's own tabs, only before a page was read in a turn",
        "browser.arrange_tabs": "Show, close, reopen, group, pin, mute or move the person's own tabs",
        "browser.snapshot": "Read a task tab's text and controls",
        "browser.extract": "Read a task tab's content in full",
        "browser.media": "Play, pause or adjust a video or sound in a task tab",
        "browser.picture": "Look at one picture on a task tab's page",
        "browser.save_text": "Save text as a new file in Downloads",
        "browser.watch": "Look at a part of a page again later and notify the person",
        "browser.watches": "List or stop what is being watched",
        "browser.print": "Open Chrome's print window for a task tab after the task",
        "browser.load_more": "Scroll a task tab until its list has stopped growing",
        "browser.aloud": "Read a page or a text aloud",
        "browser.query": "Look up parts of a task tab's page by XPath",
        "browser.edit": "Change what a task tab's page shows",
        "browser.kept": "List, switch off or remove the person's kept page edits",
        "browser.batch": "Run steps in a task tab",
        "browser.keep": "Leave a task tab open after the task",
        "browser.close": "Close a task tab",
        "browser.downloads": "List this task's downloads",
        "browser.bookmarks": "Search bookmarks on sites Softmax can use",
        "browser.history": "Search history on sites Softmax can use, approved once per task",
        "browser.cookies": "List a site's cookies without values, approved once per task",
        "browser.start_download": "Download a file, approved each time",
        "browser.add_bookmark": "Add a bookmark, approved each time",
        "browser.delete_cookies": "Delete a site's cookies by name, approved each time",
        "browser.press": "Press a button that sends, buys or deletes, approved each time",
        "browser.add_script": "Run a script on a task tab's page, with its code approved each time",
        "browser.attach_file": "Ask the person for a file, on a card in Chrome, and put it into a file field"
    ]
    /// Offered in the catalog alone: it asks the router to do whole Chrome tasks with its
    /// coglets (ADR-0069). They call the operations above.
    public nonisolated static let task = "browser.task"
    /// The commit step each of these stands for, and the arguments that belong to the step.
    private nonisolated static let commitSteps: [String: (kind: String, fields: [String])] = [
        "browser.start_download": ("download", ["url"]),
        "browser.add_bookmark": ("bookmark", ["url", "title"]),
        "browser.delete_cookies": ("delete_cookies", ["origin", "names"]),
        "browser.press": ("click", ["ref"])
    ]
    /// Operations that exist on this route alone, and what each may be given. The extension
    /// checks the values.
    private nonisolated static let hostOnly: [String: (operation: String, fields: Set<String>)] = [
        "browser.list_tabs": ("task.list_tabs", []),
        "browser.arrange_tabs": ("task.arrange_tabs", ["action", "tab_ids", "name", "color", "place"]),
        "browser.media": ("task.media", ["tab_id", "action", "player", "value"]),
        "browser.picture": ("task.picture", ["tab_id", "ref"]),
        "browser.save_text": ("task.save_text", ["name", "text"]),
        "browser.watch": ("task.watch", ["tab_id", "name", "xpath", "when", "value", "every_min"]),
        "browser.watches": ("task.watches", ["action", "id"]),
        "browser.print": ("task.print", ["tab_id"]),
        "browser.load_more": ("task.load_more", ["tab_id"]),
        "browser.aloud": ("task.aloud", ["action", "tab_id", "text", "lang", "speed"]),
        // The extension's card is where the person chooses the file and approves (ADR-0075).
        "browser.attach_file": ("task.attach_file", ["tab_id", "nav_seq", "ref", "summary"])
    ]
    /// The argument that names a site the person may still have to allow.
    private nonisolated static let siteArgument = [
        "browser.open": "url", "browser.start_download": "url", "browser.add_bookmark": "url",
        "browser.cookies": "origin", "browser.delete_cookies": "origin"
    ]
    /// `browser.press` is only for the coglets. Without them the router can't press such a button.
    public nonisolated static func catalog(wholeTasks: Bool) -> [[String: Any]] {
        var offered = operations
        if wholeTasks { offered[task] = "Do Chrome tasks with the router's coglets" } else { offered["browser.press"] = nil }
        return offered.sorted { $0.key < $1.key }.map {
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
        var launchAttempted = false
        /// What the person said no to. Asking again would only wear them down.
        var declined: Set<String> = []
        /// Set once Chrome has answered with anything a page or site could have written.
        var hasRead = false
        /// Set once that was more than the list of the person's tabs.
        var hasReadPage = false
        var hasListed = false
        /// Set once the extension is to open the print window when the task ends.
        var prints = false
        /// Set when the person cut the turn short.
        var isCancelled = false
        init(turn: String) { self.turn = turn }
    }

    /// The router's picture of an edited tab (ADR-0081). In no catalog, so no model can call it.
    public nonisolated static let lookCapability = "browser.look"

    private let adapter: @MainActor () -> BrowserBridgeAdapter
    private let checksEdits: @MainActor () -> Bool
    private let currentTurn: @MainActor () -> String?
    private let wholeTasks: @MainActor () -> Bool
    /// Starts at most one enabled, non-running browser; false means no suitable browser.
    private let launchBrowser: @MainActor () -> Bool
    private let connectionWait: Duration
    /// Native refusal UI; never a browser operation retry.
    public func recoveryRequest(for turn: String) -> String? {
        request?.turn == turn ? request?.text : nil
    }

    private let blocked: @MainActor (BlockedNotice, String) -> Void
    private var active: ActiveTask?
    private var closing: Task<Void, Never>?
    /// Finished tasks of this app run, oldest first. The extension gives back only tabs that
    /// one of them left open.
    private var earlier: [String] = []
    private static let maxEarlier = 8 // The extension takes no more.
    private struct Request { let text: String, turn: String, restarted: Bool }
    /// What the person last asked for.
    private var request: Request?
    /// What Stop interrupted, for a restart. It has to run as a new turn, so that every approval
    /// is asked for again. Kept until a task begins, so a restart that never got to Chrome can be
    /// tried again and an old request can never restart in place of a newer one.
    public private(set) var stoppedRequest: String?

    public init(adapter: @escaping @MainActor () -> BrowserBridgeAdapter,
                currentTurn: @escaping @MainActor () -> String?,
                wholeTasks: @escaping @MainActor () -> Bool,
                launchBrowser: @escaping @MainActor () -> Bool = { false },
                connectionWait: Duration = .seconds(3),
<<<<<<< a513671b41866057b191a5fbb8dcaaa331762a8e
                checksEdits: @escaping @MainActor () -> Bool = { true }) {
        self.checksEdits = checksEdits
=======
                blocked: @escaping @MainActor (BlockedNotice, String) -> Void = { _, _ in }) {
        self.blocked = blocked
>>>>>>> 807839282206ca75f4e2485a7f2158cdbedb8db0
        self.launchBrowser = launchBrowser
        self.connectionWait = min(connectionWait, .seconds(3))
        self.adapter = adapter
        self.wholeTasks = wholeTasks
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

    /// Call when the person cancels a turn or starts another before it is over, ahead of
    /// `turnChanged`. What was to happen at the end then doesn't.
    public func turnCancelled() {
        active?.isCancelled = true
    }

    /// Call whenever the conversation's turn changes. Ends the browser task of any other turn.
    public func turnChanged() {
        guard let task = active, task.turn != currentTurn() else { return }
        active = nil
        task.fence.close()
        if task.generation != nil { earlier = Array((earlier + [task.id]).suffix(Self.maxEarlier)) }
        let adapter = adapter(), interrupted = task.callsInFlight > 0 || task.isCancelled && task.prints, previous = closing
        closing = Task {
            await previous?.value
            if interrupted { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
            await adapter.endTask(cogletID: Self.owner, taskID: task.id)
        }
    }

    public func perform(_ operation: String, _ arguments: [String: Any], turn: String?,
                        taskBegan: @MainActor () -> Void = {},
                        eligible: @MainActor () -> Bool = { true }) async -> [String: Any] {
        guard Self.operations[operation] != nil else { return Self.failure("unsupported") }
        // The router may not have heard yet that the person turned this off.
        guard operation != "browser.press" || wholeTasks() else { return Self.failure("press_off") }
        guard let turn, turn == currentTurn() else { return Self.failure("cancelled") }
        guard JSONSerialization.isValidJSONObject(arguments),
              let data = try? JSONSerialization.data(withJSONObject: arguments),
              let args = try? BrowserJSON.parse(data, maxBytes: BrowserLimits.maxResultBytes) else {
            return Self.failure("invalid_argument")
        }
        let adapter = adapter()
        if await !adapter.isConnected {
            guard operation == "browser.open" else { return Self.failure("not_connected") }
            // Nothing is started for an address that would be refused anyway.
            guard await adapter.mayOpen(args) else { return Self.failure("not_connected") }
            guard turn == currentTurn(), eligible(), !Task.isCancelled else { return Self.failure("cancelled") }
            let task: ActiveTask
            if let active { task = active } else { task = ActiveTask(turn: turn); active = task }
            guard task.turn == turn, task.fence.isOpen, !task.isCancelled else { return Self.failure("cancelled") }
            // A call made while this one waits gets not_connected: two calls that resumed together
            // would both begin the task.
            guard !task.launchAttempted else { return Self.failure("not_connected") }
            task.launchAttempted = true
            guard launchBrowser() else { return Self.failure("not_connected") }
            // Only startup is waited for, never a browser operation retried. The three-second cap
            // is separate from the adapter's reply timeout and the router's 75-second browser
            // reply limit.
            let deadline = ContinuousClock.now.advanced(by: connectionWait)
            var connected = await adapter.isConnected
            while !connected, !Task.isCancelled, task.fence.isOpen, !task.isCancelled,
                  currentTurn() == turn, ContinuousClock.now < deadline {
                try? await Task.sleep(for: .milliseconds(20))
                connected = await adapter.isConnected
            }
            guard turn == currentTurn(), task.fence.isOpen, !task.isCancelled,
                  eligible(), !Task.isCancelled else { return Self.failure("cancelled") }
            guard connected else { return Self.failure("not_connected") }
        }
        if let site = Self.siteArgument[operation], await adapter.needsAllowing(url: args[site]?.stringValue ?? "") {
            return Self.failure("site_not_allowed")
        }
        await closing?.value
        guard turn == currentTurn(), eligible(), !Task.isCancelled else { return Self.failure("cancelled") }
        let task: ActiveTask
        if let active { task = active } else { task = ActiveTask(turn: turn); active = task }
        guard task.fence.isOpen else { return Self.failure("cancelled") }
        // A task that a startup made has not begun either: it too replaces what Stop interrupted.
        if task.generation == nil { stoppedRequest = nil }
        guard !task.declined.contains(operation) else { return Self.failure("declined") }
        let joins = operation == "browser.use_open_tab" || operation == "browser.continue_tab"
        if joins {
            let allowed = operation == "browser.continue_tab" ? ["tab_id"] : []
            guard arguments.keys.allSatisfy(allowed.contains),
                  args["tab_id"].map({ ($0.intValue ?? -1) >= 0 }) ?? true else { return Self.failure("invalid_argument") }
            // A page that was read could be steering the router towards the person's own tab.
            // For the same reason, `openedOnly` below then leaves those out of the earlier tabs.
            if operation == "browser.use_open_tab", task.hasRead { return Self.failure("after_page") }
            if operation == "browser.continue_tab", earlier.isEmpty { return Self.failure("not_found") }
        }
        let tidies = operation == "browser.list_tabs" || operation == "browser.arrange_tabs"
        let hostOnly = Self.hostOnly[operation]
        if let hostOnly, !arguments.keys.allSatisfy(hostOnly.fields.contains) { return Self.failure("invalid_argument") }
        if tidies {
            // As above: a page that was read could be asking to see or close the person's tabs.
            if task.hasReadPage { return Self.failure("after_page") }
            // Tabs are named by the list from this turn. Only reopening needs no names.
            if operation == "browser.arrange_tabs", !task.hasListed, args["action"]?.stringValue != "reopen" { return Self.failure("not_listed") }
        }
        task.callsInFlight += 1
        defer { task.callsInFlight -= 1 }
        do {
            let generation: UInt64
            if let started = task.generation { generation = started } else {
                generation = try await adapter.beginStoppableTask(cogletID: Self.owner, label: "Softmax", taskID: task.id,
                                                                   canRestart: request?.turn == task.turn)
                task.generation = generation
                taskBegan()
            }
            guard eligible(), turn == currentTurn(), task.fence.isOpen, !Task.isCancelled else {
                return Self.failure("cancelled")
            }
            let fence = task.fence
            let result: BrowserJSON
            if joins {
                result = try await adapter.join(earlierTasks: operation == "browser.continue_tab" ? earlier : nil, tabID: args["tab_id"],
                                                openedOnly: task.hasRead,
                                                cogletID: Self.owner, taskLabel: "Softmax", taskID: task.id,
                                                unlessStoppedSince: generation, authorized: { fence.isOpen })
            } else if let hostOnly {
                result = try await adapter.hostOnly(hostOnly.operation, args: args, cogletID: Self.owner, taskLabel: "Softmax",
                                                    taskID: task.id, unlessStoppedSince: generation, authorized: { fence.isOpen })
                if operation == "browser.list_tabs" { task.hasListed = true }
                if operation == "browser.print" { task.prints = true }
            } else if operation == "browser.add_script" {
                result = try await adapter.addScript(args, cogletID: Self.owner, taskLabel: "Softmax", taskID: task.id,
                                                     unlessStoppedSince: generation, authorized: { fence.isOpen })
            } else {
                let call = try Self.adapterCall(operation, args)
                result = try await adapter.perform(call.operation, args: call.args, cogletID: Self.owner, taskLabel: "Softmax",
                                                   taskID: task.id, unlessStoppedSince: generation,
                                                   authorized: { fence.isOpen })
            }
            // These answer without any words of a page.
            if !["browser.keep", "browser.close", "browser.save_text", "browser.print", "browser.aloud", "browser.load_more"].contains(operation) {
                task.hasRead = true
                if !tidies { task.hasReadPage = true }
            }
            // A page read for a finished turn must not reach the router.
            guard fence.isOpen,
                  let object = try JSONSerialization.jsonObject(with: result.serialized()) as? [String: Any] else {
                return Self.failure("cancelled")
            }
            return object
        } catch {
            let code = Self.code(error, everySite: await adapter.allowsEverySite, joins: joins || tidies || ["browser.save_text", "browser.watches", "browser.kept"].contains(operation),
                                       opens: operation == "browser.open")
            if code == "declined" { task.declined.insert(operation) }
            if code == "extension_off", turn == currentTurn(), eligible(), task.fence.isOpen, !task.isCancelled, !Task.isCancelled { blocked(.extensionOff, turn) }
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

    /// One small picture of a tab in this turn's task, for the model to check an edit (ADR-0081).
    /// It starts no task, stores nothing, and a failure ends nothing. Password, payment and
    /// sensitive pages are pictured like any other: the person decided that.
    public func look(_ arguments: [String: Any], turn: String?) async -> [String: Any] {
        guard checksEdits() else { return Self.failure("turned_off") }
        guard let turn, turn == currentTurn(), let task = active, task.turn == turn, task.fence.isOpen,
              !task.isCancelled, let generation = task.generation else { return Self.failure("cancelled") }
        guard arguments.keys.allSatisfy({ $0 == "tab_id" || $0 == "nav_seq" }), let tab = arguments["tab_id"] as? Int, tab >= 0,
              let nav = arguments["nav_seq"] as? Int, nav >= 0 else {
            return Self.failure("invalid_argument")
        }
        task.callsInFlight += 1
        defer { task.callsInFlight -= 1 }
        let adapter = adapter(), fence = task.fence
        do {
            let result = try await adapter.hostOnly("task.look", args: .object(["tab_id": .int(Int64(tab)), "nav_seq": .int(Int64(nav))]),
                                                    cogletID: Self.owner, taskLabel: "Softmax", taskID: task.id,
                                                    unlessStoppedSince: generation, authorized: { fence.isOpen })
            guard result["tab_id"] == .int(Int64(tab)),
                  let url = result["url"]?.stringValue, await adapter.mayPicture(url: url),
                  let data = result["data"]?.stringValue else { return Self.failure("permission_denied") }
            // The policy actor hop can overlap Stop, turn replacement or the off-switch.
            // Recheck on MainActor after the final suspension, immediately before release.
            guard fence.isOpen, !task.isCancelled, turn == currentTurn(), checksEdits() else { return Self.failure("cancelled") }
            task.hasRead = true
            task.hasReadPage = true
            return ["tab_id": tab, "data": data]
        } catch {
            return Self.failure(Self.code(error, everySite: await adapter.allowsEverySite, joins: false, opens: false))
        }
    }

    /// One app-owned page scroll. Admission belongs to ShellModel; every answer here is
    /// terminal, including uncertainty after dispatch. Never retry or route it to a model.
    public func scroll(dy: Int, turn: String, eligible: @MainActor () -> Bool,
                       milestone: @MainActor (String, String) -> Void = { _, _ in }) async -> String {
        guard [-600, 600].contains(dy), eligible(), turn == currentTurn() else { return "cancelled" }
        let page = await perform("browser.use_open_tab", [:], turn: turn,
                                 taskBegan: { milestone("task_begin_ack", "returned") }, eligible: eligible)
        if let error = page["error"] as? String { return error }
        milestone("join_ack", "returned")
        guard eligible(), turn == currentTurn(),
              let tab = page["tab_id"] as? Int, tab >= 0,
              let nav = page["nav_seq"] as? Int, nav >= 0 else { return "uncertain" }
        milestone("batch_invoked", "pending")
        let result = await perform("browser.batch", ["tab_id": tab, "nav_seq": nav,
            "steps": [["kind": "scroll", "dy_px": dy]]], turn: turn, eligible: eligible)
        milestone("batch_returned", result["error"] == nil ? "returned" : "failed")
        if let error = result["error"] as? String { return error }
        // A response is not evidence that any pixels moved (boundaries can be a no-op).
        guard result["tab_id"] as? Int == tab, let returnedNav = result["nav_seq"] as? Int,
              returnedNav == nav else { return "uncertain" }
        return "returned"
    }

    /// One app-owned temporary edit, using the same join, policy, navigation and Stop
    /// checks as model-driven edits. Every dispatched result is terminal: never retry.
    public func pageEdit(_ edit: [String: Any], turn: String,
                         eligible: @MainActor () -> Bool,
                         milestone: @MainActor (String, String) -> Void = { _, _ in }) async -> String {
        guard eligible(), turn == currentTurn() else { return "cancelled" }
        let page = await perform("browser.use_open_tab", [:], turn: turn,
                                 taskBegan: { milestone("task_begin_ack", "returned") }, eligible: eligible)
        if let error = page["error"] as? String { return error }
        milestone("join_ack", "returned")
        guard eligible(), turn == currentTurn(),
              let tab = page["tab_id"] as? Int, tab >= 0,
              let nav = page["nav_seq"] as? Int, nav >= 0 else { return "uncertain" }
        milestone("edit_invoked", "pending")
        let result = await perform("browser.edit", ["tab_id": tab, "nav_seq": nav, "edits": [edit]],
                                   turn: turn, eligible: eligible)
        milestone("edit_returned", result["error"] == nil ? "returned" : "failed")
        if let error = result["error"] as? String { return error }
        guard result["tab_id"] as? Int == tab, result["nav_seq"] as? Int == nav,
              result["stop"] as? String == "done", result["completed"] as? Int == 1,
              let changed = result["changed"] as? Int, (0...65536).contains(changed) else { return "uncertain" }
        return changed > 0 ? "changed" : "unchanged"
    }

    /// One app-owned click, check or typing on a control the person named. `plan` picks the one
    /// step from a snapshot and `confirms` (nil for a click) reads the state afterwards.
    /// "hand_over" means that no input was sent, so the request may go to the model. Every
    /// answer after the batch is terminal: never retry or hand it over.
    public func pageAction(named name: String, turn: String,
                           eligible: @MainActor () -> Bool,
                           plan: ([String: Any]) -> [[String: Any]]?,
                           confirms: (([String: Any], String) -> Bool?)? = nil,
                           milestone: @MainActor (String, String) -> Void = { _, _ in }) async -> String {
        guard eligible(), turn == currentTurn() else { return "cancelled" }
        var page = await perform("browser.use_open_tab", [:], turn: turn,
                                 taskBegan: { milestone("task_begin_ack", "returned") }, eligible: eligible)
        if let error = page["error"] as? String { return error == "cancelled" ? error : "hand_over" }
        milestone("join_ack", "returned")
        guard let tab = page["tab_id"] as? Int, tab >= 0,
              let nav = page["nav_seq"] as? Int, nav >= 0 else { return "hand_over" }
        let snapshot: [String: Any] = ["tab_id": tab, "query": name, "max_nodes": 512]
        if page["truncated"] as? Bool != false {
            page = await perform("browser.snapshot", snapshot, turn: turn, eligible: eligible)
            if let error = page["error"] as? String { return error == "cancelled" ? error : "hand_over" }
            guard page["tab_id"] as? Int == tab, page["nav_seq"] as? Int == nav else { return "hand_over" }
        }
        guard eligible(), turn == currentTurn() else { return "cancelled" }
        guard let steps = plan(page) else { return "hand_over" }
        guard let step = steps.first else { return "unchanged" }
        guard steps.count == 1, let ref = step["ref"] as? String else { return "hand_over" }
        milestone("batch_invoked", "pending")
        let result = await perform("browser.batch", ["tab_id": tab, "nav_seq": nav, "steps": steps],
                                   turn: turn, eligible: eligible)
        milestone("batch_returned", result["error"] == nil ? "returned" : "failed")
        if let error = result["error"] as? String { return error }
        guard result["tab_id"] as? Int == tab, result["completed"] as? Int == 1,
              let stop = result["stop"] as? String else { return "uncertain" }
        // A click may leave the page. A box or a field has to show its new state on this one.
        guard let confirms else { return ["done", "navigated"].contains(stop) ? "returned" : "uncertain" }
        guard stop == "done", result["nav_seq"] as? Int == nav else { return "uncertain" }
        var shown = (result["snapshot"] as? [String: Any]).flatMap { confirms($0, ref) }
        if shown == nil {
            let after = await perform("browser.snapshot", snapshot, turn: turn, eligible: eligible)
            if after["nav_seq"] as? Int == nav { shown = confirms(after, ref) }
        }
        return shown == true ? "changed" : "uncertain"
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
    private static func code(_ error: Swift.Error, everySite: Bool, joins: Bool, opens: Bool) -> String {
        guard let error = error as? BrowserBridgeError else { return "internal" }
        if case .unavailable("some cookies could not be deleted") = error { return "partly_deleted" }
        if case .unsupported(BrowserBridgeAdapter.cannotJoin) = error { return "extension_outdated" }
        if case .unsupported(BrowserBridgeAdapter.noScripts) = error { return "extension_outdated" }
        // The extension's answer to an operation that it does not know yet.
        if case .unsupported("unknown browser operation") = error { return "extension_outdated" }
        guard case .permissionDenied(let reason) = error else { return error.code }
        // Chrome's own pages and its store, which no extension can read. After a step the same words
        // can mean that it ran and led to such a page, so there the code stays.
        if joins || opens, reason == "disallowed URL" { return "not_a_web_page" }
        if joins {
            if reason == "tab is not part of this task" { return "extension_outdated" }
            if reason == "origin not allowed", !everySite { return "site_not_allowed" }
        }
        if reason.hasPrefix("the person declined") { return "declined" }
        // The whole-extension switch is not one of its optional permissions.
        if reason == "Softmax is turned off in the extension" { return "extension_off" }
        let disabled = ["bookmarks": "bookmarks_off", "history": "history_off", "cookies": "cookies_off", "adding scripts": "scripts_off"]
        for (name, code) in disabled where reason == "\(name) is turned off in the extension" { return code }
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

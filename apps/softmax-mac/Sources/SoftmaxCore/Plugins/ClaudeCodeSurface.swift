import Foundation

/// A folder the user approved for Claude Code in Settings -> Plugins. Callers address it by
/// `name`; the path never leaves the Mac.
public struct ClaudeCodeFolder: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public var name: String
    public var path: String
    /// Off: Claude Code may only do what the folder's own settings already allow.
    /// On: it may also edit files in the folder without asking (`acceptEdits`).
    public var allowsEdits: Bool
    /// The conversation the next message continues, if any.
    public var sessionID: String?

    public init(id: String = UUID().uuidString, name: String, path: String,
                allowsEdits: Bool = false, sessionID: String? = nil) {
        self.id = id; self.name = name; self.path = path
        self.allowsEdits = allowsEdits; self.sessionID = sessionID
    }
}

/// Approved folders, kept in `UserDefaults`. Nothing is approved until the user picks it.
public struct ClaudeCodeFolderStore {
    public static let defaultsKey = "plugins.claude-code.folders"
    public static let maxFolders = 32
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    public func load() -> [ClaudeCodeFolder] {
        guard let data = defaults.data(forKey: Self.defaultsKey),
              let list = try? JSONDecoder().decode([ClaudeCodeFolder].self, from: data) else { return [] }
        return Self.valid(list)
    }

    public func save(_ folders: [ClaudeCodeFolder]) {
        guard let data = try? JSONEncoder().encode(Self.valid(folders)) else { return }
        defaults.set(data, forKey: Self.defaultsKey)
    }

    /// Drops relative paths, empty or over-long names, and names that only differ by case.
    static func valid(_ folders: [ClaudeCodeFolder]) -> [ClaudeCodeFolder] {
        var seen: Set<String> = []
        return Array(folders.filter {
            $0.path.hasPrefix("/") && !$0.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && $0.name.utf8.count <= AgentToolArguments.maxNameBytes && seen.insert($0.name.lowercased()).inserted
        }.prefix(maxFolders))
    }
}

/// One message to Claude Code, run in its folder.
public struct ClaudeCodeInvocation: Equatable, Sendable {
    public let folderPath: String
    public let text: String
    public let sessionID: String
    public let resumes: Bool
    public let allowsEdits: Bool

    /// The message is not here: it goes over stdin, so it never shows in a process list and
    /// can never be read as a flag. Anything that would prompt is denied, never bypassed.
    public var arguments: [String] {
        ["-p", "--output-format", "json", "--permission-mode", allowsEdits ? "acceptEdits" : "manual",
         "--permission-prompts", "none", resumes ? "--resume" : "--session-id", sessionID]
    }
}

public struct ClaudeCodeExit: Equatable, Sendable {
    public let status: Int32
    public let output: Data
    public let errorOutput: String
    public init(status: Int32, output: Data, errorOutput: String = "") {
        self.status = status; self.output = output; self.errorOutput = errorOutput
    }
}

@MainActor public protocol ClaudeCodeProcess: AnyObject { func terminate() }

/// Seam over the `claude` command line.
@MainActor public protocol ClaudeCodeRunning: AnyObject {
    var isAvailable: Bool { get }
    /// `onExit` is called exactly once after a successful return, never before it.
    func start(_ invocation: ClaudeCodeInvocation,
               onExit: @escaping @MainActor (ClaudeCodeExit) -> Void) throws -> any ClaudeCodeProcess
}

/// What `claude -p --output-format json` reported.
struct ClaudeCodeReply: Equatable {
    let text: String
    let isError: Bool
    let sessionID: String?
    let deniedTools: [String]

    /// Nil when there is no result object. With verbose output on, the object is the last
    /// `result` in an array.
    static func parse(_ data: Data) -> ClaudeCodeReply? {
        let json = try? JSONSerialization.jsonObject(with: data)
        let found = json as? [String: Any] ?? (json as? [[String: Any]])?.last { $0["type"] as? String == "result" }
        guard let found, found["type"] as? String == "result" else { return nil }
        var denied: [String] = []
        for entry in found["permission_denials"] as? [[String: Any]] ?? [] {
            if let name = entry["tool_name"] as? String, !denied.contains(name) { denied.append(name) }
        }
        return ClaudeCodeReply(text: found["result"] as? String ?? "", isError: found["is_error"] as? Bool ?? true,
                               sessionID: (found["session_id"] as? String).flatMap { UUID(uuidString: $0) == nil ? nil : $0 },
                               deniedTools: Array(denied.prefix(10)))
    }
}

/// Claude Code on this Mac, as a surface: messages go in with `send`, and the reply is read with
/// `result`. Requests live in memory and are never resent, so a relaunch forgets them.
/// See docs/design/softmax-mac-plugins.md ("Claude Code").
@MainActor public final class ClaudeCodeSurface: ObservableObject, SoftmaxPlugin {
    public nonisolated static let pluginID = "claude-code"
    public nonisolated static let descriptor = PluginDescriptor(
        id: ClaudeCodeSurface.pluginID, name: "Claude Code",
        summary: "Let Babybear send messages to Claude Code in folders you choose on this Mac.",
        kinds: [.surface], enabledByDefault: false)
    public var descriptor: PluginDescriptor { Self.descriptor }

    public static let maxTextBytes = 8192
    public static let maxReplyBytes = 8192
    public static let maxRunning = 3

    public enum Status: String, Sendable { case running, cancelling, finished, failed, cancelled, timedOut = "timed_out" }

    /// The latest request for one folder.
    public struct Request: Equatable, Sendable {
        public let id: String
        public internal(set) var status: Status = .running
        public internal(set) var text = ""
        public internal(set) var truncated = false
        public internal(set) var deniedTools: [String] = []
        public var isActive: Bool { status == .running || status == .cancelling }
    }

    private struct Run { let process: any ClaudeCodeProcess; let deadline: Task<Void, Never>; var stoppedAs: Status? }

    @Published public private(set) var folders: [ClaudeCodeFolder]
    /// Keyed by folder id.
    @Published public private(set) var requests: [String: Request] = [:]
    private var runs: [String: Run] = [:]
    private let runner: any ClaudeCodeRunning
    private let store: ClaudeCodeFolderStore
    private let timeout: Duration

    public init(runner: any ClaudeCodeRunning, store: ClaudeCodeFolderStore = ClaudeCodeFolderStore(),
                timeout: Duration = .seconds(30 * 60)) {
        self.runner = runner; self.store = store; self.timeout = timeout
        folders = store.load()
    }

    public var isAvailable: Bool { runner.isAvailable }
    public func activate() {}
    /// Turning the plugin off, or quitting, stops everything it started.
    public func deactivate() { for id in Array(runs.keys) { stop(id, as: .cancelled) } }

    // MARK: folders (Settings only; no tool reaches these)

    /// Approves a folder under a name no other folder has. Returns false if nothing was added.
    @discardableResult public func addFolder(_ url: URL) -> Bool {
        let path = url.standardizedFileURL.path
        guard !folders.contains(where: { $0.path == path }) else { return false }
        let base = url.lastPathComponent
        let taken = Set(folders.map { $0.name.lowercased() })
        let name = ([base] + (2...(ClaudeCodeFolderStore.maxFolders + 1)).map { "\(base) \($0)" })
            .first { !taken.contains($0.lowercased()) } ?? base
        let count = folders.count
        update(folders + [ClaudeCodeFolder(name: name, path: path)])
        return folders.count > count
    }

    public func removeFolder(id: String) {
        stop(id, as: .cancelled)
        update(folders.filter { $0.id != id })
        requests[id] = nil
    }

    public func setAllowsEdits(_ allowed: Bool, id: String) {
        update(folders.map { var folder = $0; if folder.id == id { folder.allowsEdits = allowed }; return folder })
    }

    private func setSession(_ sessionID: String?, id: String) {
        update(folders.map { var folder = $0; if folder.id == id { folder.sessionID = sessionID }; return folder })
    }

    private func update(_ next: [ClaudeCodeFolder]) { store.save(next); folders = store.load() }

    // MARK: tools

    private func folder(named name: String) -> ClaudeCodeFolder? {
        folders.first { $0.name.lowercased() == name.lowercased() }
    }
    private var unknown: [String: Any] { ["error": "Unknown", "known": folders.map(\.name)] }

    func list() -> [String: Any] {
        ["folders": folders.map { folder -> [String: Any] in
            ["name": folder.name, "status": requests[folder.id]?.status.rawValue ?? "idle",
             "has_conversation": folder.sessionID != nil, "can_edit": folder.allowsEdits]
        }]
    }

    /// Starts one message and returns at once. A folder runs one message at a time.
    func send(folder name: String, text: String, startsNew: Bool) -> [String: Any] {
        guard let folder = folder(named: name) else { return unknown }
        guard runs[folder.id] == nil, runs.count < Self.maxRunning else { return ["error": "Busy", "folder": folder.name] }
        let resumed = startsNew ? nil : folder.sessionID
        let sessionID = resumed ?? UUID().uuidString.lowercased()
        let request = Request(id: UUID().uuidString.lowercased())
        let invocation = ClaudeCodeInvocation(folderPath: folder.path, text: text, sessionID: sessionID,
                                              resumes: resumed != nil, allowsEdits: folder.allowsEdits)
        guard let process = try? runner.start(invocation, onExit: { [weak self] exit in
            self?.finished(folder.id, sessionID: sessionID, exit)
        }) else { return ["error": "Unavailable"] }
        let deadline = Task { [weak self, timeout] in
            do { try await Task.sleep(for: timeout) } catch { return }
            self?.stop(folder.id, as: .timedOut)
        }
        runs[folder.id] = Run(process: process, deadline: deadline)
        requests[folder.id] = request
        return ["request_id": request.id, "folder": folder.name, "status": "started", "continued": resumed != nil]
    }

    func result(folder name: String) -> [String: Any] {
        guard let folder = folder(named: name) else { return unknown }
        guard let request = requests[folder.id] else { return ["folder": folder.name, "status": "idle"] }
        var out: [String: Any] = ["request_id": request.id, "folder": folder.name, "status": request.status.rawValue]
        if !request.isActive {
            out["text"] = request.text; out["truncated"] = request.truncated; out["denied_tools"] = request.deniedTools
        }
        return out
    }

    func cancel(folder name: String) -> [String: Any] {
        guard let folder = folder(named: name) else { return unknown }
        guard runs[folder.id] != nil else { return ["folder": folder.name, "cancelled": false] }
        stop(folder.id, as: .cancelled)
        return ["folder": folder.name, "cancelled": true]
    }

    // MARK: lifecycle

    /// The request keeps its folder busy until the process has really gone.
    private func stop(_ id: String, as reason: Status) {
        guard var run = runs[id], run.stoppedAs == nil else { return }
        run.stoppedAs = reason; runs[id] = run
        requests[id]?.status = .cancelling
        run.process.terminate()
    }

    private func finished(_ id: String, sessionID: String, _ exit: ClaudeCodeExit) {
        guard let run = runs.removeValue(forKey: id) else { return }
        run.deadline.cancel()
        let reply = ClaudeCodeReply.parse(exit.output)
        // A conversation Claude Code no longer has would otherwise fail every later message.
        let lost = reply == nil && exit.errorOutput.contains("No conversation found")
        let ran = reply != nil || run.stoppedAs != nil
        if lost { setSession(nil, id: id) } else if ran { setSession(reply?.sessionID ?? sessionID, id: id) }
        guard var request = requests[id] else { return }
        let text = reply?.text ?? exit.errorOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        request.text = Self.bounded(text)
        request.truncated = request.text.utf8.count < text.utf8.count
        request.deniedTools = reply?.deniedTools ?? []
        request.status = run.stoppedAs ?? (exit.status == 0 && reply?.isError == false ? .finished : .failed)
        requests[id] = request
    }

    static func bounded(_ text: String) -> String {
        var used = 0
        return String(text.prefix { used += $0.utf8.count; return used <= maxReplyBytes })
    }
}

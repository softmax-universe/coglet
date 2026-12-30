import Foundation

/// What a search for a file name turned up, before it is checked.
public struct FileSearchHits: Sendable {
    public let paths: [String]
    /// Names of the folders that macOS keeps closed to this app.
    public let closed: [String]
    public init(paths: [String], closed: [String] = []) { self.paths = paths; self.closed = closed }
}

/// Seam over Spotlight. The `NSMetadataQuery` binding lives only in the app target.
@MainActor public protocol FileSearching: AnyObject {
    /// Paths of items whose file name holds `name`, inside `folders`, newest first. It stops when cancelled.
    func search(name: String, folders: [URL]) async throws -> FileSearchHits
}

/// The `files.find` agent tool: finds files by name. It never opens a file or reads what is in one.
@MainActor public final class FileFindCore {
    public nonisolated static let pluginID = "files"
    public nonisolated static let findTool = "files.find"
    public nonisolated static let maxQueryBytes = 200
    public nonisolated static let maxResults = 20
    nonisolated static let maxCandidates = 1000
    /// The folders `SafeWorkspaceFileOpener` allows, so that what is found can be opened.
    public nonisolated static let folders = ["Desktop", "Documents", "Downloads", "Pictures"]
    public nonisolated static let descriptor = PluginDescriptor(
        id: FileFindCore.pluginID, name: "Find files",
        summary: "Find files by name in Desktop, Documents, Downloads and Pictures. Names and folders go to the model that answers. File contents are not read.",
        kinds: [.adapter], enabledByDefault: false)

    private let searcher: FileSearching
    private let home: URL
    private let timeout: Duration
    private let timeZone: TimeZone

    public init(searcher: FileSearching, home: URL = FileManager.default.homeDirectoryForCurrentUser,
                timeout: Duration = .seconds(5), timeZone: TimeZone = .current) {
        self.searcher = searcher; self.home = home; self.timeout = timeout; self.timeZone = timeZone
    }

    private enum Outcome: Sendable { case found(FileSearchHits, [Found]), failed, timedOut }

    // Injectable admission seam for held filesystem validation tests. Disk work never runs on the main actor.
    var validate: @Sendable ([String], URL) async -> [Found] = { paths, home in
        await Task.detached(priority: .userInitiated) { FileFindCore.admitted(paths, home: home) }.value
    }

    /// Throws before anything is searched. Every other failure is data.
    public func find(_ args: [String: Any]) async throws -> [String: Any] {
        let raw = try AgentToolArguments.strings(args, required: ["query": Self.maxQueryBytes])["query"] ?? ""
        let query = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let home = self.home.standardizedFileURL
        let hits: FileSearchHits
        let files: [Found]
        switch await search(query, in: Self.folders.map { home.appendingPathComponent($0, isDirectory: true) }) {
        case .found(let found, let admitted): hits = found; files = admitted
        case .failed: return ["error": "Unavailable"]
        case .timedOut:
            return ["error": "TimedOut", "note": "The search took too long. If macOS is asking for access to a folder, answer it and ask again."]
        }
        let closed = Self.folders.filter { hits.closed.contains($0) }
        if closed.count == Self.folders.count { return ["error": "NotAllowed"] }
        let paths = hits.paths
        let time = LocalTime(timeZone: timeZone)
        var answer: [String: Any] = [
            "files": files.prefix(Self.maxResults).map {
                ["untrusted_name": $0.name, "untrusted_folder": $0.folder, "modified": time.string($0.modified)]
            },
            "more": files.count > Self.maxResults || paths.count >= Self.maxCandidates
        ]
        if !closed.isEmpty { answer["not_searched"] = closed }
        return answer
    }

    /// Bounds Spotlight and filesystem admission together, without awaiting a stalled worker at timeout.
    private func search(_ query: String, in folders: [URL]) async -> Outcome {
        let (outcomes, done) = AsyncStream.makeStream(of: Outcome.self, bufferingPolicy: .bufferingOldest(1))
        let searcher = self.searcher, timeout = self.timeout, validate = self.validate, home = self.home
        let search = Task { @MainActor in
            do {
                let hits = try await searcher.search(name: query, folders: folders)
                guard !Task.isCancelled else { return }
                let files = await validate(hits.paths, home)
                guard !Task.isCancelled else { return }
                done.yield(.found(hits, files))
            }
            catch { done.yield(.failed) }
        }
        let timer = Task {
            try? await Task.sleep(for: timeout)
            if !Task.isCancelled { done.yield(.timedOut) }
        }
        defer { search.cancel(); timer.cancel(); done.finish() }
        for await outcome in outcomes { return outcome }
        return .failed // The caller was cancelled.
    }

    struct Found: Sendable { let name: String, folder: String, modified: Date }

    /// The files among `paths` that may be named, newest first: inside the four folders also after
    /// following links, not hidden, not inside a package.
    nonisolated static func admitted(_ paths: [String], home: URL) -> [Found] {
        let home = home.resolvingSymlinksInPath().standardizedFileURL
        let depth = home.pathComponents.count
        var seen = Set<String>()
        var found: [Found] = []
        for path in paths.prefix(maxCandidates) {
            guard !Task.isCancelled else { break }
            let url = URL(fileURLWithPath: path).resolvingSymlinksInPath().standardizedFileURL
            guard url.path.hasPrefix(home.path + "/"), seen.insert(url.path).inserted else { continue }
            let parts = Array(url.pathComponents.dropFirst(depth))
            guard parts.count > 1, folders.contains(parts[0]), !parts.contains(where: { $0.hasPrefix(".") }),
                  // A line break or other control character would not survive being repeated.
                  !url.path.unicodeScalars.contains(where: {
                      $0.properties.generalCategory == .control || CharacterSet.newlines.contains($0)
                  }),
                  parts.joined(separator: "/").utf8.count <= 512,
                  let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .isPackageKey, .isHiddenKey, .contentModificationDateKey]),
                  values.isHidden != true, values.isDirectory != true || values.isPackage == true,
                  let modified = values.contentModificationDate else { continue }
            var parent = home.appendingPathComponent(parts[0], isDirectory: true)
            let closedParent = parts.dropFirst().dropLast().contains { part in
                parent.appendPathComponent(part, isDirectory: true)
                let values = try? parent.resourceValues(forKeys: [.isPackageKey, .isHiddenKey])
                return values == nil || values?.isPackage == true || values?.isHidden == true
            }
            guard !closedParent else { continue }
            found.append(Found(name: parts[parts.count - 1], folder: parts.dropLast().joined(separator: "/"), modified: modified))
        }
        return found.sorted { $0.modified > $1.modified }
    }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: Self.pluginID, tools: [
            PluginTool(
                name: Self.findTool,
                description: "Find files on this Mac whose name contains the query, in Desktop, Documents, Downloads and Pictures, newest first. It reads no file contents. Give a word or part of the name. Answer with the name and folder of what matters: the person can ask in their next message to open one, at ~/<folder>/<name>.",
                properties: ["query": PluginTool.string(Self.maxQueryBytes)], required: ["query"],
                perform: { try await self.find($0) })
        ])
    }
}

import Foundation
import SoftmaxCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// `fs.*`: the person's files. Offered only while the Files switch is on. All work runs off the main actor.
@MainActor final class FilesystemPlugin: ComputerExecuting {
    typealias Trash = @Sendable (URL) throws -> Void
    private let trash: Trash
    private let searchLimit: Duration

    init(searchLimit: Duration = .seconds(20), trash: @escaping Trash = { url in
        #if canImport(Darwin)
        try FileManager.default.trashItem(at: url, resultingItemURL: nil)
        #else
        throw CocoaError(.featureUnsupported)
        #endif
    }) { self.searchLimit = searchLimit; self.trash = trash }

    func execute(_ call: ComputerCall) async -> ComputerReply {
        let trash = trash, searchLimit = searchLimit
        return await offMain { stop in
            do { return try FileWork(stop: stop, trash: trash, searchLimit: searchLimit).perform(call) }
            catch let failure as FileWork.Failure { return .error(failure.code, failure.note) }
            catch { return FileWork.explain(error) }
        }
    }
}

private struct FileWork {
    struct Failure: Error {
        let code: String, note: String
        init(_ code: String, _ note: String) { self.code = code; self.note = note }
    }
    struct Entry { let path: String, name: String, info: stat }

    static let maximumReadBytes = 32 * 1_048_576
    static let maximumEditBytes = 8 * 1_048_576
    static let resultBudget = 44_000

    let stop: StopFlag
    let trash: FilesystemPlugin.Trash
    let searchLimit: Duration
    private var manager: FileManager { .default }

    func perform(_ call: ComputerCall) throws -> ComputerReply {
        guard !stop.isSet else { throw Failure("Cancelled", "The call was cancelled.") }
        switch call {
        case .fileRead(let path, let line, let lines): return try read(ChildProcess.expand(path), from: line, count: lines)
        case .fileWrite(let path, let content):
            let file = ChildProcess.expand(path)
            try replace(file, with: Data(content.utf8))
            return ComputerReply(["path": file, "bytes": content.utf8.count])
        case .fileEdit(let path, let edits): return try edit(ChildProcess.expand(path), edits)
        case .fileList(let path, let depth, let glob): return try list(ChildProcess.expand(path), depth: depth, glob: glob)
        case .fileSearch(let path, let query, let regex, let glob):
            return try search(ChildProcess.expand(path), query: query, regex: regex, glob: glob)
        case .fileStat(let path): return try status(ChildProcess.expand(path))
        case .makeDirectory(let path):
            let folder = ChildProcess.expand(path)
            try manager.createDirectory(atPath: folder, withIntermediateDirectories: true)
            return ComputerReply(["path": folder])
        case .fileMove(let from, let to):
            let source = ChildProcess.expand(from), target = ChildProcess.expand(to)
            _ = try information(source)
            var existing = stat()
            guard lstat(target, &existing) != 0 else { throw Failure("Exists", "Something is at `to` already. Nothing was moved.") }
            try manager.createDirectory(atPath: (target as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            try manager.moveItem(atPath: source, toPath: target)
            return ComputerReply(["path": target])
        case .trash(let path):
            let item = URL(fileURLWithPath: ChildProcess.expand(path)).standardizedFileURL
            guard item.path != "/", item.path != URL(fileURLWithPath: NSHomeDirectory()).standardizedFileURL.path else {
                throw Failure("Refused", "The disk and the home folder cannot go to the Trash.")
            }
            _ = try information(item.path)
            try trash(item)
            return ComputerReply(["trashed": item.path])
        default: throw Failure("Unsupported", "Not a file call.")
        }
    }

    static func explain(_ error: Error) -> ComputerReply {
        let cocoa = error as NSError
        let posix = (cocoa.userInfo[NSUnderlyingErrorKey] as? NSError).map(\.code) ?? 0
        if posix == Int(EPERM) || posix == Int(EACCES) || cocoa.code == CocoaError.fileReadNoPermission.rawValue
            || cocoa.code == CocoaError.fileWriteNoPermission.rawValue {
            return explain(errno: EPERM)
        }
        return .error("Failed", ToolText.fit(cocoa.localizedDescription, 500).text)
    }

    static func explain(errno code: Int32) -> ComputerReply {
        switch code {
        case ENOENT, ENOTDIR: .error("NotFound", "Nothing is at that path.")
        case EPERM, EACCES: .error("NotAllowed", "macOS or the file's permissions refused. Protected folders need Full Disk Access for Softmax.")
        default: .error("Failed", String(cString: strerror(code)))
        }
    }

    private func failure(_ code: Int32) -> Failure {
        let reply = Self.explain(errno: code).value
        return Failure(reply["error"] as? String ?? "Failed", reply["note"] as? String ?? "")
    }

    private func information(_ path: String, follow: Bool = false) throws -> stat {
        var info = stat()
        guard (follow ? fileStatus(path, &info) : lstat(path, &info)) == 0 else { throw failure(errno) }
        return info
    }

    private func kind(_ info: stat) -> String {
        switch info.st_mode & S_IFMT {
        case S_IFREG: "file"
        case S_IFDIR: "folder"
        case S_IFLNK: "link"
        default: "other"
        }
    }

    private func modified(_ info: stat) -> String {
        #if canImport(Darwin)
        let seconds = info.st_mtimespec.tv_sec
        #else
        let seconds = info.st_mtim.tv_sec
        #endif
        return Date(timeIntervalSince1970: TimeInterval(seconds)).ISO8601Format()
    }

    /// A regular file's bytes. A pipe or a device is refused: reading it could wait for ever.
    private func bytes(_ path: String, limit: Int) throws -> Data {
        let info = try information(path, follow: true)
        guard info.st_mode & S_IFMT == S_IFREG else { throw Failure("NotAFile", "That path is not a regular file.") }
        guard info.st_size <= limit else {
            throw Failure("TooLarge", "The file is over \(limit / 1_048_576) MB. Use shell_exec for a part of it.")
        }
        let descriptor = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
        guard descriptor >= 0 else { throw failure(errno) }
        defer { close(descriptor) }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        while data.count <= limit {
            guard !stop.isSet else { throw Failure("Cancelled", "The call was cancelled.") }
            let count = readDescriptor(descriptor, into: &buffer)
            if count == 0 { break }
            guard count > 0 else { throw failure(errno) }
            data.append(contentsOf: buffer.prefix(count))
        }
        return data
    }

    private static func isBinary(_ data: Data) -> Bool { data.prefix(8192).contains(0) }

    private func read(_ path: String, from first: Int, count: Int) throws -> ComputerReply {
        let data = try bytes(path, limit: Self.maximumReadBytes)
        guard !Self.isBinary(data) else {
            return ComputerReply(["path": path, "binary": true, "size": data.count])
        }
        var lines = data.split(separator: 10, omittingEmptySubsequences: false)
        if lines.last?.isEmpty == true { lines.removeLast() }
        var content = ""
        var used = 0
        var taken = 0
        var cut = false
        for line in lines.dropFirst(first - 1).prefix(count) {
            let text = String(decoding: line, as: UTF8.self) + "\n"
            let cost = ToolText.cost(text)
            if used + cost > Self.resultBudget {
                cut = true
                // One line that is longer than the whole answer is shortened, so that reading goes on.
                if taken == 0 { content = ToolText.fit(text, Self.resultBudget).text; taken = 1 }
                break
            }
            content += text
            used += cost
            taken += 1
        }
        var answer: [String: Any] = ["path": path, "content": content, "line": first, "lines": taken,
                                     "total_lines": lines.count, "truncated": cut]
        if first - 1 + taken < lines.count { answer["next_line"] = first + taken }
        return ComputerReply(answer)
    }

    /// Writes beside the target and renames over it, so a reader sees the old file or the new one.
    /// A link is followed, and the file keeps its permissions.
    private func replace(_ path: String, with data: Data) throws {
        var target = URL(fileURLWithPath: path)
        var info = stat()
        if lstat(path, &info) == 0, info.st_mode & S_IFMT == S_IFLNK { target = target.resolvingSymlinksInPath() }
        var old = stat()
        let exists = fileStatus(target.path, &old) == 0
        if exists, old.st_mode & S_IFMT != S_IFREG { throw Failure("NotAFile", "That path is not a regular file.") }
        let folder = target.deletingLastPathComponent()
        try manager.createDirectory(at: folder, withIntermediateDirectories: true)
        let temporary = folder.appendingPathComponent(".softmax-write-\(UUID().uuidString)").path
        let descriptor = open(temporary, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o666)
        guard descriptor >= 0 else { throw failure(errno) }
        var renamed = false
        defer { close(descriptor); if !renamed { unlink(temporary) } }
        if exists { _ = fchmod(descriptor, old.st_mode & 0o7777) }
        var sent = 0
        while sent < data.count {
            let count = data.withUnsafeBytes { writeDescriptor(descriptor, $0.baseAddress! + sent, $0.count - sent) }
            guard count > 0 else { throw failure(errno) }
            sent += count
        }
        guard !stop.isSet else { throw Failure("Cancelled", "The call was cancelled. The file is unchanged.") }
        guard rename(temporary, target.path) == 0 else { throw failure(errno) }
        renamed = true
    }

    private func edit(_ path: String, _ edits: [FileEdit]) throws -> ComputerReply {
        var data = try bytes(path, limit: Self.maximumEditBytes)
        guard !Self.isBinary(data) else { throw Failure("Binary", "The file is not text.") }
        var replaced = 0
        for (number, edit) in edits.enumerated() {
            let old = Data(edit.old.utf8), new = Data(edit.new.utf8)
            var found: [Range<Data.Index>] = []
            var start = data.startIndex
            while let range = data.range(of: old, in: start..<data.endIndex) {
                found.append(range)
                start = range.upperBound
                guard !stop.isSet else { throw Failure("Cancelled", "The call was cancelled.") }
            }
            guard !found.isEmpty else { throw Failure("NoMatch", "Edit \(number + 1): old is not in the file. Nothing was changed.") }
            guard edit.all || found.count == 1 else {
                throw Failure("ManyMatches", "Edit \(number + 1): old occurs \(found.count) times. Give more of the text, or replace_all. Nothing was changed.")
            }
            var result = Data()
            var copied = data.startIndex
            for range in found {
                result.append(data[copied..<range.lowerBound])
                result.append(new)
                copied = range.upperBound
                guard result.count <= Self.maximumEditBytes else { throw Failure("TooLarge", "The result would be too large.") }
            }
            result.append(data[copied...])
            data = result
            replaced += found.count
        }
        try replace(path, with: data)
        return ComputerReply(["path": path, "replacements": replaced, "bytes": data.count])
    }

    private static func matches(_ glob: String, _ entry: Entry, under root: String) -> Bool {
        let subject = glob.contains("/") ? relative(entry.path, to: root) : entry.name
        return fnmatch(glob, subject, 0) == 0
    }

    private static func relative(_ path: String, to root: String) -> String {
        String(path.dropFirst(root.hasSuffix("/") ? root.count : root.count + 1))
    }

    private func children(_ folder: String) throws -> [Entry] {
        try manager.contentsOfDirectory(atPath: folder).sorted().compactMap { name in
            let path = (folder as NSString).appendingPathComponent(name)
            var info = stat()
            return lstat(path, &info) == 0 ? Entry(path: path, name: name, info: info) : nil
        }
    }

    /// Breadth first, without following links. `visit` returns false to stop. Returns the folders that stayed closed.
    private func walk(_ root: String, depth: Int, skip: Set<String>, visit: (Entry) -> Bool) throws -> [String] {
        guard try information(root, follow: true).st_mode & S_IFMT == S_IFDIR else {
            throw Failure("NotAFolder", "That path is not a folder.")
        }
        var queue = [(root, 1)]
        var closed: [String] = []
        var next = 0
        while next < queue.count {
            let (folder, level) = queue[next]
            next += 1
            let entries: [Entry]
            do { entries = try children(folder) }
            catch {
                if folder == root { throw error }
                if closed.count < 20 { closed.append(Self.relative(folder, to: root)) }
                continue
            }
            for entry in entries {
                guard !stop.isSet else { throw Failure("Cancelled", "The call was cancelled.") }
                guard visit(entry) else { return closed }
                if level < depth, entry.info.st_mode & S_IFMT == S_IFDIR, !skip.contains(entry.name) {
                    queue.append((entry.path, level + 1))
                }
            }
        }
        return closed
    }

    private func list(_ root: String, depth: Int, glob: String?) throws -> ComputerReply {
        var entries: [[String: Any]] = []
        var used = 0
        var more = false
        let closed = try walk(root, depth: depth, skip: []) { entry in
            if let glob, !Self.matches(glob, entry, under: root) { return true }
            let name = Self.relative(entry.path, to: root)
            used += ToolText.cost(name) + 100
            guard used <= Self.resultBudget, entries.count < 500 else { more = true; return false }
            entries.append(["path": name, "type": kind(entry.info), "size": Int(entry.info.st_size),
                            "modified": modified(entry.info)])
            return true
        }
        var answer: [String: Any] = ["path": root, "entries": entries, "truncated": more]
        if !closed.isEmpty { answer["not_listed"] = closed }
        return ComputerReply(answer)
    }

    private func search(_ root: String, query: String?, regex: Bool, glob: String?) throws -> ComputerReply {
        var expression: NSRegularExpression?
        if regex, let query {
            guard let compiled = try? NSRegularExpression(pattern: query) else {
                throw Failure("InvalidRegex", "The query is not a regular expression.")
            }
            expression = compiled
        }
        let needle = query.map { Data($0.utf8) }
        let deadline = ContinuousClock.now.advanced(by: searchLimit)
        var matches: [[String: Any]] = []
        var used = 0
        var files = 0
        var more = false
        func add(_ match: [String: Any], cost: Int) -> Bool {
            used += cost + 60
            guard used <= Self.resultBudget, matches.count < 200 else { more = true; return false }
            matches.append(match)
            return true
        }
        let closed = try walk(root, depth: 32, skip: [".git", "node_modules"]) { entry in
            files += 1
            guard files <= 50_000, ContinuousClock.now < deadline else { more = true; return false }
            if let glob, !Self.matches(glob, entry, under: root) { return true }
            let name = Self.relative(entry.path, to: root)
            guard let needle else { return add(["path": name], cost: ToolText.cost(name)) }
            guard entry.info.st_mode & S_IFMT == S_IFREG, entry.info.st_size <= 4 * 1_048_576,
                  let data = try? bytes(entry.path, limit: 4 * 1_048_576), !Self.isBinary(data),
                  expression != nil || data.range(of: needle) != nil else { return true }
            for (index, line) in data.split(separator: 10, omittingEmptySubsequences: false).enumerated() {
                if let expression {
                    let text = String(decoding: line.prefix(2000), as: UTF8.self)
                    guard let hit = contains(expression, text, until: deadline) else { more = true; return false }
                    if !hit { continue }
                } else if line.range(of: needle) == nil { continue }
                let text = ToolText.fit(String(decoding: line, as: UTF8.self), 400).text
                guard add(["path": name, "line": index + 1, "text": text],
                          cost: ToolText.cost(name) + ToolText.cost(text)) else { return false }
            }
            return true
        }
        var answer: [String: Any] = ["path": root, "matches": matches, "truncated": more]
        if !closed.isEmpty { answer["not_searched"] = closed }
        return ComputerReply(answer)
    }

    /// Nil when the time ran out or the call was cancelled. A pattern can backtrack almost for ever
    /// on one short line, so this is also asked while the match runs.
    private func contains(_ expression: NSRegularExpression, _ text: String,
                          until deadline: ContinuousClock.Instant) -> Bool? {
        var hit = false, ranOut = false
        expression.enumerateMatches(in: text, options: .reportProgress,
                                    range: NSRange(text.startIndex..., in: text)) { match, _, halt in
            if match != nil {
                hit = true
                halt.pointee = true
            } else if stop.isSet || ContinuousClock.now >= deadline {
                ranOut = true
                halt.pointee = true
            }
        }
        return ranOut ? nil : hit
    }

    private func status(_ path: String) throws -> ComputerReply {
        let info = try information(path)
        var answer: [String: Any] = ["path": path, "type": kind(info), "size": Int(info.st_size),
            "modified": modified(info), "permissions": String(Int(info.st_mode & 0o7777), radix: 8)]
        if info.st_mode & S_IFMT == S_IFLNK, let target = try? manager.destinationOfSymbolicLink(atPath: path) {
            answer["link_to"] = target
        }
        return ComputerReply(answer)
    }
}

/// stat(2), which follows links. Inside `FileWork` the plain name means the struct.
private func fileStatus(_ path: String, _ info: inout stat) -> Int32 {
    fstatat(AT_FDCWD, path, &info, 0)
}

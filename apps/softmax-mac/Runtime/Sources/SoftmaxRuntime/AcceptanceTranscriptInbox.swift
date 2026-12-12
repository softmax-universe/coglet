import Foundation

/// Explicit attended-acceptance seam: lets a local operator deliver the exact
/// final-transcript text that a person would otherwise speak, without audio.
/// It is inert unless the app was launched with `--companion-acceptance-directory`
/// and only reads an owner-only regular file inside that private directory. Text
/// goes through the same `RuntimeHost.submitTranscript` path as local speech, so
/// every guest, catalog, grant, consent and TCC check is unchanged.
public enum AcceptanceTranscriptFile {
    public static let name = "acceptance-transcripts.txt"
    public static let maxBytes = 65_536
    public static let maxLineBytes = 96
    public struct Line: Equatable, Sendable { public let text: String; public let end: Int }
    public struct Failure: Error, Equatable { public let reason: String }

    private static func read(_ directory: URL) throws -> Data? {
        // Operator-owned local input, not a boundary against same-user processes.
        let dir = Darwin.open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard dir >= 0 else { throw Failure(reason: "unsafe directory") }
        defer { Darwin.close(dir) }
        var parent = stat()
        guard fstat(dir, &parent) == 0, parent.st_uid == getuid(), (parent.st_mode & 0o077) == 0 else {
            throw Failure(reason: "unsafe directory")
        }
        let fd = openat(dir, name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)
        if fd < 0 {
            if errno == ENOENT { return nil }
            throw Failure(reason: "unreadable")
        }
        defer { Darwin.close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG, st.st_uid == getuid(),
              (st.st_mode & 0o077) == 0, st.st_size >= 0, Int(st.st_size) <= maxBytes else {
            throw Failure(reason: "unsafe")
        }
        let data = try FileHandle(fileDescriptor: fd, closeOnDealloc: false).read(upToCount: maxBytes + 1) ?? Data()
        guard data.count <= maxBytes else { throw Failure(reason: "oversized") }
        return data
    }
    /// Establish a baseline without converting refused files into empty input.
    static func baseline(directory: URL) throws -> (offset: Int, partial: Bool) {
        let data = try read(directory) ?? Data()
        return (data.count, !data.isEmpty && data.last != 0x0A)
    }
    /// Complete newline-terminated lines after `offset`. Invalid lines are
    /// consumed with empty text; an unterminated tail waits for its newline.
    public static func lines(directory: URL, after offset: Int) throws -> [Line] {
        guard let data = try read(directory), offset >= 0, offset <= data.count else { return [] }
        var out: [Line] = []
        var start = offset
        while start < data.count, let nl = data[start...].firstIndex(of: 0x0A) {
            let raw = data[start..<nl]
            start = nl + 1
            guard raw.count <= maxLineBytes, raw.allSatisfy({ $0 < 128 }),
                  let text = String(data: raw, encoding: .utf8), text.hasPrefix("acceptance "),
                  text.trimmingCharacters(in: .whitespacesAndNewlines) == text else {
                out.append(.init(text: "", end: start)); continue
            }
            out.append(.init(text: text, end: start))
        }
        return out
    }
}

@MainActor public final class AcceptanceTranscriptInbox {
    private let directory: URL
    private let ready: @MainActor () -> Bool
    private let submit: @MainActor (String) async -> Void
    private var offset = 0
    private var discardPartial = false
    private var refused = false
    private var task: Task<Void, Never>?
    public init(directory: URL, ready: @escaping @MainActor () -> Bool, submit: @escaping @MainActor (String) async -> Void) {
        self.directory = directory; self.ready = ready; self.submit = submit
    }
    /// Ignores anything already in the file, then polls for appended lines.
    public func start() {
        guard task == nil else { return }
        prime()
        task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                await self.drain()
                try? await Task.sleep(for: .milliseconds(250))
            }
        }
    }
    public func stop() { task?.cancel(); task = nil }
    func prime() {
        guard !refused else { return }
        do {
            let baseline = try AcceptanceTranscriptFile.baseline(directory: directory)
            offset = baseline.offset; discardPartial = baseline.partial
        } catch { refused = true }
    }
    func drain() async {
        guard !refused, ready() else { return }
        let lines: [AcceptanceTranscriptFile.Line]
        do { lines = try AcceptanceTranscriptFile.lines(directory: directory, after: offset) }
        catch { refused = true; return }
        for line in lines {
            guard !Task.isCancelled, ready() else { return }
            offset = line.end
            if discardPartial { discardPartial = false; continue }
            if !line.text.isEmpty { await submit(line.text) }
        }
    }
}

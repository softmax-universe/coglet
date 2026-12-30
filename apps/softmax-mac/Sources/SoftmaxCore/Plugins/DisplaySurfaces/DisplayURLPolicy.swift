import Foundation

/// What a display surface shows. See docs/design/softmax-mac-plugins.md (Display surfaces).
public enum DisplayContent: Equatable, Sendable {
    case presentation(DisplayPresentation)
    case image(URL)
    case imageCollection(DisplayImageCollection)
    case movie(URL)
    case web(URL)
    case text(String)
    case table(String)
    case shelf([URL])
    case widget(DisplayWidget)
    case map(DisplayMap)
    case scene3d(DisplayScene3D)
    case liveStream(LiveStreamSurface)
    case audio(DisplayAudio)
    case code(DisplayCode)
    case diff(DisplayDiff)
    case log(DisplayLog)
<<<<<<< 2867bd612cba399189c8aeb979d3b058873d9741
    case liveUI(DisplayLiveUI)
=======
    case whiteboard(DisplayWhiteboard)
>>>>>>> 96d26b9702534da38f0d68c91c0e2f4533d633c3

    public var url: URL? {
        switch self {
        case .image(let url), .movie(let url), .web(let url): return url
        case .presentation(let value): return value.url
        case .liveStream: return nil // Companion admission, not generic media URL admission.
        case .imageCollection(let collection): return collection.images.first?.url
        case .audio(let audio): return audio.url
<<<<<<< 2867bd612cba399189c8aeb979d3b058873d9741
        case .text, .table, .shelf, .widget, .map, .scene3d, .code, .diff, .log, .liveUI: return nil
=======
        case .text, .table, .shelf, .widget, .map, .scene3d, .code, .diff, .log, .whiteboard: return nil
>>>>>>> 96d26b9702534da38f0d68c91c0e2f4533d633c3
        }
    }

    public var kindName: String {
        switch self {
        case .presentation(let value): return value.kind
        case .image, .imageCollection: return "image"
        case .movie: return "movie"
        case .web: return "web"
        case .text: return "text"
        case .table: return "table"
        case .shelf: return "shelf"
        case .widget: return "widget"
        case .map: return "map"
        case .scene3d: return "scene3d"
        case .liveStream: return "live_stream"
        case .audio: return "audio"
        case .code: return "code"
        case .diff: return "diff"
        case .log: return "log"
<<<<<<< 2867bd612cba399189c8aeb979d3b058873d9741
        case .liveUI: return "liveUI"
=======
        case .whiteboard: return "whiteboard"
>>>>>>> 96d26b9702534da38f0d68c91c0e2f4533d633c3
        }
    }
}

public enum DisplayURLRejection: Error, Equatable, Sendable {
    case tooLong
    case hasCredentials
    case missingHost
    case insecureHTTP
    case unsupportedScheme(String)
    case fileOutsideAllowedFolders
    case malformedFileURL
}

/// Pure URL admission policy shared by every display surface (image, movie, web).
///
/// - `https://` is allowed; `http://` only for `localhost` / loopback addresses.
/// - `file://` only under an allowed folder (default `~/Library/Application Support/Softmax/surfaces/`)
///   or a folder/file the user explicitly chose through an open panel.
/// - URLs carrying credentials or longer than 8 KB are rejected.
/// - Everything else (`javascript:`, `data:`, `blob:`, custom schemes, ...) is rejected.
public struct DisplayURLPolicy: Equatable, Sendable {
    public static let maxURLBytes = 8 * 1024

    /// Canonical, symlink-resolved directories that `file://` URLs may live under.
    public let allowedFolders: [URL]

    public init(allowedFolders: [URL]) {
        self.allowedFolders = allowedFolders.map { Self.canonical($0) }
    }

    public static func defaultSurfacesFolder(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> URL {
        home.appendingPathComponent("Library/Application Support/Softmax/surfaces", isDirectory: true)
    }

    public static func standard(userChosen: [URL] = []) -> DisplayURLPolicy {
        DisplayURLPolicy(allowedFolders: [defaultSurfacesFolder()] + userChosen)
    }

    /// Returns a policy that additionally allows `url` (a folder or file chosen in an open panel).
    public func allowing(userChosen url: URL) -> DisplayURLPolicy {
        DisplayURLPolicy(allowedFolders: allowedFolders + [url])
    }

    /// Validates a raw string (as typed in the debug menu or sent by a voice command).
    public func validate(_ raw: String) -> Result<URL, DisplayURLRejection> {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf8.count <= Self.maxURLBytes else { return .failure(.tooLong) }
        guard let url = URL(string: trimmed) else { return .failure(.unsupportedScheme("")) }
        return validate(url)
    }

    public func validate(_ url: URL) -> Result<URL, DisplayURLRejection> {
        guard url.absoluteString.utf8.count <= Self.maxURLBytes else { return .failure(.tooLong) }
        guard let scheme = url.scheme?.lowercased() else { return .failure(.unsupportedScheme("")) }
        switch scheme {
        case "https":
            return checkNetwork(url)
        case "http":
            if case .failure(let failure) = checkNetwork(url) { return .failure(failure) }
            guard let host = url.host, Self.isLoopback(host) else { return .failure(.insecureHTTP) }
            return .success(url)
        case "file":
            return checkFile(url)
        default:
            return .failure(.unsupportedScheme(scheme))
        }
    }

    /// Navigation decision for a WebKit surface: same rules as opening, evaluated per request.
    public func allowsNavigation(to url: URL?) -> Bool {
        guard let url else { return false }
        if case .success = validate(url) { return true }
        return false
    }

    // MARK: Internals

    private func checkNetwork(_ url: URL) -> Result<URL, DisplayURLRejection> {
        if url.user != nil || url.password != nil { return .failure(.hasCredentials) }
        // Reject `user@` forms that Foundation may normalise away, by inspecting the raw authority.
        if Self.rawAuthority(of: url.absoluteString)?.contains("@") == true { return .failure(.hasCredentials) }
        guard let host = url.host, !host.isEmpty else { return .failure(.missingHost) }
        return .success(url)
    }

    private func checkFile(_ url: URL) -> Result<URL, DisplayURLRejection> {
        guard url.isFileURL, url.host == nil || url.host == "" || url.host == "localhost" else {
            return .failure(.malformedFileURL)
        }
        if url.user != nil || url.password != nil { return .failure(.hasCredentials) }
        // `..` segments must not be able to climb out of an allowed folder; resolve symlinks too.
        let resolved = Self.canonical(url)
        for folder in allowedFolders where Self.isContained(resolved, in: folder) {
            return .success(url)
        }
        return .failure(.fileOutsideAllowedFolders)
    }

    static func canonical(_ url: URL) -> URL {
        url.standardizedFileURL.resolvingSymlinksInPath()
    }

    static func isContained(_ candidate: URL, in folder: URL) -> Bool {
        let child = candidate.pathComponents
        let parent = folder.pathComponents
        guard child.count >= parent.count else { return false }
        return Array(child.prefix(parent.count)) == parent
    }

    static func isLoopback(_ host: String) -> Bool {
        let lowered = host.lowercased()
        if lowered == "localhost" || lowered.hasSuffix(".localhost") { return true }
        let bare = lowered.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if bare == "::1" { return true }
        let parts = bare.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4, parts[0] == "127" else { return false }
        return parts.allSatisfy { UInt8($0) != nil }
    }

    private static func rawAuthority(of absolute: String) -> Substring? {
        guard let range = absolute.range(of: "://") else { return nil }
        let rest = absolute[range.upperBound...]
        let end = rest.firstIndex(where: { "/?#".contains($0) }) ?? rest.endIndex
        return rest[..<end]
    }
}

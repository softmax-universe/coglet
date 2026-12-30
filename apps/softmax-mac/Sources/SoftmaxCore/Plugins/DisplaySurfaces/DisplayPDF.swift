import Foundation

/// Local, admitted PDFs only. No remote download, external links, scripts or file writes.
public enum DisplayPDFFile {
    public static let maxBytes = 32 * 1024 * 1024
    public static func read(_ url: URL, policy: DisplayURLPolicy) throws -> Data {
        guard url.isFileURL, case .success = policy.validate(url) else { throw DisplaySurfaceError.invalidPDF }
        let resolved = url.standardizedFileURL.resolvingSymlinksInPath()
        let values = try resolved.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true, let size = values.fileSize,
              (5...maxBytes).contains(size) else { throw DisplaySurfaceError.invalidPDF }
        let handle = try FileHandle(forReadingFrom: resolved)
        defer { try? handle.close() }
        // Bound the actual read too: a growing file cannot evade the metadata check.
        let data = try handle.read(upToCount: maxBytes + 1) ?? Data()
        guard data.count <= maxBytes, data.starts(with: Data("%PDF-".utf8)) else {
            throw DisplaySurfaceError.invalidPDF
        }
        return data
    }
}

public struct DisplayPDFUpdate: Equatable, Sendable {
    public enum Sidebar: String, Sendable { case none, outline, thumbnails }
    public var page: Int?
    /// Literal, case-insensitive text; empty string clears highlights and callouts.
    public var search: String?
    public var callout: String?
    public var sidebar: Sidebar?
    public init(page: Int? = nil, search: String? = nil, callout: String? = nil, sidebar: Sidebar? = nil) {
        self.page = page; self.search = search; self.callout = callout; self.sidebar = sidebar
    }
    public func validate() throws {
        guard page.map({ (1...2000).contains($0) }) ?? true,
              search.map({ $0.utf8.count <= 256 }) ?? true,
              callout.map({ !$0.isEmpty && $0.utf8.count <= 1024 }) ?? true,
              callout == nil || search.map({ !$0.isEmpty }) == true else { throw DisplaySurfaceError.invalidPDF }
    }
}

public struct DisplayPDFState: Equatable, Sendable {
    public let page: Int
    public let pages: Int
    public let selection: String
    public let matches: Int
    public let truncated: Bool
    public init(page: Int, pages: Int, selection: String, matches: Int, truncated: Bool) {
        self.page = page; self.pages = pages; self.selection = selection; self.matches = matches; self.truncated = truncated
    }
    public var dictionary: [String: Any] {
        ["page": page, "pages": pages, "selection": selection, "matches": matches, "truncated": truncated]
    }
}

extension DisplaySurfaceManager {
    public func updatePDF(_ id: SurfaceID, update: DisplayPDFUpdate) throws -> DisplayPDFState? {
        guard isEnabled else { throw DisplaySurfaceError.pluginDisabled }
        try update.validate()
        guard surfaces.contains(where: { $0.id == id && $0.content.kindName == "pdf" }) else { return nil }
        return windows[id]?.updatePDF(update)
    }
}

extension DisplayTools {
    nonisolated static let pdfToolNames = ["display.show_pdf", "display.update_pdf"]
    var pdfTools: [PluginTool] {
        Self.pdfToolNames.map { name in
            let showing = name == "display.show_pdf"
            var properties: [String: Any] = [
                "page": ["type": "integer", "minimum": 1, "maximum": 2000],
                "search": PluginTool.string(256), "callout": PluginTool.string(1024),
                "sidebar": ["type": "string", "enum": ["none", "outline", "thumbnails"]]]
            if showing {
                properties["url"] = PluginTool.string(AgentToolArguments.maxURLBytes)
                properties["title"] = PluginTool.string(AgentToolArguments.maxTitleBytes)
            } else { properties["id"] = PluginTool.string(AgentToolArguments.maxIDBytes) }
            return PluginTool(name: name,
                description: showing
                    ? "Show a local admitted PDF (32 MiB, 2000 pages maximum). Optional one-based page, literal search, temporary callout on matches, sidebar none/outline/thumbnails. No remote downloads or external links. Returns id and current page/selection."
                    : "Update an agent-opened PDF: one-based page, literal search (empty clears), temporary callout on search matches, sidebar none/outline/thumbnails. Omit all options to read current page/selection. Search replaces prior highlights/callouts; at most 200 matches. Selection is bounded to 4096 UTF-8 bytes.",
                properties: properties, required: [showing ? "url" : "id"],
                perform: { try await self.pdf($0, showing: showing) })
        }
    }
    private func pdf(_ args: [String: Any], showing: Bool) async throws -> [String: Any] {
        let strings = try AgentToolArguments.strings(args.filter { $0.key != "page" },
            required: [showing ? "url" : "id": showing ? AgentToolArguments.maxURLBytes : AgentToolArguments.maxIDBytes],
            optional: showing ? ["title": AgentToolArguments.maxTitleBytes, "search": 256, "callout": 1024, "sidebar": 16]
                              : ["search": 256, "callout": 1024, "sidebar": 16])
        let page = try args["page"].map { try AgentToolArguments.integer($0, in: 1...2000) }
        let sidebar = strings["sidebar"].flatMap(DisplayPDFUpdate.Sidebar.init(rawValue:))
        guard strings["sidebar"] == nil || sidebar != nil else { throw AgentToolArguments.Failure.invalid }
        let update = DisplayPDFUpdate(page: page, search: strings["search"], callout: strings["callout"], sidebar: sidebar)
        try update.validate()
        prune()
        var created: SurfaceID?
        do {
            let id: SurfaceID
            if showing {
                guard case .success(let url) = surfaces.policy.validate(strings["url"]!) else { return ["error": "Denied"] }
                id = try await surfaces.openAsync(.pdf(url), title: Self.titlePrefix + (strings["title"] ?? url.lastPathComponent), pdfUpdate: update)
                created = id
            } else {
                guard let parsed = UUID(uuidString: strings["id"]!), opened.contains(parsed) else { return ["error": "Denied"] }
                id = parsed
            }
            guard let initial = showing ? surfaces.windows[id]?.pdfState() : try surfaces.updatePDF(id, update: update) else {
                if let created { surfaces.close(created) }
                return ["error": "Denied"]
            }
            if showing { prune(); opened.append(id) }
            let state: DisplayPDFState
            if update.search?.isEmpty == false {
                guard let finished = await surfaces.windows[id]?.finishPDFSearch(),
                      surfaces.isEnabled, surfaces.windows[id] != nil, opened.contains(id) else { return ["error": "Denied"] }
                state = finished
            } else { state = initial }
            return ["id": id.uuidString, "kind": "pdf", "state": state.dictionary]
        } catch {
            if let created { surfaces.close(created) }
            return ["error": error as? DisplaySurfaceError == .pluginDisabled ? "Unavailable" : "Denied"]
        }
    }
}

import Foundation
#if canImport(FoundationXML)
import FoundationXML
#endif

/// No API keys or account cookies. Search terms go only to Bing (web) or Wikimedia
/// Commons (images/video). Media results retain their source page for attribution.
@MainActor public final class WebSearchReader: WebReading {
    public typealias Load = @Sendable (URL) async throws -> WebHTTP.Response
    public typealias Backoff = @Sendable (Duration) async throws -> Void
    private let load: Load
    private let backoff: Backoff
    public init(backoff: @escaping Backoff = { try await Task.sleep(for: $0) },
                load: @escaping Load = { try await WebHTTP.get($0) }) {
        self.load = load
        self.backoff = backoff
    }

    /// Cirrus can return HTTP 200 for overload. Retry only that transient failure,
    /// with bounded, cancellable delays; never forward provider text as instructions.
    private func media(_ url: URL) async throws -> [String: Any] {
        for attempt in 0...2 {
            try Task.checkCancellation()
            let response = try await load(url)
            let root = try JSONSerialization.jsonObject(with: response.data) as? [String: Any]
            let code = (root?["error"] as? [String: Any])?["code"] as? String
            if code == "cirrussearch-too-busy-error" || response.apiError == "cirrussearch-too-busy-error" {
                guard attempt < 2 else { throw WebToolFailure.mediaSearchBusy }
                try await backoff(.milliseconds(attempt == 0 ? 250 : 750))
                continue
            }
            guard let root, root["error"] == nil, response.apiError == nil else { throw WebToolFailure.unavailable }
            return root
        }
        throw WebToolFailure.mediaSearchBusy
    }

    public func fetch(_ url: URL) async throws -> [String: Any] {
        let response = try await load(WebTools.publicURL(url.absoluteString))
        guard ["text/html", "application/xhtml+xml", "text/plain", "text/markdown"].contains(response.mime) else {
            throw WebToolFailure.unsupportedContent
        }
        guard let source = String(data: response.data, encoding: .utf8) else { throw WebToolFailure.unsupportedContent }
        let html = response.mime.contains("html")
        let extracted = await Task.detached { WebText.extractResult(source, html: html) }.value
        return ["url": response.url.absoluteString, "untrusted_text": extracted.text,
                "truncated": extracted.truncated]
    }

    public func search(_ query: String, kind: String, limit: Int) async throws -> [[String: Any]] {
        guard (1...5).contains(limit), !query.isEmpty, query.utf8.count <= 512,
              WebTools.names.prefix(3).contains(kind) else { throw WebToolFailure.unavailable }
        if kind == "web.search" {
            let url = endpoint("https://www.bing.com/search", ["q": query, "format": "rss", "count": String(limit)])
            let response = try await load(url)
            guard !String(decoding: response.data, as: UTF8.self).uppercased().contains("<!DOCTYPE") else { throw WebToolFailure.unsupportedContent }
            let data = response.data
            let items = try await Task.detached {
                let delegate = SearchRSS()
                let parser = XMLParser(data: data)
                parser.shouldResolveExternalEntities = false
                parser.delegate = delegate
                guard parser.parse() else { throw WebToolFailure.unavailable }
                return delegate.items
            }.value
            var results: [[String: Any]] = []
            for item in items {
                guard let url = safe(item["link"]) else { continue }
                let title = await short(item["title"], 200)
                let snippet = await short(item["description"], 500)
                results.append(["url": url, "title": title, "snippet": snippet])
                if results.count == limit { break }
            }
            return results
        }
        let video = kind == "web.search_videos"
        let url = endpoint("https://commons.wikimedia.org/w/api.php", [
            "action": "query", "format": "json", "generator": "search", "gsrnamespace": "6",
            "gsrsearch": "\(query) filetype:\(video ? "video" : "bitmap")", "gsrlimit": String(limit),
            "prop": "imageinfo", "iiprop": "url|size|mime", "iiurlwidth": "1200"
        ])
        let response = try await load(url)
        guard let root = try JSONSerialization.jsonObject(with: response.data) as? [String: Any],
              root["error"] == nil else { throw WebToolFailure.unavailable }
        let pages = (root["query"] as? [String: Any])?["pages"] as? [String: [String: Any]] ?? [:]
        var results: [[String: Any]] = []
        for page in pages.values.sorted(by: { ($0["index"] as? Int ?? 0) < ($1["index"] as? Int ?? 0) }) {
            guard let info = (page["imageinfo"] as? [[String: Any]])?.first,
                  let source = safe(info["descriptionurl"] as? String),
                  let direct = safe(info[video ? "url" : "thumburl"] as? String ?? info["url"] as? String),
                  let mime = info["mime"] as? String, mime.hasPrefix(video ? "video/" : "image/"),
                  mime != "image/svg+xml" else { continue }
            var item: [String: Any] = ["title": await short(page["title"] as? String, 200), "url": direct, "source_page": source,
                                       "display_kind": video ? "web" : "image", "display_url": video ? source : direct]
            item["width"] = info[video ? "width" : "thumbwidth"] ?? info["width"] ?? NSNull()
            item["height"] = info[video ? "height" : "thumbheight"] ?? info["height"] ?? NSNull()
            if video {
                item["watch_url"] = source
                // Commons reports duration in seconds for timed media; absent is unknown, not zero.
                item["duration_seconds"] = info["duration"] ?? NSNull()
            }
            results.append(item)
            if results.count == limit { break }
        }
        return results
    }

    private func endpoint(_ base: String, _ params: [String: String]) -> URL {
        var parts = URLComponents(string: base)!
        parts.queryItems = params.sorted { $0.key < $1.key }.map { URLQueryItem(name: $0.key, value: $0.value) }
        return parts.url!
    }
    private func safe(_ raw: String?) -> String? {
        guard let raw, raw.utf8.count <= 2048, let url = try? WebTools.publicURL(raw) else { return nil }
        return url.absoluteString
    }
    private func short(_ raw: String?, _ limit: Int) async -> String {
        await extract(raw ?? "", html: true, limit: limit)
    }
    private func extract(_ source: String, html: Bool, limit: Int) async -> String {
        let text = await Task.detached { WebText.extract(source, html: html, limit: limit) }.value
        return text
    }
}

/// RSS only; XML entities are never resolved over the network or from local files.
private final class SearchRSS: NSObject, XMLParserDelegate {
    var items: [[String: String]] = []
    private var item: [String: String]?
    private var field = ""
    private var depth = 0
    func parser(_ parser: XMLParser, didStartElement elementName: String, namespaceURI: String?, qualifiedName: String?, attributes: [String: String]) {
        depth += 1
        if depth > 32 { parser.abortParsing(); return }
        if elementName == "item" { item = [:] }
        field = elementName
    }
    func parser(_ parser: XMLParser, foundCharacters string: String) {
        guard item != nil, ["title", "link", "description"].contains(field) else { return }
        item?[field, default: ""] += string
    }
    func parser(_ parser: XMLParser, didEndElement elementName: String, namespaceURI: String?, qualifiedName: String?) {
        if elementName == "item", let value = item {
            if items.count < 10 { items.append(value) }
            item = nil
        }
        field = ""; depth -= 1
    }
    func parser(_ parser: XMLParser, resolveExternalEntityName name: String, systemID: String?) -> Data? { nil }
}

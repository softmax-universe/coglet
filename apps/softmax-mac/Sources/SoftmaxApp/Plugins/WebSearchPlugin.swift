import Foundation
import SoftmaxCore

/// App-owned network boundary; no browser session, account or persistent cookies.
@MainActor final class WebSearchPlugin: WebReading {
    private let reader = WebSearchReader()
    func search(_ query: String, kind: String, limit: Int) async throws -> [[String: Any]] {
        try await reader.search(query, kind: kind, limit: limit)
    }
    func fetch(_ url: URL) async throws -> [String: Any] { try await reader.fetch(url) }
}

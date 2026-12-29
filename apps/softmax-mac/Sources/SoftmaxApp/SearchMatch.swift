import Foundation

/// Settings and commands use the same whitespace-separated, order-independent search.
enum SearchMatch {
    static func words(_ query: String) -> [String] {
        query.split(whereSeparator: \.isWhitespace).map(String.init)
    }

    static func matches(_ query: String, title: String, keywords: String) -> Bool {
        let searchable = title + " " + keywords
        return words(query).allSatisfy { searchable.localizedCaseInsensitiveContains($0) }
    }

    /// Only highlight visible title text; keyword-only matches have no title range.
    /// Merge overlapping terms so a character is never emitted twice.
    static func ranges(in text: String, query: String) -> [Range<String.Index>] {
        let ranges = words(query).flatMap { word -> [Range<String.Index>] in
            var found: [Range<String.Index>] = []
            var start = text.startIndex
            while start < text.endIndex,
                  let range = text.range(of: word, options: [.caseInsensitive, .diacriticInsensitive],
                                         range: start..<text.endIndex, locale: .current) {
                found.append(range)
                start = range.upperBound
            }
            return found
        }.sorted { $0.lowerBound < $1.lowerBound }
        var merged: [Range<String.Index>] = []
        for range in ranges {
            if let last = merged.last, range.lowerBound <= last.upperBound {
                merged[merged.count - 1] = last.lowerBound..<max(last.upperBound, range.upperBound)
            } else {
                merged.append(range)
            }
        }
        return merged
    }
}

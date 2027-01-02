import Foundation

/// The ids of the windows last listed. An id belongs to one window, not to a place in a list or
/// to a title, so a stale listing can never act on another window.
public struct ListedWindows<Window: Equatable> {
    private var known: [(id: String, window: Window)] = []

    public init() {}

    /// One id per window: the same as before for a window listed before, never one used for
    /// another. Windows no longer listed are forgotten.
    public mutating func list(_ windows: [Window]) -> [String] {
        known = windows.map { window in
            (known.first { $0.window == window }?.id
                ?? UUID().uuidString.replacingOccurrences(of: "-", with: ""), window)
        }
        return known.map(\.id)
    }

    public func window(_ id: String) -> Window? { known.first { $0.id == id }?.window }
}

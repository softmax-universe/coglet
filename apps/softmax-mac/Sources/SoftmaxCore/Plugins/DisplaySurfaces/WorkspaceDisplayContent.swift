import Foundation

/// Literal, bounded live card. A deadline is a display-only countdown, never a scheduled action.
public struct DisplayWidget: Equatable, Sendable {
    public let title: String
    public let detail: String
    public let progress: Double?
    public let deadline: Date?
    public let metrics: [Metric]

    public struct Metric: Equatable, Sendable {
        public let key: String
        public let value: String
        public init(key: String, value: String) { self.key = key; self.value = value }
    }

    public init(title: String, detail: String = "", progress: Double? = nil,
                deadline: Date? = nil, metrics: [Metric] = []) {
        self.title = title; self.detail = detail; self.progress = progress
        self.deadline = deadline; self.metrics = metrics
    }

    public func validate() throws {
        guard !title.isEmpty, title.utf8.count <= 160, detail.utf8.count <= 2048,
              metrics.count <= 8,
              metrics.allSatisfy({ !$0.key.isEmpty && $0.key.utf8.count <= 80 && $0.value.utf8.count <= 160 }),
              progress.map({ $0.isFinite && (0...1).contains($0) }) ?? true,
              deadline.map({ $0.timeIntervalSince1970.isFinite && (0...253402300799).contains($0.timeIntervalSince1970) }) ?? true
        else { throw DisplaySurfaceError.invalidText }
    }
}

extension DisplaySurfaceManager {
    /// Update the existing card in place: no activation, eviction or new window.
    @discardableResult
    public func updateWidget(_ id: SurfaceID, widget: DisplayWidget) throws -> Bool {
        try validate(.widget(widget))
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .widget = surfaces[index].content,
              windows[id]?.updateWidget(widget) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .widget(widget))
        return true
    }
}

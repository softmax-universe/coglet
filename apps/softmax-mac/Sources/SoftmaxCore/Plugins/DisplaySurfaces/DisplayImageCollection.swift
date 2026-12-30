import Foundation

/// Bounded, ordered image metadata. Source is display-only; it is never fetched as a URL.
public struct DisplayImageItem: Equatable, Sendable {
    public let url: URL
    public let title: String?
    public let caption: String?
    public let source: String?

    public init(url: URL, title: String? = nil, caption: String? = nil, source: String? = nil) {
        self.url = url; self.title = title; self.caption = caption; self.source = source
    }
}

public struct DisplayImageCollection: Equatable, Sendable {
    public static let maxImages = 32
    public let images: [DisplayImageItem]
    public let showsInfo: Bool

    public init(images: [DisplayImageItem], showsInfo: Bool = false) {
        self.images = images; self.showsInfo = showsInfo
    }

    public func validate(policy: DisplayURLPolicy) throws {
        guard (1...Self.maxImages).contains(images.count) else { throw DisplaySurfaceError.invalidImage }
        for image in images {
            for text in [image.title, image.caption, image.source].compactMap({ $0 }) {
                guard text.utf8.count <= 2048 else { throw DisplaySurfaceError.invalidImage }
            }
            if case .failure(let reason) = policy.validate(image.url) { throw DisplaySurfaceError.rejected(reason) }
        }
    }
}

/// Small value state shared by pointer and keyboard actions, independent of AppKit.
public struct ImageGalleryState: Equatable, Sendable {
    public private(set) var selected = 0
    public private(set) var comparing = false
    public private(set) var zoom = 1.0
    public var showsInfo: Bool
    public let count: Int

    public init(count: Int, showsInfo: Bool = false) {
        self.count = max(1, count); self.showsInfo = showsInfo
    }
    public var comparisonIndex: Int { (selected + 1) % count }
    public mutating func select(_ index: Int) {
        guard (0..<count).contains(index) else { return }
        selected = index; zoom = 1
    }
    public mutating func step(_ delta: Int) { select((selected + delta % count + count) % count) }
    public mutating func toggleCompare() { if count > 1 { comparing.toggle() } }
    public mutating func setZoom(_ value: Double) { zoom = value.isFinite ? min(max(value, 0.25), 8) : 1 }
}

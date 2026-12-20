import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

public final class OrbPreferences {
    private let defaults: UserDefaults
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    public var isEnabled: Bool {
        get { defaults.bool(forKey: "floatingOrbEnabled") }
        set { defaults.set(newValue, forKey: "floatingOrbEnabled") }
    }
}

/// Logical points in AppKit's bottom-left screen coordinate system.
public enum OrbGeometry {
    public static let size: CGFloat = 68
    public static let margin: CGFloat = 16

    public static let overheadGap: CGFloat = 8

    /// Frame for a bubble of `size` centered over `anchor` (Babybear), `gap` above its top edge.
    /// Clamped to `visibleFrame`; flips `gap` below the anchor when there is no room above.
    public static func overheadFrame(anchor: CGRect, size: CGSize, in visibleFrame: CGRect,
                                     gap: CGFloat = overheadGap) -> CGRect {
        let width = min(max(size.width, 0), visibleFrame.width)
        let height = min(max(size.height, 0), visibleFrame.height)
        let x = min(max(anchor.midX - width / 2, visibleFrame.minX), visibleFrame.maxX - width)
        var y = anchor.maxY + gap
        if y + height > visibleFrame.maxY { y = anchor.minY - gap - height }
        y = min(max(y, visibleFrame.minY), visibleFrame.maxY - height)
        return CGRect(x: x, y: y, width: width, height: height)
    }

    public static func chatFrame(orb: CGRect, size: CGSize = CGSize(width: 320, height: 96),
                                 in screen: CGRect) -> CGRect {
        overheadFrame(anchor: orb, size: size, in: screen)
    }

    public static func snapped(_ origin: CGPoint, in visibleFrame: CGRect) -> CGPoint {
        let left = visibleFrame.minX + margin
        let right = max(left, visibleFrame.maxX - size - margin)
        let bottom = visibleFrame.minY + margin
        let top = max(bottom, visibleFrame.maxY - size - margin)
        return CGPoint(x: abs(origin.x - left) <= abs(origin.x - right) ? left : right,
                       y: min(max(origin.y, bottom), top))
    }
}

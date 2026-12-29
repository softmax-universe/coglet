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
    /// Where the orb was last dropped, or nil when it was never dragged.
    public var placement: OrbPlacement? {
        get {
            guard let saved = defaults.dictionary(forKey: "floatingOrbPlacement"),
                  let display = saved["display"] as? String, let onRight = saved["onRight"] as? Bool,
                  let height = saved["height"] as? Double else { return nil }
            return OrbPlacement(display: display, onRight: onRight, height: height)
        }
        set {
            let saved: [String: Any]? = newValue.map {
                ["display": $0.display, "onRight": $0.onRight, "height": $0.height]
            }
            defaults.set(saved, forKey: "floatingOrbPlacement")
        }
    }
}

/// A display, named by an identifier that survives restarts.
public struct OrbScreen: Equatable, Sendable {
    public var display: String
    public var frame: CGRect
    public var visibleFrame: CGRect
    public init(display: String, frame: CGRect, visibleFrame: CGRect) {
        self.display = display; self.frame = frame; self.visibleFrame = visibleFrame
    }
}

/// The orb's edge and height on one display, so it survives that display moving or resizing.
public struct OrbPlacement: Equatable, Sendable {
    public var display: String
    public var onRight: Bool
    /// Points above the bottom of the visible frame.
    public var height: Double
    public init(display: String, onRight: Bool, height: Double) {
        self.display = display; self.onRight = onRight; self.height = height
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

    public static func placement(of origin: CGPoint, on screen: OrbScreen) -> OrbPlacement {
        let visible = screen.visibleFrame
        let point = snapped(origin, in: visible)
        return OrbPlacement(display: screen.display, onRight: point.x > visible.minX + margin,
                            height: Double(point.y - visible.minY))
    }

    /// The saved spot, snapped to its display, or nil when that display is gone.
    public static func restored(_ placement: OrbPlacement, on screens: [OrbScreen]) -> CGPoint? {
        guard let visible = screens.first(where: { $0.display == placement.display })?.visibleFrame else { return nil }
        return snapped(CGPoint(x: placement.onRight ? visible.maxX : visible.minX,
                               y: visible.minY + CGFloat(placement.height)), in: visible)
    }
}

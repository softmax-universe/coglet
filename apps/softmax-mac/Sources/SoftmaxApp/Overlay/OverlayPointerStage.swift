import AppKit
import CoreGraphics
import Foundation
import QuartzCore

// MARK: - Closed Tone Palette & Highlight Styles

/// Closed `overlay-tone` palette matching `overlay.catalog.v1.json`.
public enum OverlayToneToken: String, CaseIterable, Equatable, Sendable, Codable {
    case ink
    case mint
    case amber
    case coral
    case sky
    case violet
    case grey

    public var color: NSColor {
        switch self {
        case .ink:
            return NSColor(srgbRed: 0.09, green: 0.14, blue: 0.11, alpha: 0.96)
        case .mint:
            return NSColor(srgbRed: 0.13, green: 0.72, blue: 0.48, alpha: 0.96)
        case .amber:
            return NSColor(srgbRed: 0.92, green: 0.64, blue: 0.10, alpha: 0.96)
        case .coral:
            return NSColor(srgbRed: 0.91, green: 0.34, blue: 0.30, alpha: 0.96)
        case .sky:
            return NSColor(srgbRed: 0.16, green: 0.56, blue: 0.92, alpha: 0.96)
        case .violet:
            return NSColor(srgbRed: 0.53, green: 0.35, blue: 0.88, alpha: 0.96)
        case .grey:
            return NSColor(srgbRed: 0.42, green: 0.47, blue: 0.45, alpha: 0.94)
        }
    }

    /// High-contrast stroke color used when macOS Reduce Motion is enabled.
    public var highContrastColor: NSColor {
        switch self {
        case .ink:
            return NSColor(srgbRed: 0.02, green: 0.04, blue: 0.03, alpha: 1.0)
        case .mint:
            return NSColor(srgbRed: 0.04, green: 0.84, blue: 0.52, alpha: 1.0)
        case .amber:
            return NSColor(srgbRed: 1.00, green: 0.72, blue: 0.00, alpha: 1.0)
        case .coral:
            return NSColor(srgbRed: 1.00, green: 0.24, blue: 0.22, alpha: 1.0)
        case .sky:
            return NSColor(srgbRed: 0.05, green: 0.62, blue: 1.00, alpha: 1.0)
        case .violet:
            return NSColor(srgbRed: 0.64, green: 0.42, blue: 1.00, alpha: 1.0)
        case .grey:
            return NSColor(srgbRed: 0.20, green: 0.24, blue: 0.22, alpha: 1.0)
        }
    }
}

/// Closed `overlay-highlight.style` enum matching `overlay.catalog.v1.json`.
public enum OverlayHighlightStyle: String, CaseIterable, Equatable, Sendable, Codable {
    case circle
    case underline
    case box
    case arrow
}

// MARK: - Float-Free Integer Milli-Coordinates

/// Validated float-free normalized display coordinate (`0...10000`).
public struct OverlayMilliPoint: Equatable, Sendable {
    public let xMilli: Int
    public let yMilli: Int

    public init(xMilli: Int, yMilli: Int) throws {
        guard (OverlayLimits.minMilli...OverlayLimits.maxMilli).contains(xMilli) else {
            throw OverlayError.invalidArgument("x_milli \(xMilli) out of range 0...10000")
        }
        guard (OverlayLimits.minMilli...OverlayLimits.maxMilli).contains(yMilli) else {
            throw OverlayError.invalidArgument("y_milli \(yMilli) out of range 0...10000")
        }
        self.xMilli = xMilli
        self.yMilli = yMilli
    }

    /// Converts milli-coordinates into points within a flipped display canvas (`(0,0)` top-left).
    public func point(in canvasSize: CGSize) -> CGPoint {
        CGPoint(
            x: (CGFloat(xMilli) * canvasSize.width) / CGFloat(OverlayLimits.maxMilli),
            y: (CGFloat(yMilli) * canvasSize.height) / CGFloat(OverlayLimits.maxMilli)
        )
    }
}

/// Validated float-free normalized display rectangle (`x, y: 0...10000`, `w, h: 1...10000`).
public struct OverlayMilliRect: Equatable, Sendable {
    public let x: Int
    public let y: Int
    public let w: Int
    public let h: Int

    public init(x: Int, y: Int, w: Int, h: Int) throws {
        guard (OverlayLimits.minMilli...OverlayLimits.maxMilli).contains(x) else {
            throw OverlayError.invalidArgument("rect_milli.x \(x) out of range 0...10000")
        }
        guard (OverlayLimits.minMilli...OverlayLimits.maxMilli).contains(y) else {
            throw OverlayError.invalidArgument("rect_milli.y \(y) out of range 0...10000")
        }
        guard (OverlayLimits.minExtent...OverlayLimits.maxExtent).contains(w) else {
            throw OverlayError.invalidArgument("rect_milli.w \(w) out of range 1...10000")
        }
        guard (OverlayLimits.minExtent...OverlayLimits.maxExtent).contains(h) else {
            throw OverlayError.invalidArgument("rect_milli.h \(h) out of range 1...10000")
        }
        self.x = x
        self.y = y
        self.w = w
        self.h = h
    }

    public func rect(in canvasSize: CGSize) -> CGRect {
        let scale = CGFloat(OverlayLimits.maxMilli)
        return CGRect(
            x: (CGFloat(x) * canvasSize.width) / scale,
            y: (CGFloat(y) * canvasSize.height) / scale,
            width: max(1, (CGFloat(w) * canvasSize.width) / scale),
            height: max(1, (CGFloat(h) * canvasSize.height) / scale)
        )
    }

    public func displayRect(in display: OverlayDisplayDescriptor) -> OverlayDisplayRect {
        let local = rect(in: display.frame.size)
        return OverlayDisplayRect(
            displayID: display.displayID,
            x: Int64((display.frame.origin.x + local.origin.x).rounded()),
            y: Int64((display.frame.origin.y + local.origin.y).rounded()),
            width: UInt64(max(1, min(32_768, Int(local.size.width.rounded())))),
            height: UInt64(max(1, min(32_768, Int(local.size.height.rounded())))),
            scaleMilli: display.scaleMilli
        )
    }
}

// MARK: - Reduce Motion Policy & Animation Plan

public struct OverlayAnimationPlan: Equatable, Sendable {
    public let animated: Bool
    public let durationSeconds: Double
    public let highContrastOutline: Bool
    public let strokeWidth: CGFloat

    public static func forPointer(reduceMotion: Bool) -> OverlayAnimationPlan {
        if reduceMotion {
            return OverlayAnimationPlan(
                animated: false,
                durationSeconds: 0.0,
                highContrastOutline: true,
                strokeWidth: 3.5
            )
        }
        return OverlayAnimationPlan(
            animated: true,
            durationSeconds: 0.32,
            highContrastOutline: false,
            strokeWidth: 2.0
        )
    }

    public static func forHighlight(reduceMotion: Bool) -> OverlayAnimationPlan {
        if reduceMotion {
            return OverlayAnimationPlan(
                animated: false,
                durationSeconds: 0.0,
                highContrastOutline: true,
                strokeWidth: 4.0
            )
        }
        return OverlayAnimationPlan(
            animated: true,
            durationSeconds: 0.28,
            highContrastOutline: false,
            strokeWidth: 2.5
        )
    }
}

// MARK: - Stage State Snapshots

public struct OverlayPointerState: Equatable, Sendable {
    public let id: String
    public let displayID: UInt64
    public let point: OverlayMilliPoint
    public let label: String?
    public let durationMS: UInt64
    public let resolvedPosition: CGPoint
    public let animationPlan: OverlayAnimationPlan
    public var isPaused: Bool
    public var isVisible: Bool
}

public struct OverlayHighlightState: Equatable, Sendable {
    public let id: String
    public let displayID: UInt64
    public let rect: OverlayMilliRect
    public let style: OverlayHighlightStyle
    public let tone: OverlayToneToken
    public let label: String?
    public let anchorWindow: String?
    public let baseFrame: CGRect
    public var scrollOffset: CGVector
    public let animationPlan: OverlayAnimationPlan
    public var isPaused: Bool
    public var isVisible: Bool

    public var effectiveFrame: CGRect {
        baseFrame.offsetBy(dx: scrollOffset.dx, dy: scrollOffset.dy)
    }
}

// MARK: - Overlay Pointer & Highlight Stage (Core Animation)

/// Renders smooth Core Animation companion pointer flights (`overlay.point`) and region
/// highlights (`overlay.highlight`) onto each display's transparent `OverlayCanvasView`.
/// Under macOS Reduce Motion, all motion collapses to instant high-contrast placement.
@MainActor
public final class OverlayPointerStage {
    private let reduceMotionProvider: @MainActor () -> Bool
    private var pointerStates: [String: OverlayPointerState] = [:]
    private var highlightStates: [String: OverlayHighlightState] = [:]
    private var pointerLayers: [String: CALayer] = [:]
    private var highlightLayers: [String: CALayer] = [:]
    private var lastPointerPositionByDisplay: [UInt64: CGPoint] = [:]
    private var globalPaused = false

    public init(
        reduceMotionProvider: @escaping @MainActor () -> Bool = {
            NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        }
    ) {
        self.reduceMotionProvider = reduceMotionProvider
    }

    public var isPaused: Bool {
        globalPaused
    }

    public var activePointers: [String: OverlayPointerState] {
        pointerStates
    }

    public var activeHighlights: [String: OverlayHighlightState] {
        highlightStates
    }

    /// Shows or moves a companion pointer on `canvas` with smooth flight (or instant high-contrast
    /// placement when Reduce Motion is enabled).
    @discardableResult
    public func showPointer(
        id: String,
        display: OverlayDisplayDescriptor,
        point: OverlayMilliPoint,
        label: String?,
        durationMS: UInt64,
        on canvas: OverlayCanvasView,
        initiallyVisible: Bool = true
    ) -> OverlayPointerState {
        let reduceMotion = reduceMotionProvider()
        let plan = OverlayAnimationPlan.forPointer(reduceMotion: reduceMotion)
        let target = point.point(in: display.frame.size)
        let start = lastPointerPositionByDisplay[display.displayID] ?? CGPoint(
            x: display.frame.size.width * 0.5,
            y: display.frame.size.height * 0.5
        )
        lastPointerPositionByDisplay[display.displayID] = target

        let container = pointerLayers[id] ?? makePointerLayer(label: label, plan: plan)
        if pointerLayers[id] == nil {
            pointerLayers[id] = container
        } else {
            updatePointerAppearance(container, label: label, plan: plan)
        }

        if container.superlayer !== canvas.layer {
            container.removeFromSuperlayer()
            canvas.layer?.addSublayer(container)
        }

        container.isHidden = !initiallyVisible
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        container.position = target
        CATransaction.commit()

        container.removeAllAnimations()
        if plan.animated && initiallyVisible {
            let flight = CABasicAnimation(keyPath: "position")
            flight.fromValue = NSValue(point: start)
            flight.toValue = NSValue(point: target)
            flight.duration = plan.durationSeconds
            flight.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            container.add(flight, forKey: "overlay.pointer.flight")
        }

        if globalPaused {
            freezeLayer(container)
        }

        let state = OverlayPointerState(
            id: id,
            displayID: display.displayID,
            point: point,
            label: label,
            durationMS: durationMS,
            resolvedPosition: target,
            animationPlan: plan,
            isPaused: globalPaused,
            isVisible: initiallyVisible
        )
        pointerStates[id] = state
        return state
    }

    /// Draws an animated region highlight (`circle`, `underline`, `box`, or `arrow`) using
    /// the closed `OverlayToneToken` palette. Collapses to instant high-contrast outline under Reduce Motion.
    @discardableResult
    public func showHighlight(
        id: String,
        display: OverlayDisplayDescriptor,
        rect: OverlayMilliRect,
        style: OverlayHighlightStyle,
        tone: OverlayToneToken,
        label: String?,
        anchorWindow: String?,
        on canvas: OverlayCanvasView,
        initiallyVisible: Bool = true
    ) -> OverlayHighlightState {
        let reduceMotion = reduceMotionProvider()
        let plan = OverlayAnimationPlan.forHighlight(reduceMotion: reduceMotion)
        let resolvedFrame = rect.rect(in: display.frame.size)

        highlightLayers[id]?.removeFromSuperlayer()

        let container = makeHighlightLayer(
            frame: resolvedFrame,
            style: style,
            tone: tone,
            label: label,
            plan: plan,
            animate: plan.animated && initiallyVisible
        )
        container.isHidden = !initiallyVisible
        canvas.layer?.addSublayer(container)
        highlightLayers[id] = container

        if globalPaused {
            freezeLayer(container)
        }

        let state = OverlayHighlightState(
            id: id,
            displayID: display.displayID,
            rect: rect,
            style: style,
            tone: tone,
            label: label,
            anchorWindow: anchorWindow,
            baseFrame: resolvedFrame,
            scrollOffset: .zero,
            animationPlan: plan,
            isPaused: globalPaused,
            isVisible: initiallyVisible
        )
        highlightStates[id] = state
        return state
    }

    /// Reveals a staged (speech-paced) pointer or highlight without recreating its geometry.
    public func revealItem(id: String) {
        if var pointer = pointerStates[id] {
            pointer.isVisible = true
            pointerStates[id] = pointer
            if let layer = pointerLayers[id] {
                layer.isHidden = false
                if pointer.animationPlan.animated && !pointer.isPaused {
                    let fade = CABasicAnimation(keyPath: "opacity")
                    fade.fromValue = 0.0
                    fade.toValue = 1.0
                    fade.duration = 0.18
                    layer.add(fade, forKey: "overlay.pointer.reveal")
                }
            }
        }
        if var highlight = highlightStates[id] {
            highlight.isVisible = true
            highlightStates[id] = highlight
            if let layer = highlightLayers[id] {
                layer.isHidden = false
                if highlight.animationPlan.animated && !highlight.isPaused,
                   let shape = layer.sublayers?.first as? CAShapeLayer {
                    let draw = CABasicAnimation(keyPath: "strokeEnd")
                    draw.fromValue = 0.0
                    draw.toValue = 1.0
                    draw.duration = highlight.animationPlan.durationSeconds
                    draw.timingFunction = CAMediaTimingFunction(name: .easeOut)
                    shape.add(draw, forKey: "overlay.highlight.reveal")
                }
            }
        }
    }

    /// Applies a scroll-follower delta translation to an anchored highlight.
    public func applyScrollOffset(_ offset: CGVector, to id: String) {
        guard var state = highlightStates[id] else { return }
        state.scrollOffset = offset
        highlightStates[id] = state
        if let layer = highlightLayers[id] {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer.frame = state.effectiveFrame
            CATransaction.commit()
        }
    }

    /// Hides or shows an anchored highlight (e.g. when its target window closes or changes Space).
    public func setHighlightVisibility(_ visible: Bool, for id: String) {
        guard var state = highlightStates[id] else { return }
        state.isVisible = visible
        highlightStates[id] = state
        highlightLayers[id]?.isHidden = !visible
    }

    /// Pauses animations at the current stroke boundary WITHOUT wiping live marks.
    public func pause(id: String? = nil) {
        if let id {
            if var p = pointerStates[id] {
                p.isPaused = true
                pointerStates[id] = p
                if let layer = pointerLayers[id] { freezeLayer(layer) }
            }
            if var h = highlightStates[id] {
                h.isPaused = true
                highlightStates[id] = h
                if let layer = highlightLayers[id] { freezeLayer(layer) }
            }
        } else {
            globalPaused = true
            for key in pointerStates.keys {
                pointerStates[key]?.isPaused = true
                if let layer = pointerLayers[key] { freezeLayer(layer) }
            }
            for key in highlightStates.keys {
                highlightStates[key]?.isPaused = true
                if let layer = highlightLayers[key] { freezeLayer(layer) }
            }
        }
    }

    /// Resumes paused animations cleanly from the frozen boundary.
    public func resume(id: String? = nil) {
        if let id {
            if var p = pointerStates[id] {
                p.isPaused = false
                pointerStates[id] = p
                if let layer = pointerLayers[id] { unfreezeLayer(layer) }
            }
            if var h = highlightStates[id] {
                h.isPaused = false
                highlightStates[id] = h
                if let layer = highlightLayers[id] { unfreezeLayer(layer) }
            }
        } else {
            globalPaused = false
            for key in pointerStates.keys {
                pointerStates[key]?.isPaused = false
                if let layer = pointerLayers[key] { unfreezeLayer(layer) }
            }
            for key in highlightStates.keys {
                highlightStates[key]?.isPaused = false
                if let layer = highlightLayers[key] { unfreezeLayer(layer) }
            }
        }
    }

    /// Removes a single pointer or highlight by ID.
    @discardableResult
    public func remove(id: String) -> Bool {
        var removed = false
        if pointerStates.removeValue(forKey: id) != nil {
            pointerLayers.removeValue(forKey: id)?.removeFromSuperlayer()
            removed = true
        }
        if highlightStates.removeValue(forKey: id) != nil {
            highlightLayers.removeValue(forKey: id)?.removeFromSuperlayer()
            removed = true
        }
        return removed
    }

    /// Clears all live pointers and highlights immediately.
    public func clearAll() {
        for layer in pointerLayers.values { layer.removeFromSuperlayer() }
        for layer in highlightLayers.values { layer.removeFromSuperlayer() }
        pointerLayers.removeAll()
        highlightLayers.removeAll()
        pointerStates.removeAll()
        highlightStates.removeAll()
        globalPaused = false
    }

    /// Inspectable Core Animation key count for deterministic Reduce Motion tests.
    public func activeAnimationCount(for id: String) -> Int {
        if let layer = pointerLayers[id] {
            return (layer.animationKeys()?.count ?? 0)
        }
        if let layer = highlightLayers[id] {
            let own = layer.animationKeys()?.count ?? 0
            let child = layer.sublayers?.reduce(0) { $0 + ($1.animationKeys()?.count ?? 0) } ?? 0
            return own + child
        }
        return 0
    }

    // MARK: - Core Animation Layer Builders

    private func makePointerLayer(label: String?, plan: OverlayAnimationPlan) -> CALayer {
        let container = CALayer()
        container.bounds = CGRect(x: 0, y: 0, width: 28, height: 28)
        container.anchorPoint = CGPoint(x: 0.15, y: 0.15)
        updatePointerAppearance(container, label: label, plan: plan)
        return container
    }

    private func updatePointerAppearance(_ container: CALayer, label: String?, plan: OverlayAnimationPlan) {
        container.sublayers?.forEach { $0.removeFromSuperlayer() }

        let cursor = CAShapeLayer()
        let path = CGMutablePath()
        path.move(to: CGPoint(x: 4, y: 4))
        path.addLine(to: CGPoint(x: 4, y: 24))
        path.addLine(to: CGPoint(x: 10, y: 18))
        path.addLine(to: CGPoint(x: 19, y: 18))
        path.closeSubpath()
        cursor.path = path
        cursor.fillColor = (plan.highContrastOutline ? OverlayToneToken.mint.highContrastColor : OverlayToneToken.mint.color).cgColor
        cursor.strokeColor = NSColor.white.cgColor
        cursor.lineWidth = plan.strokeWidth
        cursor.lineJoin = .round
        container.addSublayer(cursor)

        if let label, !label.isEmpty {
            let badge = makeLabelLayer(
                text: label, tone: .ink, highContrast: plan.highContrastOutline,
                minimumWidth: 56, maximumWidth: 240
            )
            badge.frame.origin = CGPoint(x: 24, y: 12)
            container.addSublayer(badge)
        }
    }

    private func makeHighlightLayer(
        frame: CGRect,
        style: OverlayHighlightStyle,
        tone: OverlayToneToken,
        label: String?,
        plan: OverlayAnimationPlan,
        animate: Bool
    ) -> CALayer {
        let container = CALayer()
        container.frame = frame

        let shape = CAShapeLayer()
        let localBounds = CGRect(origin: .zero, size: frame.size)
        shape.frame = localBounds
        shape.path = highlightPath(for: style, in: localBounds)
        shape.fillColor = (style == .box || style == .circle)
            ? tone.color.withAlphaComponent(plan.highContrastOutline ? 0.16 : 0.08).cgColor
            : NSColor.clear.cgColor
        shape.strokeColor = (plan.highContrastOutline ? tone.highContrastColor : tone.color).cgColor
        shape.lineWidth = plan.strokeWidth
        shape.lineCap = .round
        shape.lineJoin = .round

        if plan.highContrastOutline {
            let halo = CAShapeLayer()
            halo.frame = localBounds
            halo.path = shape.path
            halo.fillColor = NSColor.clear.cgColor
            halo.strokeColor = NSColor.white.withAlphaComponent(0.92).cgColor
            halo.lineWidth = plan.strokeWidth + 2.5
            halo.lineCap = .round
            halo.lineJoin = .round
            container.addSublayer(halo)
        }

        container.addSublayer(shape)

        if animate {
            let draw = CABasicAnimation(keyPath: "strokeEnd")
            draw.fromValue = 0.0
            draw.toValue = 1.0
            draw.duration = plan.durationSeconds
            draw.timingFunction = CAMediaTimingFunction(name: .easeOut)
            shape.add(draw, forKey: "overlay.highlight.stroke")
        }

        if let label, !label.isEmpty {
            let badge = makeLabelLayer(
                text: label, tone: tone, highContrast: plan.highContrastOutline,
                minimumWidth: 60, maximumWidth: 280
            )
            badge.frame.origin = CGPoint(x: 0, y: -28)
            container.addSublayer(badge)
        }

        return container
    }

    private func highlightPath(for style: OverlayHighlightStyle, in bounds: CGRect) -> CGPath {
        switch style {
        case .circle:
            return CGPath(ellipseIn: bounds, transform: nil)
        case .box:
            let radius = min(8, min(bounds.width, bounds.height) * 0.2)
            return CGPath(roundedRect: bounds, cornerWidth: radius, cornerHeight: radius, transform: nil)
        case .underline:
            let path = CGMutablePath()
            let y = max(1, bounds.height - 2)
            path.move(to: CGPoint(x: 0, y: y))
            path.addLine(to: CGPoint(x: bounds.width, y: y))
            return path
        case .arrow:
            let path = CGMutablePath()
            let start = CGPoint(x: 0, y: 0)
            let tip = CGPoint(x: bounds.width, y: bounds.height)
            path.move(to: start)
            path.addLine(to: tip)
            let dx = tip.x - start.x
            let dy = tip.y - start.y
            let length = max(1, hypot(dx, dy))
            let ux = dx / length
            let uy = dy / length
            let head: CGFloat = min(14, max(6, length * 0.25))
            let left = CGPoint(
                x: tip.x - ux * head - uy * (head * 0.55),
                y: tip.y - uy * head + ux * (head * 0.55)
            )
            let right = CGPoint(
                x: tip.x - ux * head + uy * (head * 0.55),
                y: tip.y - uy * head - ux * (head * 0.55)
            )
            path.move(to: left)
            path.addLine(to: tip)
            path.addLine(to: right)
            return path
        }
    }

    private func makeLabelLayer(
        text: String, tone: OverlayToneToken, highContrast: Bool,
        minimumWidth: CGFloat, maximumWidth: CGFloat
    ) -> CALayer {
        // Measure and render the same font, including fallback fonts for wide glyphs.
        let font = NSFont.systemFont(ofSize: 12)
        let label = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: NSColor.white])
        let measuredSize = label.size()
        let width = min(maximumWidth, max(minimumWidth, ceil(measuredSize.width) + 16))
        let textHeight = max(16, ceil(measuredSize.height))
        let pill = CALayer()
        pill.bounds = CGRect(x: 0, y: 0, width: width, height: textHeight + 8)
        pill.cornerRadius = 6
        pill.backgroundColor = (highContrast ? tone.highContrastColor : tone.color).cgColor
        pill.borderWidth = highContrast ? 1.5 : 0.5
        pill.borderColor = NSColor.white.withAlphaComponent(highContrast ? 0.95 : 0.35).cgColor

        let textLayer = CATextLayer()
        textLayer.string = label
        textLayer.font = font
        textLayer.fontSize = font.pointSize
        textLayer.foregroundColor = NSColor.white.cgColor
        textLayer.alignmentMode = .center
        textLayer.contentsScale = NSScreen.main?.backingScaleFactor ?? 2.0
        textLayer.truncationMode = .end
        textLayer.isWrapped = false
        textLayer.frame = pill.bounds.insetBy(dx: 8, dy: 4)
        pill.addSublayer(textLayer)
        return pill
    }

    private func freezeLayer(_ layer: CALayer) {
        guard layer.speed != 0 else { return }
        let pausedTime = layer.convertTime(CACurrentMediaTime(), from: nil)
        layer.speed = 0
        layer.timeOffset = pausedTime
    }

    private func unfreezeLayer(_ layer: CALayer) {
        guard layer.speed == 0 else { return }
        let pausedTime = layer.timeOffset
        layer.speed = 1
        layer.timeOffset = 0
        layer.beginTime = 0
        let timeSincePause = layer.convertTime(CACurrentMediaTime(), from: nil) - pausedTime
        layer.beginTime = timeSincePause
    }
}

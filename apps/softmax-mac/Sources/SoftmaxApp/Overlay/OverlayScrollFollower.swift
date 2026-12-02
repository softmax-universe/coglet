import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

// MARK: - Window Observation Snapshot & Source Protocol

/// Snapshot of an anchored external application window observed via Accessibility (`AXUIElement`).
public struct OverlayWindowSnapshot: Equatable, Sendable {
    public let anchorWindow: String
    public let frame: CGRect
    public let scrollOffset: CGPoint
    public let isOpen: Bool
    public let isVisibleOnCurrentSpace: Bool

    public init(
        anchorWindow: String,
        frame: CGRect,
        scrollOffset: CGPoint = .zero,
        isOpen: Bool = true,
        isVisibleOnCurrentSpace: Bool = true
    ) {
        self.anchorWindow = anchorWindow
        self.frame = frame
        self.scrollOffset = scrollOffset
        self.isOpen = isOpen
        self.isVisibleOnCurrentSpace = isVisibleOnCurrentSpace
    }
}

/// Observation backend for `OverlayScrollFollower`.
/// Production uses `AXOverlayWindowObservationSource` (strictly non-prompting);
/// unit tests inject a deterministic fake source without needing Accessibility TCC grants.
@MainActor
public protocol OverlayWindowObservationSource: AnyObject {
    func isAccessibilityTrusted() -> Bool
    func snapshot(for anchorWindow: String) -> OverlayWindowSnapshot?
    func startObserving(
        anchorWindow: String,
        onChange: @escaping @MainActor (OverlayWindowSnapshot?) -> Void
    ) -> AnyObject?
    func stopObserving(token: AnyObject)
}

// MARK: - Real macOS AXUIElement Scroll & Window Observation Source

@MainActor
public final class AXOverlayWindowObservationSource: OverlayWindowObservationSource {
    private final class ObservationHandle {
        let observer: AXObserver
        let runLoopSource: CFRunLoopSource
        let windowElement: AXUIElement
        let scrollElements: [AXUIElement]
        let anchorWindow: String
        let callback: @MainActor (OverlayWindowSnapshot?) -> Void
        weak var owner: AXOverlayWindowObservationSource?

        init(
            observer: AXObserver,
            runLoopSource: CFRunLoopSource,
            windowElement: AXUIElement,
            scrollElements: [AXUIElement],
            anchorWindow: String,
            owner: AXOverlayWindowObservationSource,
            callback: @escaping @MainActor (OverlayWindowSnapshot?) -> Void
        ) {
            self.observer = observer
            self.runLoopSource = runLoopSource
            self.windowElement = windowElement
            self.scrollElements = scrollElements
            self.anchorWindow = anchorWindow
            self.owner = owner
            self.callback = callback
        }
    }

    private var activeHandles: [ObjectIdentifier: ObservationHandle] = [:]

    public init() {}

    /// Strictly read-only trust check: NEVER prompts the user for Accessibility permission.
    public func isAccessibilityTrusted() -> Bool {
        AXIsProcessTrusted()
    }

    public func snapshot(for anchorWindow: String) -> OverlayWindowSnapshot? {
        guard isAccessibilityTrusted(), let match = findWindowElement(matching: anchorWindow) else {
            return nil
        }
        return readSnapshot(windowElement: match.window, anchorWindow: anchorWindow)
    }

    public func startObserving(
        anchorWindow: String,
        onChange: @escaping @MainActor (OverlayWindowSnapshot?) -> Void
    ) -> AnyObject? {
        guard isAccessibilityTrusted(), let match = findWindowElement(matching: anchorWindow) else {
            return nil
        }

        var observerRef: AXObserver?
        let status = AXObserverCreate(match.pid, { _, _, notification, refcon in
            guard let refcon else { return }
            let handle = Unmanaged<ObservationHandle>.fromOpaque(refcon).takeUnretainedValue()
            let destroyed = (notification as String) == (kAXUIElementDestroyedNotification as String)
            Task { @MainActor in
                if destroyed {
                    handle.callback(nil)
                } else {
                    let snap = handle.owner?.readSnapshot(
                        windowElement: handle.windowElement,
                        anchorWindow: handle.anchorWindow
                    )
                    handle.callback(snap)
                }
            }
        }, &observerRef)

        guard status == .success, let observer = observerRef else {
            return nil
        }

        let scrollElements = findScrollBars(in: match.window)
        let runLoopSource = AXObserverGetRunLoopSource(observer)
        let handle = ObservationHandle(
            observer: observer,
            runLoopSource: runLoopSource,
            windowElement: match.window,
            scrollElements: scrollElements,
            anchorWindow: anchorWindow,
            owner: self,
            callback: onChange
        )
        let refcon = Unmanaged.passUnretained(handle).toOpaque()

        AXObserverAddNotification(observer, match.window, kAXUIElementDestroyedNotification as CFString, refcon)
        AXObserverAddNotification(observer, match.window, kAXMovedNotification as CFString, refcon)
        AXObserverAddNotification(observer, match.window, kAXResizedNotification as CFString, refcon)
        for bar in scrollElements {
            AXObserverAddNotification(observer, bar, kAXValueChangedNotification as CFString, refcon)
        }

        CFRunLoopAddSource(CFRunLoopGetMain(), runLoopSource, .commonModes)
        activeHandles[ObjectIdentifier(handle)] = handle
        return handle
    }

    public func stopObserving(token: AnyObject) {
        guard let handle = token as? ObservationHandle else { return }
        activeHandles.removeValue(forKey: ObjectIdentifier(handle))
        AXObserverRemoveNotification(handle.observer, handle.windowElement, kAXUIElementDestroyedNotification as CFString)
        AXObserverRemoveNotification(handle.observer, handle.windowElement, kAXMovedNotification as CFString)
        AXObserverRemoveNotification(handle.observer, handle.windowElement, kAXResizedNotification as CFString)
        for bar in handle.scrollElements {
            AXObserverRemoveNotification(handle.observer, bar, kAXValueChangedNotification as CFString)
        }
        CFRunLoopRemoveSource(CFRunLoopGetMain(), handle.runLoopSource, .commonModes)
    }

    private func findWindowElement(matching anchorWindow: String) -> (pid: pid_t, window: AXUIElement)? {
        for app in NSWorkspace.shared.runningApplications {
            let bundleMatch = app.bundleIdentifier == anchorWindow
            let nameMatch = app.localizedName == anchorWindow
            let appElement = AXUIElementCreateApplication(app.processIdentifier)
            var windowsRef: CFTypeRef?
            guard AXUIElementCopyAttributeValue(appElement, kAXWindowsAttribute as CFString, &windowsRef) == .success,
                  let windows = windowsRef as? [AXUIElement] else {
                continue
            }
            for window in windows {
                let title = copyStringAttribute(window, attribute: kAXTitleAttribute as CFString)
                if bundleMatch || nameMatch || title == anchorWindow {
                    return (app.processIdentifier, window)
                }
            }
        }
        return nil
    }

    private func readSnapshot(windowElement: AXUIElement, anchorWindow: String) -> OverlayWindowSnapshot? {
        var posRef: CFTypeRef?
        var sizeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(windowElement, kAXPositionAttribute as CFString, &posRef) == .success,
              AXUIElementCopyAttributeValue(windowElement, kAXSizeAttribute as CFString, &sizeRef) == .success,
              let posValue = posRef, CFGetTypeID(posValue) == AXValueGetTypeID(),
              let sizeValue = sizeRef, CFGetTypeID(sizeValue) == AXValueGetTypeID() else {
            return nil
        }

        var origin = CGPoint.zero
        var size = CGSize.zero
        AXValueGetValue(unsafeDowncast(posValue, to: AXValue.self), .cgPoint, &origin)
        AXValueGetValue(unsafeDowncast(sizeValue, to: AXValue.self), .cgSize, &size)

        let scroll = readScrollOffset(in: windowElement, fallbackSize: size)
        return OverlayWindowSnapshot(
            anchorWindow: anchorWindow,
            frame: CGRect(origin: origin, size: size),
            scrollOffset: scroll,
            isOpen: true,
            isVisibleOnCurrentSpace: true
        )
    }

    private func findScrollBars(in windowElement: AXUIElement) -> [AXUIElement] {
        var result: [AXUIElement] = []
        var childrenRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(windowElement, kAXChildrenAttribute as CFString, &childrenRef) == .success,
              let children = childrenRef as? [AXUIElement] else {
            return result
        }
        for child in children.prefix(32) {
            if let role = copyStringAttribute(child, attribute: kAXRoleAttribute as CFString),
               role == (kAXScrollAreaRole as String) {
                for barAttr in [kAXVerticalScrollBarAttribute, kAXHorizontalScrollBarAttribute] {
                    var barRef: CFTypeRef?
                    if AXUIElementCopyAttributeValue(child, barAttr as CFString, &barRef) == .success,
                       let bar = barRef, CFGetTypeID(bar) == AXUIElementGetTypeID() {
                        result.append(unsafeDowncast(bar, to: AXUIElement.self))
                    }
                }
            }
        }
        return result
    }

    private func readScrollOffset(in windowElement: AXUIElement, fallbackSize: CGSize) -> CGPoint {
        var xRatio: CGFloat = 0
        var yRatio: CGFloat = 0
        for bar in findScrollBars(in: windowElement) {
            var valRef: CFTypeRef?
            guard AXUIElementCopyAttributeValue(bar, kAXValueAttribute as CFString, &valRef) == .success,
                  let number = valRef as? NSNumber else {
                continue
            }
            let orientation = copyStringAttribute(bar, attribute: kAXOrientationAttribute as CFString)
            if orientation == (kAXHorizontalOrientationValue as String) {
                xRatio = CGFloat(number.doubleValue)
            } else {
                yRatio = CGFloat(number.doubleValue)
            }
        }
        return CGPoint(x: xRatio * fallbackSize.width, y: yRatio * fallbackSize.height)
    }

    private func copyStringAttribute(_ element: AXUIElement, attribute: CFString) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, attribute, &value) == .success else { return nil }
        return value as? String
    }
}

// MARK: - Overlay Scroll Follower

/// Optional `AXUIElement` scroll watcher that translates window-anchored overlay highlights
/// by live scroll/window movement deltas and hides marks when the target window closes
/// or leaves the active Space.
@MainActor
public final class OverlayScrollFollower {
    public struct AnchorState: Equatable, Sendable {
        public let overlayID: String
        public let anchorWindow: String
        public let initialFrame: CGRect
        public let initialScrollOffset: CGPoint
        public var currentTranslation: CGVector
        public var isHidden: Bool
    }

    private struct Binding {
        var state: AnchorState
        var observationToken: AnyObject?
    }

    private let source: any OverlayWindowObservationSource
    private var bindings: [String: Binding] = [:]

    /// Called whenever an anchored highlight should translate by `(dx, dy)` relative to its initial frame.
    public var onOffsetChanged: (@MainActor (String, CGVector) -> Void)?
    /// Called when an anchored highlight should hide or reappear (e.g. Space switch or close).
    public var onVisibilityChanged: (@MainActor (String, Bool) -> Void)?
    /// Called when the target anchored window closes permanently.
    public var onWindowClosed: (@MainActor (String) -> Void)?

    public init(source: any OverlayWindowObservationSource = AXOverlayWindowObservationSource()) {
        self.source = source
    }

    public var isAccessibilityAvailable: Bool {
        source.isAccessibilityTrusted()
    }

    public func anchorState(for overlayID: String) -> AnchorState? {
        bindings[overlayID]?.state
    }

    public var activeAnchorCount: Int {
        bindings.count
    }

    /// Attaches a scroll/window watcher for `overlayID` anchored to `anchorWindow`.
    /// Returns `true` if Accessibility is trusted and the target window was bound;
    /// returns `false` cleanly (degrading to static placement) when Accessibility is unavailable.
    @discardableResult
    public func attach(overlayID: String, anchorWindow: String) -> Bool {
        detach(overlayID: overlayID)
        guard source.isAccessibilityTrusted(),
              let initial = source.snapshot(for: anchorWindow),
              initial.isOpen else {
            return false
        }

        let state = AnchorState(
            overlayID: overlayID,
            anchorWindow: anchorWindow,
            initialFrame: initial.frame,
            initialScrollOffset: initial.scrollOffset,
            currentTranslation: .zero,
            isHidden: !initial.isVisibleOnCurrentSpace
        )

        let token = source.startObserving(anchorWindow: anchorWindow) { [weak self] snapshot in
            self?.handleObservationUpdate(overlayID: overlayID, snapshot: snapshot)
        }
        bindings[overlayID] = Binding(state: state, observationToken: token)

        if state.isHidden {
            onVisibilityChanged?(overlayID, false)
        }
        return true
    }

    /// Processes a live snapshot update (used both by AX notifications and deterministic tests).
    public func handleObservationUpdate(overlayID: String, snapshot: OverlayWindowSnapshot?) {
        guard var binding = bindings[overlayID] else { return }

        guard let snapshot, snapshot.isOpen else {
            if !binding.state.isHidden {
                binding.state.isHidden = true
                bindings[overlayID] = binding
                onVisibilityChanged?(overlayID, false)
            }
            detach(overlayID: overlayID)
            onWindowClosed?(overlayID)
            return
        }

        let shouldHide = !snapshot.isVisibleOnCurrentSpace
        if binding.state.isHidden != shouldHide {
            binding.state.isHidden = shouldHide
            onVisibilityChanged?(overlayID, !shouldHide)
        }

        // Window translation adds directly; content scroll moves anchored marks opposite the scroll offset.
        let windowDX = snapshot.frame.origin.x - binding.state.initialFrame.origin.x
        let windowDY = snapshot.frame.origin.y - binding.state.initialFrame.origin.y
        let scrollDX = snapshot.scrollOffset.x - binding.state.initialScrollOffset.x
        let scrollDY = snapshot.scrollOffset.y - binding.state.initialScrollOffset.y
        let translation = CGVector(dx: windowDX - scrollDX, dy: windowDY - scrollDY)

        if binding.state.currentTranslation != translation {
            binding.state.currentTranslation = translation
            bindings[overlayID] = binding
            onOffsetChanged?(overlayID, translation)
        } else {
            bindings[overlayID] = binding
        }
    }

    public func detach(overlayID: String) {
        guard let removed = bindings.removeValue(forKey: overlayID) else { return }
        if let token = removed.observationToken {
            source.stopObserving(token: token)
        }
    }

    public func detachAll() {
        let all = bindings
        bindings.removeAll()
        for binding in all.values {
            if let token = binding.observationToken {
                source.stopObserving(token: token)
            }
        }
    }
}

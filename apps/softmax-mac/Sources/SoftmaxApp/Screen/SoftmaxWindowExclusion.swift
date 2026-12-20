import Foundation
import AppKit
import CoreGraphics
import ScreenCaptureKit

/// Sendable snapshot of a system window used for deterministic self-exclusion checks
/// without requiring live `SCWindow` instances.
public struct CapturableWindowDescriptor: Equatable, Sendable {
    public let windowID: CGWindowID
    public let owningProcessID: pid_t
    public let bundleIdentifier: String?

    public init(windowID: CGWindowID, owningProcessID: pid_t, bundleIdentifier: String? = nil) {
        self.windowID = windowID
        self.owningProcessID = owningProcessID
        self.bundleIdentifier = bundleIdentifier
    }
}

/// Concurrency-safe registry tracking every Softmax-owned `NSWindow` / `NSPanel`
/// (Face, orb, PTT HUD, menu extra, overlays, consent cards) so `ScreenCaptureKit`
/// always excludes Softmax UI from captured frames.
///
/// Slice S3a (`Overlay/`) registers and unregisters overlay panels through
/// `SoftmaxWindowExclusionRegistry.shared.register(windowNumber:)` /
/// `unregister(windowNumber:)` or the `@MainActor` `NSWindow` convenience overloads.
public final class SoftmaxWindowExclusionRegistry: @unchecked Sendable {
    public static let shared = SoftmaxWindowExclusionRegistry()

    public static let softmaxBundleIdentifier = "com.softmax.app"

    private let lock = NSLock()
    private var explicitWindowNumbers: Set<Int> = []
    private var weakWindows = NSHashTable<NSWindow>.weakObjects()

    public init() {}

    /// Registers a raw AppKit window number for capture exclusion.
    /// Non-positive window numbers (unallocated windows) are ignored.
    public func register(windowNumber: Int) {
        guard windowNumber > 0 else { return }
        lock.lock()
        explicitWindowNumbers.insert(windowNumber)
        lock.unlock()
    }

    /// Unregisters a previously registered window number.
    public func unregister(windowNumber: Int) {
        guard windowNumber > 0 else { return }
        lock.lock()
        explicitWindowNumbers.remove(windowNumber)
        lock.unlock()
    }

    /// Snapshot of all explicitly registered window numbers.
    public var excludedWindowNumbers: Set<Int> {
        lock.lock()
        let snapshot = explicitWindowNumbers
        lock.unlock()
        return snapshot
    }

    /// Snapshot of all explicitly registered window numbers as `CGWindowID`s.
    public var excludedWindowIDs: Set<CGWindowID> {
        Set(excludedWindowNumbers.compactMap { number -> CGWindowID? in
            guard number > 0, number <= Int(CGWindowID.max) else { return nil }
            return CGWindowID(number)
        })
    }

    /// Removes all explicit and weak registrations (intended for tests and teardown).
    public func removeAll() {
        lock.lock()
        explicitWindowNumbers.removeAll()
        weakWindows.removeAllObjects()
        lock.unlock()
    }

    /// Registers an AppKit `NSWindow` / `NSPanel` on the main actor.
    /// Tracks both its current `windowNumber` (if allocated) and a weak reference
    /// so lazily allocated window numbers are also caught at capture time.
    @MainActor
    public func register(_ window: NSWindow) {
        let number = window.windowNumber
        lock.lock()
        if number > 0 {
            explicitWindowNumbers.insert(number)
        }
        weakWindows.add(window)
        lock.unlock()
    }

    /// Unregisters an AppKit `NSWindow` / `NSPanel` on the main actor.
    @MainActor
    public func unregister(_ window: NSWindow) {
        let number = window.windowNumber
        lock.lock()
        if number > 0 {
            explicitWindowNumbers.remove(number)
        }
        weakWindows.remove(window)
        lock.unlock()
    }

    /// Returns the union of explicitly registered window numbers, live tracked `NSWindow`s,
    /// and (when `includeApplicationWindows` is true) every window owned by `NSApp`.
    @MainActor
    public func currentExcludedWindowNumbers(includeApplicationWindows: Bool = true) -> Set<Int> {
        lock.lock()
        var result = explicitWindowNumbers
        let tracked = weakWindows.allObjects
        lock.unlock()

        for window in tracked where window.windowNumber > 0 {
            result.insert(window.windowNumber)
        }
        if includeApplicationWindows, let app = NSApp {
            for window in app.windows where window.windowNumber > 0 {
                result.insert(window.windowNumber)
            }
        }
        return result
    }

    /// Deterministic exclusion check used by both unit tests and live `SCContentFilter` construction.
    public func shouldExclude(
        windowID: CGWindowID,
        owningProcessID: pid_t? = nil,
        bundleIdentifier: String? = nil,
        additionalExcludedWindowNumbers: Set<Int> = [],
        selfProcessID: pid_t = ProcessInfo.processInfo.processIdentifier,
        selfBundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) -> Bool {
        let number = Int(windowID)
        if excludedWindowNumbers.contains(number) || additionalExcludedWindowNumbers.contains(number) {
            return true
        }
        if let owningProcessID, owningProcessID == selfProcessID {
            return true
        }
        if let bundleIdentifier, !bundleIdentifier.isEmpty {
            if bundleIdentifier == Self.softmaxBundleIdentifier {
                return true
            }
            if let selfBundleIdentifier, !selfBundleIdentifier.isEmpty, bundleIdentifier == selfBundleIdentifier {
                return true
            }
        }
        return false
    }

    /// Partitions candidate windows into included (capturable) and excluded (Softmax-owned) lists.
    public func filterExcludedWindows(
        _ windows: [CapturableWindowDescriptor],
        additionalExcludedWindowNumbers: Set<Int> = [],
        selfProcessID: pid_t = ProcessInfo.processInfo.processIdentifier,
        selfBundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) -> (included: [CapturableWindowDescriptor], excluded: [CapturableWindowDescriptor]) {
        var included: [CapturableWindowDescriptor] = []
        var excluded: [CapturableWindowDescriptor] = []
        included.reserveCapacity(windows.count)

        for window in windows {
            if shouldExclude(
                windowID: window.windowID,
                owningProcessID: window.owningProcessID,
                bundleIdentifier: window.bundleIdentifier,
                additionalExcludedWindowNumbers: additionalExcludedWindowNumbers,
                selfProcessID: selfProcessID,
                selfBundleIdentifier: selfBundleIdentifier
            ) {
                excluded.append(window)
            } else {
                included.append(window)
            }
        }
        return (included: included, excluded: excluded)
    }

    /// Selects every Softmax-owned `SCWindow` from a `ScreenCaptureKit` shareable window list.
    public func excludedSCWindows(
        from shareableWindows: [SCWindow],
        includeApplicationWindows: Bool = true
    ) async -> [SCWindow] {
        let mainActorNumbers = await MainActor.run {
            currentExcludedWindowNumbers(includeApplicationWindows: includeApplicationWindows)
        }
        let selfPID = ProcessInfo.processInfo.processIdentifier
        let selfBundleID = Bundle.main.bundleIdentifier
        return shareableWindows.filter { window in
            shouldExclude(
                windowID: window.windowID,
                owningProcessID: window.owningApplication?.processID,
                bundleIdentifier: window.owningApplication?.bundleIdentifier,
                additionalExcludedWindowNumbers: mainActorNumbers,
                selfProcessID: selfPID,
                selfBundleIdentifier: selfBundleID
            )
        }
    }

    /// Builds a display `SCContentFilter` excluding every Softmax-owned window.
    public func makeDisplayFilter(
        display: SCDisplay,
        shareableWindows: [SCWindow],
        includeApplicationWindows: Bool = true
    ) async -> SCContentFilter {
        let excluded = await excludedSCWindows(
            from: shareableWindows,
            includeApplicationWindows: includeApplicationWindows
        )
        return SCContentFilter(display: display, excludingWindows: excluded)
    }

    /// Builds a single-window `SCContentFilter`, refusing to capture any Softmax-owned window.
    public func makeWindowFilter(
        window: SCWindow,
        includeApplicationWindows: Bool = true
    ) async throws -> SCContentFilter {
        let mainActorNumbers = await MainActor.run {
            currentExcludedWindowNumbers(includeApplicationWindows: includeApplicationWindows)
        }
        if shouldExclude(
            windowID: window.windowID,
            owningProcessID: window.owningApplication?.processID,
            bundleIdentifier: window.owningApplication?.bundleIdentifier,
            additionalExcludedWindowNumbers: mainActorNumbers
        ) {
            throw ScreenPerceptionError.permissionDenied
        }
        return SCContentFilter(desktopIndependentWindow: window)
    }
}

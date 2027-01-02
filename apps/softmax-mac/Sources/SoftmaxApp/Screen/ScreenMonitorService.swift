import AppKit
import CoreMedia
import CoreVideo
@preconcurrency import ScreenCaptureKit

/// Watches the main display with a small, slow `SCStream` while asked to. Frames are hashed on
/// arrival and dropped. The stream keeps at most its queue depth, so no stale frames pile up.
public final class ScreenMonitorService: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    public static let width = 320
    public static let height = 200

    private let queue = DispatchQueue(label: "com.softmax.app.screen-monitor", qos: .utility)
    private let lock = NSLock()
    private var log = ScreenChangeLog()
    private var active: SCStream?
    private var poll: Task<Void, Never>?
    private var generation = 0
    private var framesPerSecond = 0
    private let metadata: any ActiveWindowMetadataProvider
    private let exclusion: SoftmaxWindowExclusionRegistry

    public init(metadata: any ActiveWindowMetadataProvider = LiveActiveWindowMetadataProvider(),
                exclusion: SoftmaxWindowExclusionRegistry = .shared) {
        self.metadata = metadata
        self.exclusion = exclusion
        super.init()
    }

    public static func now() -> TimeInterval { ProcessInfo.processInfo.systemUptime }

    /// Frames per second while watching, 0 while not.
    public var rate: Int { lock.withLock { framesPerSecond } }

    public func changes(seconds: TimeInterval) -> [ScreenChangeLog.Change] {
        lock.withLock {
            log.expire(now: Self.now())
            return log.since(seconds, now: Self.now())
        }
    }

    /// Nil while not watching.
    public func latest() -> (secondsAgo: Int?, regions: Int)? {
        lock.withLock {
            guard framesPerSecond > 0 else { return nil }
            log.expire(now: Self.now())
            guard let last = log.changes.last else { return (nil, 0) }
            return (max(0, Int(Self.now() - last.at)), last.tiles.count)
        }
    }

    /// False when macOS did not start the stream. Needs Screen Recording; never asks for it.
    public func start(framesPerSecond rate: Int) async -> Bool {
        let rate = min(5, max(2, rate))
        let ticket = stop()
        guard CGPreflightScreenCaptureAccess(), let shown = await currentFilter() else { return false }
        let configuration = SCStreamConfiguration()
        configuration.width = Self.width
        configuration.height = Self.height
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(rate))
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.queueDepth = 3
        configuration.showsCursor = false
        nonisolated(unsafe) let created = SCStream(filter: shown, configuration: configuration, delegate: self)
        do {
            try created.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
            try await created.startCapture()
        } catch { return false }
        let installed = lock.withLock { () -> Bool in
            // Stopped, started again or cancelled while macOS was starting this one.
            guard generation == ticket, !Task.isCancelled else { return false }
            active = created
            framesPerSecond = rate
            poll = Task { [weak self] in await self?.follow(ticket) }
            return true
        }
        if !installed { try? await created.stopCapture() }
        return installed
    }

    /// Stops and forgets everything. Returns the ticket of the next start.
    @discardableResult
    public func stop() -> Int {
        let (old, task, ticket) = lock.withLock { () -> (SCStream?, Task<Void, Never>?, Int) in
            defer { active = nil; poll = nil; framesPerSecond = 0; log = ScreenChangeLog(); generation += 1 }
            return (active, poll, generation + 1)
        }
        task?.cancel()
        if let old {
            nonisolated(unsafe) let ended = old
            Task { try? await ended.stopCapture() }
        }
        return ticket
    }

    /// Notes the window in front, and keeps new Softmax and private windows out of the frames.
    private func follow(_ ticket: Int) async {
        var tick = 0
        while !Task.isCancelled {
            let covered = Self.showsPrivateWindow()
            lock.withLock { log.check(at: Self.now(), hidden: covered) }
            if let window = try? await metadata.activeWindowMetadata() {
                let hidden = window.isPrivateWindow || PrivateWindowPolicy.default.isPrivate(
                    bundleID: window.appBundleID, windowTitle: window.windowTitle)
                lock.withLock {
                    guard generation == ticket else { return }
                    log.setFront(hidden ? nil : (String(window.appName.prefix(64)), String(window.windowTitle.prefix(120))),
                                 at: Self.now())
                }
            }
            tick += 1
            if tick % 3 == 0, let current = lock.withLock({ active }), let shown = await currentFilter() {
                try? await current.updateContentFilter(shown)
            }
            try? await Task.sleep(for: .seconds(1))
        }
    }

    private static func showsPrivateWindow() -> Bool {
        showsPrivateWindow(CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) {
            NSRunningApplication(processIdentifier: $0)?.bundleIdentifier ?? ""
        }
    }

    /// Whether a private window is on any display. No list counts as one. Low windows are left
    /// out: a password manager's menu bar icon is one, and is always there.
    static func showsPrivateWindow(_ windows: [[String: Any]]?, bundleID: (pid_t) -> String) -> Bool {
        guard let windows else { return true }
        return windows.contains { window in
            guard (window[kCGWindowAlpha as String] as? NSNumber)?.doubleValue != 0,
                  let bounds = window[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary), rect.height > 40,
                  let pid = (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value else { return false }
            return PrivateWindowPolicy.default.isPrivate(
                bundleID: bundleID(pid), windowTitle: window[kCGWindowName as String] as? String ?? "")
        }
    }

    private func currentFilter() async -> SCContentFilter? {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
              let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() })
                ?? content.displays.first else { return nil }
        var hidden = await exclusion.excludedSCWindows(from: content.windows)
        let known = Set(hidden.map(\.windowID))
        hidden += content.windows.filter {
            !known.contains($0.windowID) && PrivateWindowPolicy.default.isPrivate(
                bundleID: $0.owningApplication?.bundleIdentifier ?? "", windowTitle: $0.title ?? "")
        }
        return SCContentFilter(display: display, excludingWindows: hidden)
    }

    public func stream(_ stream: SCStream, didOutputSampleBuffer buffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, buffer.isValid, let pixels = CMSampleBufferGetImageBuffer(buffer),
              CVPixelBufferLockBaseAddress(pixels, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixels) else { return }
        let height = CVPixelBufferGetHeight(pixels), stride = CVPixelBufferGetBytesPerRow(pixels)
        let hashes = ScreenTileHash.hashes(UnsafeRawBufferPointer(start: base, count: stride * height),
            width: CVPixelBufferGetWidth(pixels), height: height, bytesPerRow: stride)
        // Asked after the frame was made, so a window that is in it is listed.
        let covered = Self.showsPrivateWindow()
        lock.withLock {
            guard stream === self.active else { return }
            let now = Self.now()
            log.check(at: now, hidden: covered)
            log.add(hashes, at: now)
        }
    }

    public func stream(_ stream: SCStream, didStopWithError error: Error) {
        if lock.withLock({ stream === self.active }) { stop() }
    }
}

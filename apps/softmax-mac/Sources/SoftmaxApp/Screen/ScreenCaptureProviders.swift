import Foundation
import AppKit
import ApplicationServices
import CoreGraphics
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import CogletTypes
import CogletSurface

/// Injectable Screen Recording TCC permission boundary.
public protocol ScreenRecordingPermissionProvider: Sendable {
    /// Non-prompting preflight check (`CGPreflightScreenCaptureAccess`).
    func hasPermission() -> Bool
    /// Explicit user-initiated prompt (`CGRequestScreenCaptureAccess`).
    func requestPermission() -> Bool
}

public struct LiveScreenRecordingPermissionProvider: ScreenRecordingPermissionProvider, Sendable {
    public init() {}

    public func hasPermission() -> Bool {
        CGPreflightScreenCaptureAccess()
    }

    public func requestPermission() -> Bool {
        CGRequestScreenCaptureAccess()
    }
}

/// Raw metadata snapshot of the active window returned before privacy redaction.
public struct ActiveWindowMetadata: Sendable, Equatable {
    public let displayID: UInt64
    public let windowID: CGWindowID?
    public let owningProcessID: pid_t?
    public let appBundleID: String
    public let appName: String
    public let windowTitle: String
    public let bounds: RectPx
    public let hasDocumentURL: Bool
    public let isPrivateWindow: Bool

    public init(
        displayID: UInt64,
        windowID: CGWindowID? = nil,
        owningProcessID: pid_t? = nil,
        appBundleID: String,
        appName: String,
        windowTitle: String,
        bounds: RectPx,
        hasDocumentURL: Bool = false,
        isPrivateWindow: Bool = false
    ) {
        self.displayID = displayID
        self.windowID = windowID
        self.owningProcessID = owningProcessID
        self.appBundleID = appBundleID
        self.appName = appName
        self.windowTitle = windowTitle
        self.bounds = bounds
        self.hasDocumentURL = hasDocumentURL
        self.isPrivateWindow = isPrivateWindow
    }
}

/// Metadata-only active window provider (never captures pixels or requests Screen Recording TCC).
public protocol ActiveWindowMetadataProvider: Sendable {
    func activeWindowMetadata() async throws -> ActiveWindowMetadata
}

/// Live macOS metadata provider using `NSWorkspace`, `CGWindowListCopyWindowInfo`, and `AXDocument`.
public struct LiveActiveWindowMetadataProvider: ActiveWindowMetadataProvider, Sendable {
    public init() {}

    public func activeWindowMetadata() async throws -> ActiveWindowMetadata {
        await MainActor.run {
            let mainScreen = NSScreen.main ?? NSScreen.screens.first
            let mainDisplayID = Self.displayID(for: mainScreen)
            let mainScale = Double(mainScreen?.backingScaleFactor ?? 1.0)
            let mainCGBounds = CGDisplayBounds(CGDirectDisplayID(truncatingIfNeeded: mainDisplayID))
            let fallbackBounds = RectPx.clamped(
                displayID: mainDisplayID,
                x: Double(mainCGBounds.origin.x),
                y: Double(mainCGBounds.origin.y),
                width: Double(mainCGBounds.size.width > 0 ? mainCGBounds.size.width : (mainScreen?.frame.size.width ?? 1)),
                height: Double(mainCGBounds.size.height > 0 ? mainCGBounds.size.height : (mainScreen?.frame.size.height ?? 1)),
                scaleFactor: mainScale
            )

            guard let frontApp = NSWorkspace.shared.frontmostApplication else {
                return ActiveWindowMetadata(
                    displayID: mainDisplayID,
                    windowID: nil,
                    owningProcessID: nil,
                    appBundleID: "",
                    appName: "",
                    windowTitle: "",
                    bounds: fallbackBounds,
                    hasDocumentURL: false,
                    isPrivateWindow: false
                )
            }

            let pid = frontApp.processIdentifier
            let bundleID = frontApp.bundleIdentifier ?? ""
            let appName = frontApp.localizedName ?? ""

            var windowID: CGWindowID?
            var windowTitle = ""
            var bounds = fallbackBounds
            var resolvedDisplayID = mainDisplayID

            if let infoList = CGWindowListCopyWindowInfo(
                [.optionOnScreenOnly, .excludeDesktopElements],
                kCGNullWindowID
            ) as? [[String: Any]] {
                for entry in infoList {
                    guard let ownerPID = entry[kCGWindowOwnerPID as String] as? pid_t,
                          ownerPID == pid,
                          let layer = entry[kCGWindowLayer as String] as? Int,
                          layer == 0 else {
                        continue
                    }
                    if let number = entry[kCGWindowNumber as String] as? UInt32 {
                        windowID = CGWindowID(number)
                    }
                    if let name = entry[kCGWindowName as String] as? String {
                        windowTitle = name
                    }
                    if let boundsDict = entry[kCGWindowBounds as String] as? NSDictionary,
                       let cgRect = CGRect(dictionaryRepresentation: boundsDict),
                       cgRect.width >= 1, cgRect.height >= 1 {
                        let screen = Self.screenContaining(rect: cgRect) ?? mainScreen
                        resolvedDisplayID = Self.displayID(for: screen)
                        let scale = Double(screen?.backingScaleFactor ?? 1.0)
                        bounds = RectPx.clamped(
                            displayID: resolvedDisplayID,
                            x: Double(cgRect.origin.x),
                            y: Double(cgRect.origin.y),
                            width: Double(cgRect.size.width),
                            height: Double(cgRect.size.height),
                            scaleFactor: scale
                        )
                    }
                    break
                }
            }

            // Check AX title / AXDocument presence without reading file contents.
            let appElement = AXUIElementCreateApplication(pid)
            var focusedRef: CFTypeRef?
            var hasDocumentURL = false
            if AXUIElementCopyAttributeValue(appElement, kAXFocusedWindowAttribute as CFString, &focusedRef) == .success,
               let focusedRef,
               CFGetTypeID(focusedRef) == AXUIElementGetTypeID() {
                let winEl = unsafeDowncast(focusedRef, to: AXUIElement.self)
                if windowTitle.isEmpty {
                    var titleRef: CFTypeRef?
                    if AXUIElementCopyAttributeValue(winEl, kAXTitleAttribute as CFString, &titleRef) == .success,
                       let titleStr = titleRef as? String {
                        windowTitle = titleStr
                    }
                }
                var docRef: CFTypeRef?
                if AXUIElementCopyAttributeValue(winEl, kAXDocumentAttribute as CFString, &docRef) == .success {
                    if let docStr = docRef as? String {
                        hasDocumentURL = LiveFrontmostDocumentProvider.parseAXDocumentURL(docStr) != nil
                    } else if let url = docRef as? URL {
                        hasDocumentURL = url.isFileURL
                    }
                }
            }

            return ActiveWindowMetadata(
                displayID: resolvedDisplayID,
                windowID: windowID,
                owningProcessID: pid,
                appBundleID: bundleID,
                appName: appName,
                windowTitle: windowTitle,
                bounds: bounds,
                hasDocumentURL: hasDocumentURL,
                isPrivateWindow: false
            )
        }
    }

    @MainActor
    private static func displayID(for screen: NSScreen?) -> UInt64 {
        guard let screen,
              let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else {
            return UInt64(CGMainDisplayID())
        }
        return number.uint64Value
    }

    @MainActor
    private static func screenContaining(rect cgRect: CGRect) -> NSScreen? {
        let screens = NSScreen.screens
        let displayRects: [(displayID: UInt64, bounds: CGRect)] = screens.map { screen in
            let id = displayID(for: screen)
            return (displayID: id, bounds: CGDisplayBounds(CGDirectDisplayID(truncatingIfNeeded: id)))
        }
        guard let matchedID = displayIDContaining(cgRect: cgRect, displayBounds: displayRects) else {
            return nil
        }
        return screens.first { displayID(for: $0) == matchedID }
    }

    /// Matches a CoreGraphics top-left `kCGWindowBounds` rectangle against CoreGraphics
    /// `CGDisplayBounds` rectangles (both in global top-left coordinates).
    internal static func displayIDContaining(
        cgRect: CGRect,
        displayBounds: [(displayID: UInt64, bounds: CGRect)]
    ) -> UInt64? {
        let center = CGPoint(x: cgRect.midX, y: cgRect.midY)
        if let exact = displayBounds.first(where: { $0.bounds.contains(center) }) {
            return exact.displayID
        }
        // Fallback for windows whose center lies slightly off-screen: largest intersection area.
        var bestID: UInt64?
        var bestArea: CGFloat = 0
        for candidate in displayBounds {
            let intersection = cgRect.intersection(candidate.bounds)
            if !intersection.isNull && !intersection.isEmpty {
                let area = intersection.width * intersection.height
                if area > bestArea {
                    bestArea = area
                    bestID = candidate.displayID
                }
            }
        }
        return bestID
    }
}

/// Encoded frame bytes + metadata returned by a single on-demand capture sample.
public struct CapturedFramePayload: Sendable, Equatable {
    public let imageData: Data
    public let mime: ScreenImageMime
    public let widthPx: UInt64
    public let heightPx: UInt64
    public let bounds: RectPx
    public let appBundleID: String
    public let windowTitle: String
    public let fingerprint: UInt64

    public init(
        imageData: Data,
        mime: ScreenImageMime,
        widthPx: UInt64,
        heightPx: UInt64,
        bounds: RectPx,
        appBundleID: String,
        windowTitle: String,
        fingerprint: UInt64
    ) {
        self.imageData = imageData
        self.mime = mime
        self.widthPx = widthPx
        self.heightPx = heightPx
        self.bounds = bounds
        self.appBundleID = appBundleID
        self.windowTitle = windowTitle
        self.fingerprint = fingerprint
    }
}

/// Injectable pixel-capture boundary (live implementation uses `ScreenCaptureKit`).
public protocol ScreenFrameCaptureProvider: Sendable {
    func captureSample(
        scope: ScreenCaptureScope,
        maxEdgePx: UInt64,
        activeWindow: ActiveWindowMetadata,
        exclusionRegistry: SoftmaxWindowExclusionRegistry
    ) async throws -> CapturedFramePayload
}

/// Live on-demand `ScreenCaptureKit` capture provider.
/// Always builds `SCContentFilter` through `SoftmaxWindowExclusionRegistry` so Softmax UI
/// never leaks into captured frames. Never starts continuous recording streams.
public struct LiveScreenCaptureKitProvider: ScreenFrameCaptureProvider, Sendable {
    public let preferredMime: ScreenImageMime
    public let jpegQuality: Double

    private let privateWindowPolicy: PrivateWindowPolicy

    public init(preferredMime: ScreenImageMime = .jpeg, jpegQuality: Double = 0.82,
                privateWindowPolicy: PrivateWindowPolicy = .default) {
        self.privateWindowPolicy = privateWindowPolicy
        self.preferredMime = preferredMime
        self.jpegQuality = max(0.1, min(1.0, jpegQuality))
    }

    public func captureSample(
        scope: ScreenCaptureScope,
        maxEdgePx: UInt64,
        activeWindow: ActiveWindowMetadata,
        exclusionRegistry: SoftmaxWindowExclusionRegistry
    ) async throws -> CapturedFramePayload {
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        } catch {
            throw ScreenPerceptionError.permissionDenied
        }

        let filter: SCContentFilter
        let sourceWidthPt: Double
        let sourceHeightPt: Double
        let captureBounds: RectPx
        let scaleFactor: Double
        var appBundleID = activeWindow.appBundleID
        var windowTitle = activeWindow.windowTitle

        switch scope {
        case .activeWindow:
            guard let targetWindowID = activeWindow.windowID,
                  let scWindow = content.windows.first(where: { $0.windowID == targetWindowID }) else {
                throw ScreenPerceptionError.notFound
            }
            filter = try await exclusionRegistry.makeWindowFilter(window: scWindow)
            sourceWidthPt = max(1, Double(scWindow.frame.width))
            sourceHeightPt = max(1, Double(scWindow.frame.height))
            scaleFactor = Double(activeWindow.bounds.scaleMilli) / 1000.0
            captureBounds = activeWindow.bounds

        case .window(let windowID):
            guard let scWindow = content.windows.first(where: { $0.windowID == windowID }) else {
                throw ScreenPerceptionError.notFound
            }
            appBundleID = scWindow.owningApplication?.bundleIdentifier ?? ""
            windowTitle = scWindow.title ?? ""
            guard !privateWindowPolicy.isPrivate(bundleID: appBundleID, windowTitle: windowTitle) else {
                throw ScreenPerceptionError.permissionDenied
            }
            filter = try await exclusionRegistry.makeWindowFilter(window: scWindow)
            sourceWidthPt = max(1, Double(scWindow.frame.width))
            sourceHeightPt = max(1, Double(scWindow.frame.height))
            let frame = scWindow.frame
            let center = CGPoint(x: frame.midX, y: frame.midY)
            let displayID = content.displays.first(where: { $0.frame.contains(center) })?.displayID
                ?? CGMainDisplayID()
            scaleFactor = await MainActor.run { Self.scaleFactor(for: displayID) }
            captureBounds = RectPx.clamped(displayID: UInt64(displayID),
                x: Double(frame.origin.x), y: Double(frame.origin.y),
                width: Double(frame.width), height: Double(frame.height), scaleFactor: scaleFactor)

        case .activeDisplay, .cursorDisplay:
            let targetDisplayID: CGDirectDisplayID
            if scope == .cursorDisplay {
                targetDisplayID = await MainActor.run { Self.cursorDisplayID() }
            } else {
                targetDisplayID = CGDirectDisplayID(truncatingIfNeeded: activeWindow.displayID)
            }
            guard let display = content.displays.first(where: { $0.displayID == targetDisplayID })
                    ?? content.displays.first else {
                throw ScreenPerceptionError.unavailable
            }
            // A password manager or private window behind the front one is left out too.
            let hidden = content.windows.filter {
                privateWindowPolicy.isPrivate(bundleID: $0.owningApplication?.bundleIdentifier ?? "",
                                              windowTitle: $0.title ?? "")
            }
            let excluded = await exclusionRegistry.excludedSCWindows(from: content.windows)
            filter = SCContentFilter(display: display, excludingWindows: excluded
                + hidden.filter { window in !excluded.contains { $0.windowID == window.windowID } })
            sourceWidthPt = max(1, Double(display.width))
            sourceHeightPt = max(1, Double(display.height))
            let resolvedDisplayID = display.displayID
            let displayScale = await MainActor.run { Self.scaleFactor(for: resolvedDisplayID) }
            scaleFactor = displayScale
            captureBounds = RectPx.clamped(
                displayID: UInt64(resolvedDisplayID),
                x: Double(display.frame.origin.x),
                y: Double(display.frame.origin.y),
                width: Double(display.frame.size.width),
                height: Double(display.frame.size.height),
                scaleFactor: displayScale
            )
        }

        let nativeWidthPx = max(1.0, (sourceWidthPt * scaleFactor).rounded())
        let nativeHeightPx = max(1.0, (sourceHeightPt * scaleFactor).rounded())
        let scaled = Self.scaledDimensions(
            width: nativeWidthPx,
            height: nativeHeightPx,
            maxEdgePx: maxEdgePx
        )

        let config = SCStreamConfiguration()
        config.width = Int(scaled.width)
        config.height = Int(scaled.height)
        config.scalesToFit = true
        config.showsCursor = false

        let cgImage: CGImage
        do {
            cgImage = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        } catch {
            throw ScreenPerceptionError.unavailable
        }

        let encodedData = try Self.encode(cgImage: cgImage, mime: preferredMime, jpegQuality: jpegQuality)
        let fingerprint = FrameSettleSampler.pixelFingerprint(of: cgImage)
        let actualWidth = max(1, min(UInt64(cgImage.width), ScreenCaptureArgs.maxEdgePxCap))
        let actualHeight = max(1, min(UInt64(cgImage.height), ScreenCaptureArgs.maxEdgePxCap))

        return CapturedFramePayload(
            imageData: encodedData,
            mime: preferredMime,
            widthPx: actualWidth,
            heightPx: actualHeight,
            bounds: captureBounds,
            appBundleID: appBundleID,
            windowTitle: windowTitle,
            fingerprint: fingerprint
        )
    }

    internal static func scaledDimensions(
        width: Double,
        height: Double,
        maxEdgePx: UInt64
    ) -> (width: UInt64, height: UInt64) {
        let cap = Double(max(1, min(maxEdgePx, ScreenCaptureArgs.maxEdgePxCap)))
        let safeW = max(1.0, width)
        let safeH = max(1.0, height)
        let longest = max(safeW, safeH)
        let ratio = longest > cap ? cap / longest : 1.0
        let outW = max(1, min(UInt64((safeW * ratio).rounded()), ScreenCaptureArgs.maxEdgePxCap))
        let outH = max(1, min(UInt64((safeH * ratio).rounded()), ScreenCaptureArgs.maxEdgePxCap))
        return (outW, outH)
    }

    internal static func encode(cgImage: CGImage, mime: ScreenImageMime, jpegQuality: Double) throws -> Data {
        let uti: CFString = (mime == .jpeg ? UTType.jpeg.identifier : UTType.png.identifier) as CFString
        let mutableData = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(mutableData, uti, 1, nil) else {
            throw ScreenPerceptionError.internalError
        }
        var properties: [CFString: Any] = [:]
        if mime == .jpeg {
            properties[kCGImageDestinationLossyCompressionQuality] = jpegQuality
        }
        CGImageDestinationAddImage(destination, cgImage, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            throw ScreenPerceptionError.internalError
        }
        return mutableData as Data
    }

    @MainActor
    private static func cursorDisplayID() -> CGDirectDisplayID {
        let mouse = NSEvent.mouseLocation
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(mouse) }),
           let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber {
            return CGDirectDisplayID(number.uint32Value)
        }
        return CGMainDisplayID()
    }

    @MainActor
    private static func scaleFactor(for displayID: CGDirectDisplayID) -> Double {
        for screen in NSScreen.screens {
            if let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
               CGDirectDisplayID(number.uint32Value) == displayID {
                return Double(screen.backingScaleFactor)
            }
        }
        return Double(NSScreen.main?.backingScaleFactor ?? 1.0)
    }
}

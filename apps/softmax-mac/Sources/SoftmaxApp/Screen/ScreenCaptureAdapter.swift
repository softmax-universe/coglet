import Foundation
import AppKit
import ApplicationServices
import CoreGraphics
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import CogletTypes
import CogletSurface

/// Digest-pinned loader for `apps/softmax-mac/Resources/Catalogs/screen.catalog.v1.json`.
public enum ScreenPerceptionCatalog {
    public static let sha256Pin = "8ccf3072cf5cefb5e4836099801bd73493a0c627f597bbe87fa21fa7b8c7ddf5"

    public static func load(
        from url: URL,
        contractProfile: SurfaceContractProfile = .surface01
    ) throws -> TrustedExtensionCatalog {
        let data = try Data(contentsOf: url)
        return try load(jsonBytes: Array(data), contractProfile: contractProfile)
    }

    public static func load(
        jsonBytes: [UInt8],
        contractProfile: SurfaceContractProfile = .surface01
    ) throws -> TrustedExtensionCatalog {
        try TrustedExtensionCatalog(
            json: jsonBytes,
            sha256: sha256Pin,
            contractProfile: contractProfile
        )
    }
}

/// Capture scope enum matching `screen-capture-args.scope`.
public enum ScreenCaptureScope: String, Sendable, Equatable, CaseIterable {
    case activeDisplay = "active_display"
    case activeWindow = "active_window"
    case cursorDisplay = "cursor_display"
}

/// Capture trigger enum matching `screen-frame-ready.trigger`.
public enum ScreenCaptureTrigger: String, Sendable, Equatable, CaseIterable {
    case ptt = "ptt"
    case action = "action"
}

/// Validated response for `screen.active_window` (`screen-active-window`).
public struct ScreenActiveWindowResult: Sendable, Equatable {
    public static let maxTextBytes = 256

    public let displayID: UInt64
    public let appBundleID: String
    public let appName: String
    public let windowTitle: String
    public let bounds: RectPx
    public let hasDocumentURL: Bool
    public let privateWindow: Bool

    public init(
        displayID: UInt64,
        appBundleID: String,
        appName: String,
        windowTitle: String,
        bounds: RectPx,
        hasDocumentURL: Bool,
        privateWindow: Bool
    ) throws {
        guard appBundleID.utf8.count <= Self.maxTextBytes,
              appName.utf8.count <= Self.maxTextBytes,
              windowTitle.utf8.count <= Self.maxTextBytes else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.displayID = displayID
        self.appBundleID = appBundleID
        self.appName = appName
        self.windowTitle = privateWindow ? "" : windowTitle
        self.bounds = bounds
        self.hasDocumentURL = privateWindow ? false : hasDocumentURL
        self.privateWindow = privateWindow
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(
            cborValue,
            required: [
                "display_id", "app_bundle_id", "app_name", "window_title",
                "bounds", "has_document_url", "private_window"
            ]
        )
        guard let boundsValue = screenField(entries, "bounds") else {
            throw ScreenPerceptionError.invalidArguments
        }
        try self.init(
            displayID: try screenRequireUnsigned(entries, "display_id"),
            appBundleID: try screenRequireText(entries, "app_bundle_id"),
            appName: try screenRequireText(entries, "app_name"),
            windowTitle: try screenRequireText(entries, "window_title"),
            bounds: try RectPx(cborValue: boundsValue),
            hasDocumentURL: try screenRequireBool(entries, "has_document_url"),
            privateWindow: try screenRequireBool(entries, "private_window")
        )
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("bounds", bounds.cborValue()),
            CBORMapEntry("app_name", .text(appName)),
            CBORMapEntry("display_id", .unsigned(displayID)),
            CBORMapEntry("window_title", .text(windowTitle)),
            CBORMapEntry("app_bundle_id", .text(appBundleID)),
            CBORMapEntry("private_window", .boolean(privateWindow)),
            CBORMapEntry("has_document_url", .boolean(hasDocumentURL))
        ])
    }
}

/// Validated arguments for `screen.capture` (`screen-capture-args`).
public struct ScreenCaptureArgs: Sendable, Equatable {
    public static let minSettleMs: UInt64 = 0
    public static let maxSettleMs: UInt64 = 250
    public static let minEdgePx: UInt64 = 512
    public static let maxEdgePxCap: UInt64 = 2_560

    public let scope: ScreenCaptureScope
    public let settleMs: UInt64
    public let maxEdgePx: UInt64

    public init(
        scope: ScreenCaptureScope,
        settleMs: UInt64 = 120,
        maxEdgePx: UInt64 = 1_536
    ) throws {
        guard (Self.minSettleMs...Self.maxSettleMs).contains(settleMs),
              (Self.minEdgePx...Self.maxEdgePxCap).contains(maxEdgePx) else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.scope = scope
        self.settleMs = settleMs
        self.maxEdgePx = maxEdgePx
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(cborValue, required: ["scope", "settle_ms", "max_edge_px"])
        let scopeRaw = try screenRequireText(entries, "scope")
        guard let scope = ScreenCaptureScope(rawValue: scopeRaw) else {
            throw ScreenPerceptionError.invalidArguments
        }
        let settleMs = try screenRequireUnsigned(entries, "settle_ms")
        let maxEdgePx = try screenRequireUnsigned(entries, "max_edge_px")
        try self.init(scope: scope, settleMs: settleMs, maxEdgePx: maxEdgePx)
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("scope", .text(scope.rawValue)),
            CBORMapEntry("settle_ms", .unsigned(settleMs)),
            CBORMapEntry("max_edge_px", .unsigned(maxEdgePx))
        ])
    }
}

/// Validated outcome for `screen.capture` (`screen-capture-result`).
/// Strictly carries opaque handle metadata only — never raw pixels or base64 bytes.
public struct ScreenCaptureResult: Sendable, Equatable {
    public let frameID: String
    public let sha256: String
    public let mime: ScreenImageMime
    public let widthPx: UInt64
    public let heightPx: UInt64
    public let bounds: RectPx
    public let appBundleID: String
    public let windowTitle: String
    public let expiresMs: UInt64

    public init(
        frameID: String,
        sha256: String,
        mime: ScreenImageMime,
        widthPx: UInt64,
        heightPx: UInt64,
        bounds: RectPx,
        appBundleID: String,
        windowTitle: String,
        expiresMs: UInt64
    ) throws {
        guard screenIsLowerHex(frameID, exactLength: 32),
              screenIsLowerHex(sha256, exactLength: 64),
              (1...ScreenCaptureArgs.maxEdgePxCap).contains(widthPx),
              (1...ScreenCaptureArgs.maxEdgePxCap).contains(heightPx),
              appBundleID.utf8.count <= ScreenActiveWindowResult.maxTextBytes,
              windowTitle.utf8.count <= ScreenActiveWindowResult.maxTextBytes,
              expiresMs <= PrivateFrameStore.defaultTTLMs else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.frameID = frameID
        self.sha256 = sha256
        self.mime = mime
        self.widthPx = widthPx
        self.heightPx = heightPx
        self.bounds = bounds
        self.appBundleID = appBundleID
        self.windowTitle = windowTitle
        self.expiresMs = expiresMs
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(
            cborValue,
            required: [
                "frame_id", "sha256", "mime", "width_px", "height_px",
                "bounds", "app_bundle_id", "window_title", "expires_ms"
            ]
        )
        let mimeRaw = try screenRequireText(entries, "mime")
        guard let mime = ScreenImageMime(rawValue: mimeRaw),
              let boundsValue = screenField(entries, "bounds") else {
            throw ScreenPerceptionError.invalidArguments
        }
        try self.init(
            frameID: try screenRequireText(entries, "frame_id"),
            sha256: try screenRequireText(entries, "sha256"),
            mime: mime,
            widthPx: try screenRequireUnsigned(entries, "width_px"),
            heightPx: try screenRequireUnsigned(entries, "height_px"),
            bounds: try RectPx(cborValue: boundsValue),
            appBundleID: try screenRequireText(entries, "app_bundle_id"),
            windowTitle: try screenRequireText(entries, "window_title"),
            expiresMs: try screenRequireUnsigned(entries, "expires_ms")
        )
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("mime", .text(mime.rawValue)),
            CBORMapEntry("bounds", bounds.cborValue()),
            CBORMapEntry("sha256", .text(sha256)),
            CBORMapEntry("frame_id", .text(frameID)),
            CBORMapEntry("width_px", .unsigned(widthPx)),
            CBORMapEntry("height_px", .unsigned(heightPx)),
            CBORMapEntry("expires_ms", .unsigned(expiresMs)),
            CBORMapEntry("window_title", .text(windowTitle)),
            CBORMapEntry("app_bundle_id", .text(appBundleID))
        ])
    }
}

/// Validated payload for `screen.frame_ready` (`screen-frame-ready`).
public struct ScreenFrameReadyEvent: Sendable, Equatable {
    public let frameID: String
    public let sha256: String
    public let trigger: ScreenCaptureTrigger
    public let bounds: RectPx
    public let appBundleID: String
    public let expiresMs: UInt64

    public init(
        frameID: String,
        sha256: String,
        trigger: ScreenCaptureTrigger,
        bounds: RectPx,
        appBundleID: String,
        expiresMs: UInt64
    ) throws {
        guard screenIsLowerHex(frameID, exactLength: 32),
              screenIsLowerHex(sha256, exactLength: 64),
              appBundleID.utf8.count <= ScreenActiveWindowResult.maxTextBytes,
              expiresMs <= PrivateFrameStore.defaultTTLMs else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.frameID = frameID
        self.sha256 = sha256
        self.trigger = trigger
        self.bounds = bounds
        self.appBundleID = appBundleID
        self.expiresMs = expiresMs
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("bounds", bounds.cborValue()),
            CBORMapEntry("sha256", .text(sha256)),
            CBORMapEntry("trigger", .text(trigger.rawValue)),
            CBORMapEntry("frame_id", .text(frameID)),
            CBORMapEntry("expires_ms", .unsigned(expiresMs)),
            CBORMapEntry("app_bundle_id", .text(appBundleID))
        ])
    }
}

/// Validated payload for `screen.revoked` (`screen-revoked`).
public struct ScreenRevokedEvent: Sendable, Equatable {
    public let reason: ScreenRevocationReason

    public init(reason: ScreenRevocationReason) {
        self.reason = reason
    }

    public func cborValue() -> CBORValue {
        .map([CBORMapEntry("reason", .text(reason.rawValue))])
    }
}

/// Policy identifying password managers, credential vaults, and private browsing windows.
public struct PrivateWindowPolicy: Sendable, Equatable {
    public static let defaultPasswordManagerBundles: Set<String> = [
        "com.1password.1password",
        "com.agilebits.onepassword7",
        "com.agilebits.onepassword-osx",
        "com.1password.browser-helper",
        "com.bitwarden.desktop",
        "com.apple.Passwords",
        "com.apple.keychainaccess",
        "com.lastpass.LastPass",
        "com.dashlane.Dashlane",
        "org.keepassxc.keepassxc",
        "com.strongboxsafe.Strongbox",
        "com.enpass.Enpass"
    ]

    public static let defaultBrowserBundles: Set<String> = [
        "com.apple.Safari",
        "com.apple.SafariTechnologyPreview",
        "com.google.Chrome",
        "com.google.Chrome.canary",
        "com.brave.Browser",
        "com.microsoft.edgemac",
        "org.mozilla.firefox",
        "company.thebrowser.Browser",
        "com.vivaldi.Vivaldi",
        "com.operasoftware.Opera",
        "com.kagi.kagimacOS",
        "app.zen-browser.zen"
    ]

    public static let defaultPrivateTitleMarkers: [String] = [
        "private browsing",
        "— private",
        "- private",
        "(private)",
        "(incognito)",
        "inprivate",
        "incognito"
    ]

    public static let `default` = PrivateWindowPolicy()

    public let privateBundleIDs: Set<String>
    public let browserBundleIDs: Set<String>
    public let privateTitleMarkers: [String]

    public init(
        privateBundleIDs: Set<String> = PrivateWindowPolicy.defaultPasswordManagerBundles,
        browserBundleIDs: Set<String> = PrivateWindowPolicy.defaultBrowserBundles,
        privateTitleMarkers: [String] = PrivateWindowPolicy.defaultPrivateTitleMarkers
    ) {
        self.privateBundleIDs = privateBundleIDs
        self.browserBundleIDs = browserBundleIDs
        self.privateTitleMarkers = privateTitleMarkers
    }

    public func isPrivate(bundleID: String, windowTitle: String, explicitFlag: Bool = false) -> Bool {
        if explicitFlag {
            return true
        }
        let trimmedBundle = bundleID.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedBundle.isEmpty && privateBundleIDs.contains(trimmedBundle) {
            return true
        }
        let lowerTitle = windowTitle.lowercased()
        if !lowerTitle.isEmpty && (trimmedBundle.isEmpty || browserBundleIDs.contains(trimmedBundle)) {
            if privateTitleMarkers.contains(where: { lowerTitle.contains($0) }) {
                return true
            }
        }
        return false
    }
}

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

    public init(preferredMime: ScreenImageMime = .jpeg, jpegQuality: Double = 0.82) {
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
            filter = await exclusionRegistry.makeDisplayFilter(
                display: display,
                shareableWindows: content.windows
            )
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
            appBundleID: activeWindow.appBundleID,
            windowTitle: activeWindow.windowTitle,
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

/// Owner-unicast event sink for `screen.frame_ready` and `screen.revoked`.
public typealias ScreenPerceptionEventHandler = @Sendable (String, CBORValue) -> Void

/// Native macOS adapter implementing `screen.perception` (`screen.active_window`,
/// `screen.capture`, `screen.document`, `screen.frame_ready`, `screen.revoked`).
///
/// Guarantees:
/// - Strict on-demand capture only (no background recording/polling).
/// - Rate-limited to at most 4 admitted captures per 10 seconds per coglet (`resource_exhausted`).
/// - Screen Recording TCC requested only on explicit user opt-in (`requestUserOptInPermission`).
/// - Redacts `window_title` and refuses capture (`permission_denied`) on `private_window=true`.
/// - Zero raw or base64 image bytes ever placed on the CBOR control wire.
/// - Excludes all Softmax windows via `SoftmaxWindowExclusionRegistry`.
public actor ScreenCaptureAdapter {
    public static let maxCapturesPerRateWindow = 4
    public static let rateLimitWindowMs: UInt64 = 10_000

    public let frameStore: PrivateFrameStore
    public let documentReader: ActiveDocumentReader
    public let exclusionRegistry: SoftmaxWindowExclusionRegistry

    private let settleSampler: FrameSettleSampler
    private let permissionProvider: any ScreenRecordingPermissionProvider
    private let windowProvider: any ActiveWindowMetadataProvider
    private let captureProvider: any ScreenFrameCaptureProvider
    private let clock: any ScreenMonotonicClock
    private let privateWindowPolicy: PrivateWindowPolicy

    private var captureEnabled: Bool
    private var observedTCCGranted: Bool
    private var revocationGeneration: UInt64 = 0
    private var captureTimestampsByCoglet: [String: [UInt64]] = [:]
    private var eventHandler: ScreenPerceptionEventHandler?

    public init(
        isCaptureEnabled: Bool = false,
        frameStore: PrivateFrameStore? = nil,
        documentReader: ActiveDocumentReader = ActiveDocumentReader(),
        exclusionRegistry: SoftmaxWindowExclusionRegistry = .shared,
        settleSampler: FrameSettleSampler? = nil,
        permissionProvider: any ScreenRecordingPermissionProvider = LiveScreenRecordingPermissionProvider(),
        windowProvider: any ActiveWindowMetadataProvider = LiveActiveWindowMetadataProvider(),
        captureProvider: any ScreenFrameCaptureProvider = LiveScreenCaptureKitProvider(),
        clock: any ScreenMonotonicClock = SystemScreenMonotonicClock(),
        privateWindowPolicy: PrivateWindowPolicy = .default,
        eventHandler: ScreenPerceptionEventHandler? = nil
    ) {
        self.captureEnabled = isCaptureEnabled
        self.frameStore = frameStore ?? PrivateFrameStore(clock: clock)
        self.documentReader = documentReader
        self.exclusionRegistry = exclusionRegistry
        self.settleSampler = settleSampler ?? FrameSettleSampler(clock: clock)
        self.permissionProvider = permissionProvider
        self.windowProvider = windowProvider
        self.captureProvider = captureProvider
        self.clock = clock
        self.privateWindowPolicy = privateWindowPolicy
        self.observedTCCGranted = isCaptureEnabled && permissionProvider.hasPermission()
        self.eventHandler = eventHandler
    }

    public func setEventHandler(_ handler: ScreenPerceptionEventHandler?) {
        eventHandler = handler
    }

    public func isCaptureEnabled() -> Bool {
        captureEnabled
    }

    /// Explicit user opt-in entry point (e.g. enabling Screen awareness in Settings).
    /// This path combines the Screen Recording consent request with session opt-in.
    @discardableResult
    public func requestUserOptInPermission() async -> Bool {
        let granted = permissionProvider.hasPermission() || permissionProvider.requestPermission()
        captureEnabled = granted
        observedTCCGranted = granted
        return granted
    }

    /// Toggles screen capture policy on/off. Disabling immediately purges cached frames
    /// and emits `screen.revoked {reason: "policy_disabled"}`.
    public func setCaptureEnabled(_ enabled: Bool) async {
        if enabled {
            captureEnabled = true
            if permissionProvider.hasPermission() {
                observedTCCGranted = true
            }
        } else {
            let wasEnabled = captureEnabled
            captureEnabled = false
            revocationGeneration &+= 1
            let purged = await frameStore.purge(reason: .policyDisabled)
            if wasEnabled || purged > 0 {
                emitRevoked(.policyDisabled)
            }
        }
    }

    /// Handles TCC revocation, policy disable, or quit/session teardown immediately.
    public func handleRevocation(reason: ScreenRevocationReason) async {
        switch reason {
        case .tccRevoked:
            observedTCCGranted = false
        case .policyDisabled, .sessionClosed:
            captureEnabled = false
        }
        revocationGeneration &+= 1
        _ = await frameStore.purge(reason: reason)
        emitRevoked(reason)
    }

    /// Cleanly purges cached frames on app quit or session close.
    public func shutdown() async {
        await handleRevocation(reason: .sessionClosed)
    }

    // MARK: - Typed Operations

    /// Implements `screen.active_window` read (metadata only; no pixels, no TCC prompt).
    public func activeWindow() async throws -> ScreenActiveWindowResult {
        let meta = try await windowProvider.activeWindowMetadata()
        let isPrivate = privateWindowPolicy.isPrivate(
            bundleID: meta.appBundleID,
            windowTitle: meta.windowTitle,
            explicitFlag: meta.isPrivateWindow
        )
        let boundedBundle = screenTruncateUTF8(meta.appBundleID, maxBytes: ScreenActiveWindowResult.maxTextBytes).text
        let boundedAppName = screenTruncateUTF8(meta.appName, maxBytes: ScreenActiveWindowResult.maxTextBytes).text
        let boundedTitle = isPrivate
            ? ""
            : screenTruncateUTF8(meta.windowTitle, maxBytes: ScreenActiveWindowResult.maxTextBytes).text

        return try ScreenActiveWindowResult(
            displayID: meta.displayID,
            appBundleID: boundedBundle,
            appName: boundedAppName,
            windowTitle: boundedTitle,
            bounds: meta.bounds,
            hasDocumentURL: isPrivate ? false : meta.hasDocumentURL,
            privateWindow: isPrivate
        )
    }

    /// Implements `screen.capture` action (strict on-demand, rate-limited, self-excluding).
    public func capture(
        args: ScreenCaptureArgs,
        cogletID: String,
        ownerID: String,
        trigger: ScreenCaptureTrigger = .action
    ) async throws -> ScreenCaptureResult {
        guard !cogletID.isEmpty, !ownerID.isEmpty else {
            throw ScreenPerceptionError.invalidArguments
        }
        guard captureEnabled else {
            throw ScreenPerceptionError.permissionDenied
        }

        // Non-prompting Screen Recording TCC check.
        guard permissionProvider.hasPermission() else {
            if observedTCCGranted {
                observedTCCGranted = false
                revocationGeneration &+= 1
                _ = await frameStore.purge(reason: .tccRevoked)
                emitRevoked(.tccRevoked)
            }
            throw ScreenPerceptionError.permissionDenied
        }
        observedTCCGranted = true

        // Snapshot both adapter revocation generation and frameStore grant epoch BEFORE
        // any suspension so a concurrent disable/TCC revocation/shutdown mid-settle
        // cannot be bypassed via actor reentrancy.
        let startRevocationGen = revocationGeneration
        let startEpoch = await frameStore.currentGrantEpoch()
        guard revocationGeneration == startRevocationGen, captureEnabled else {
            throw ScreenPerceptionError.permissionDenied
        }

        // Check active window privacy policy & self-window refusal before admitting capture.
        let meta = try await windowProvider.activeWindowMetadata()
        guard revocationGeneration == startRevocationGen, captureEnabled, permissionProvider.hasPermission() else {
            throw ScreenPerceptionError.permissionDenied
        }
        if privateWindowPolicy.isPrivate(
            bundleID: meta.appBundleID,
            windowTitle: meta.windowTitle,
            explicitFlag: meta.isPrivateWindow
        ) {
            throw ScreenPerceptionError.permissionDenied
        }
        if args.scope == .activeWindow,
           exclusionRegistry.shouldExclude(
            windowID: meta.windowID ?? 0,
            owningProcessID: meta.owningProcessID,
            bundleIdentifier: meta.appBundleID
           ) {
            throw ScreenPerceptionError.permissionDenied
        }

        // Per-coglet sliding window rate limit: <= 4 admitted captures / 10 seconds.
        try admitCaptureRateLimit(cogletID: cogletID)

        // Bounded 0..250 ms settle sampling before committing the frame.
        let provider = captureProvider
        let registry = exclusionRegistry
        let settled = try await settleSampler.sample(settleMs: args.settleMs) {
            let payload = try await provider.captureSample(
                scope: args.scope,
                maxEdgePx: args.maxEdgePx,
                activeWindow: meta,
                exclusionRegistry: registry
            )
            return SettleSample(frame: payload, fingerprint: payload.fingerprint)
        }

        // Re-verify authorization after settle suspension (closes actor-reentrancy race).
        guard revocationGeneration == startRevocationGen, captureEnabled else {
            throw ScreenPerceptionError.permissionDenied
        }
        guard permissionProvider.hasPermission() else {
            if observedTCCGranted {
                observedTCCGranted = false
                revocationGeneration &+= 1
                _ = await frameStore.purge(reason: .tccRevoked)
                emitRevoked(.tccRevoked)
            }
            throw ScreenPerceptionError.permissionDenied
        }

        // Close window-switch-to-private TOCTOU when settle sampling waited > 0 ms.
        if args.settleMs > 0 {
            let postMeta = try await windowProvider.activeWindowMetadata()
            guard revocationGeneration == startRevocationGen, captureEnabled, permissionProvider.hasPermission() else {
                throw ScreenPerceptionError.permissionDenied
            }
            if privateWindowPolicy.isPrivate(
                bundleID: postMeta.appBundleID,
                windowTitle: postMeta.windowTitle,
                explicitFlag: postMeta.isPrivateWindow
            ) {
                throw ScreenPerceptionError.permissionDenied
            }
            if args.scope == .activeWindow,
               exclusionRegistry.shouldExclude(
                windowID: postMeta.windowID ?? 0,
                owningProcessID: postMeta.owningProcessID,
                bundleIdentifier: postMeta.appBundleID
               ) {
                throw ScreenPerceptionError.permissionDenied
            }
        }

        let captured = settled.frame
        // Defense-in-depth: re-verify captured payload metadata is not private.
        if privateWindowPolicy.isPrivate(
            bundleID: captured.appBundleID,
            windowTitle: captured.windowTitle,
            explicitFlag: false
        ) {
            throw ScreenPerceptionError.permissionDenied
        }

        let handle = try await frameStore.store(
            imageData: captured.imageData,
            mime: captured.mime,
            widthPx: captured.widthPx,
            heightPx: captured.heightPx,
            bounds: captured.bounds,
            ownerID: ownerID,
            expectedGrantEpoch: startEpoch
        )

        // Final synchronous reentrancy gate before emitting `screen.frame_ready` so a
        // revocation that arrived while awaiting `frameStore.store` never emits frame_ready
        // after `screen.revoked`.
        guard revocationGeneration == startRevocationGen,
              captureEnabled,
              permissionProvider.hasPermission() else {
            throw ScreenPerceptionError.permissionDenied
        }

        let boundedBundle = screenTruncateUTF8(captured.appBundleID, maxBytes: ScreenActiveWindowResult.maxTextBytes).text
        let boundedTitle = screenTruncateUTF8(captured.windowTitle, maxBytes: ScreenActiveWindowResult.maxTextBytes).text

        let readyEvent = try ScreenFrameReadyEvent(
            frameID: handle.frameID,
            sha256: handle.sha256,
            trigger: trigger,
            bounds: handle.bounds,
            appBundleID: boundedBundle,
            expiresMs: handle.expiresMs
        )
        eventHandler?("screen.frame_ready", readyEvent.cborValue())

        return try ScreenCaptureResult(
            frameID: handle.frameID,
            sha256: handle.sha256,
            mime: handle.mime,
            widthPx: handle.widthPx,
            heightPx: handle.heightPx,
            bounds: handle.bounds,
            appBundleID: boundedBundle,
            windowTitle: boundedTitle,
            expiresMs: handle.expiresMs
        )
    }

    /// Implements `screen.document` action via the separate grant-gated `ActiveDocumentReader`.
    public func readDocument(args: ScreenDocumentArgs) async throws -> ScreenDocumentResult {
        try await documentReader.readDocument(args: args)
    }

    /// Out-of-band handle dereference for authenticated vision gateways / realtime transports.
    public func dereferenceFrame(
        frameID: String,
        ownerID: String,
        expectedGrantEpoch: UInt64? = nil
    ) async throws -> DereferencedFrame {
        try await frameStore.dereference(
            frameID: frameID,
            ownerID: ownerID,
            expectedGrantEpoch: expectedGrantEpoch
        )
    }

    // MARK: - CBOR Control-Wire Dispatch

    /// Dispatches `screen.*` read operations using closed CBOR records.
    public func handleRead(_ operation: String, args: CBORValue) async throws -> CBORValue {
        switch operation {
        case "screen.active_window":
            _ = try screenRequireClosedMap(args, required: [])
            let result = try await activeWindow()
            return result.cborValue()
        default:
            throw ScreenPerceptionError.unsupported
        }
    }

    /// Dispatches `screen.*` action operations using closed CBOR records.
    public func handleAction(
        _ operation: String,
        args: CBORValue,
        cogletID: String,
        ownerID: String,
        trigger: ScreenCaptureTrigger = .action
    ) async throws -> CBORValue {
        switch operation {
        case "screen.capture":
            let captureArgs = try ScreenCaptureArgs(cborValue: args)
            let result = try await capture(
                args: captureArgs,
                cogletID: cogletID,
                ownerID: ownerID,
                trigger: trigger
            )
            return result.cborValue()
        case "screen.document":
            let docArgs = try ScreenDocumentArgs(cborValue: args)
            let result = try await readDocument(args: docArgs)
            return result.cborValue()
        default:
            throw ScreenPerceptionError.unsupported
        }
    }

    // MARK: - Private Helpers

    private func admitCaptureRateLimit(cogletID: String) throws {
        let now = clock.nowMs()
        let window = Self.rateLimitWindowMs
        var recent = (captureTimestampsByCoglet[cogletID] ?? []).filter { ts in
            now >= ts && (now - ts) < window
        }
        guard recent.count < Self.maxCapturesPerRateWindow else {
            captureTimestampsByCoglet[cogletID] = recent
            throw ScreenPerceptionError.resourceExhausted
        }
        recent.append(now)
        captureTimestampsByCoglet[cogletID] = recent
    }

    private func emitRevoked(_ reason: ScreenRevocationReason) {
        let event = ScreenRevokedEvent(reason: reason)
        eventHandler?("screen.revoked", event.cborValue())
    }
}

import Foundation
import AppKit
import ApplicationServices
import CoreGraphics
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import CogletTypes
import CogletSurface

/// Digest-pinned loader for `spec/catalogs/screen.catalog.v1.json`.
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
public enum ScreenCaptureScope: Sendable, Equatable, CaseIterable {
    case activeDisplay
    case activeWindow
    case cursorDisplay
    /// One window by its CoreGraphics number. Not part of the frozen CBOR contract, so it has no
    /// place in `allCases` and `init(rawValue:)` never makes one.
    case window(CGWindowID)

    public static let allCases: [ScreenCaptureScope] = [.activeDisplay, .activeWindow, .cursorDisplay]

    public var rawValue: String {
        switch self {
        case .activeDisplay: "active_display"
        case .activeWindow: "active_window"
        case .cursorDisplay: "cursor_display"
        case .window: "window"
        }
    }

    public init?(rawValue: String) {
        guard let scope = Self.allCases.first(where: { $0.rawValue == rawValue }) else { return nil }
        self = scope
    }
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

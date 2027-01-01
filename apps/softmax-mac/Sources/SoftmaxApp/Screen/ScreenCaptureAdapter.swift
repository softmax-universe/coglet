import Foundation
import AppKit
import ApplicationServices
import CoreGraphics
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import CogletTypes
import CogletSurface

/// Owner-unicast event sink for `screen.frame_ready` and `screen.revoked`.
public typealias ScreenPerceptionEventHandler = @Sendable (String, CBORValue) -> Void

/// Native macOS adapter implementing `screen.perception` (`screen.active_window`,
/// `screen.capture`, `screen.document`, `screen.frame_ready`, `screen.revoked`).
///
/// Guarantees:
/// - Strict on-demand capture only (no background recording/polling).
/// - Rate-limited per coglet (`resource_exhausted`): 4 admitted captures per 10 seconds, or more for the
///   adapter of the Computer Use screen switch.
/// - Screen Recording TCC requested only on explicit user opt-in (`requestUserOptInPermission`).
/// - Redacts `window_title` and refuses capture (`permission_denied`) on `private_window=true`.
/// - Zero raw or base64 image bytes ever placed on the CBOR control wire.
/// - Excludes all Softmax windows via `SoftmaxWindowExclusionRegistry`.
public actor ScreenCaptureAdapter {
    public static let maxCapturesPerRateWindow = 4
    /// For the adapter that serves `screen.capture` to a computer-use loop the user switched on.
    public static let computerUseCapturesPerRateWindow = 30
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
    private let capturesPerRateWindow: Int

    private var captureEnabled: Bool {
        didSet { if oldValue != captureEnabled { publishCaptureEnabled() } }
    }
    private var captureObservers: [UUID: AsyncStream<Bool>.Continuation] = [:]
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
        eventHandler: ScreenPerceptionEventHandler? = nil,
        capturesPerRateWindow: Int = ScreenCaptureAdapter.maxCapturesPerRateWindow
    ) {
        self.capturesPerRateWindow = max(1, capturesPerRateWindow)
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

    /// Live capture-policy state for UI: yields the current value immediately, then
    /// every change (including runtime teardown / session close). Read-only; it
    /// cannot enable capture.
    public func captureEnabledUpdates() -> AsyncStream<Bool> {
        let id = UUID()
        let (stream, continuation) = AsyncStream<Bool>.makeStream(bufferingPolicy: .bufferingNewest(1))
        captureObservers[id] = continuation
        continuation.yield(captureEnabled)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeCaptureObserver(id) }
        }
        return stream
    }

    private func removeCaptureObserver(_ id: UUID) { captureObservers[id] = nil }

    private func publishCaptureEnabled() {
        for continuation in captureObservers.values { continuation.yield(captureEnabled) }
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
        guard recent.count < capturesPerRateWindow else {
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
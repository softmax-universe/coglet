import XCTest
import AppKit
import CoreGraphics
import CryptoKit
import Darwin
import PDFKit
import CogletTypes
import CogletSurface
#if canImport(SoftmaxScreen)
@testable import SoftmaxScreen
#endif

// MARK: - Deterministic Test Doubles

private final class VirtualMonotonicClock: ScreenMonotonicClock, @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64
    private var sleepsRecorded: [UInt64] = []

    init(startMs: UInt64 = 1_000) {
        self.currentMs = startMs
    }

    func nowMs() -> UInt64 {
        lock.lock()
        let v = currentMs
        lock.unlock()
        return v
    }

    func advance(byMs delta: UInt64) {
        lock.lock()
        currentMs &+= delta
        lock.unlock()
    }

    func sleep(milliseconds: UInt64) async throws {
        lock.withLock {
            currentMs &+= milliseconds
            sleepsRecorded.append(milliseconds)
        }
    }

    var recordedSleeps: [UInt64] {
        lock.lock()
        let copy = sleepsRecorded
        lock.unlock()
        return copy
    }
}

private final class MockPermissionProvider: ScreenRecordingPermissionProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var granted: Bool
    private var grantOnRequest: Bool
    private var requestCount: Int = 0

    init(granted: Bool, grantOnRequest: Bool = true) {
        self.granted = granted
        self.grantOnRequest = grantOnRequest
    }

    func hasPermission() -> Bool {
        lock.lock()
        let v = granted
        lock.unlock()
        return v
    }

    func requestPermission() -> Bool {
        lock.lock()
        requestCount += 1
        if grantOnRequest {
            granted = true
        }
        let v = granted
        lock.unlock()
        return v
    }

    func setGranted(_ value: Bool) {
        lock.lock()
        granted = value
        lock.unlock()
    }

    var requestCallCount: Int {
        lock.lock()
        let v = requestCount
        lock.unlock()
        return v
    }
}

private final class MockWindowMetadataProvider: ActiveWindowMetadataProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var metadata: ActiveWindowMetadata

    init(metadata: ActiveWindowMetadata) {
        self.metadata = metadata
    }

    func setMetadata(_ newMetadata: ActiveWindowMetadata) {
        lock.lock()
        metadata = newMetadata
        lock.unlock()
    }

    func activeWindowMetadata() async throws -> ActiveWindowMetadata {
        lock.withLock { metadata }
    }
}

private final class MockFrameCaptureProvider: ScreenFrameCaptureProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var payloads: [CapturedFramePayload]
    private var index = 0
    private var calls = 0
    private var observedExcludedWindowNumbers: [Set<Int>] = []

    init(payloads: [CapturedFramePayload]) {
        self.payloads = payloads
    }

    func captureSample(
        scope: ScreenCaptureScope,
        maxEdgePx: UInt64,
        activeWindow: ActiveWindowMetadata,
        exclusionRegistry: SoftmaxWindowExclusionRegistry
    ) async throws -> CapturedFramePayload {
        _ = (scope, maxEdgePx, activeWindow)
        let exclusions = exclusionRegistry.excludedWindowNumbers
        return lock.withLock {
            calls += 1
            observedExcludedWindowNumbers.append(exclusions)
            let currentIndex = min(index, payloads.count - 1)
            index += 1
            return payloads[currentIndex]
        }
    }

    var callCount: Int {
        lock.lock()
        let v = calls
        lock.unlock()
        return v
    }

    var lastObservedExclusions: Set<Int> {
        lock.lock()
        let v = observedExcludedWindowNumbers.last ?? []
        lock.unlock()
        return v
    }
}

private final class MockDocumentProvider: FrontmostDocumentProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var context: FrontmostDocumentContext

    init(context: FrontmostDocumentContext) {
        self.context = context
    }

    func setContext(_ newContext: FrontmostDocumentContext) {
        lock.lock()
        context = newContext
        lock.unlock()
    }

    func frontmostDocumentContext() async throws -> FrontmostDocumentContext {
        lock.withLock { context }
    }
}

private final class EventRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [(String, CBORValue)] = []

    func record(_ name: String, _ payload: CBORValue) {
        lock.lock()
        events.append((name, payload))
        lock.unlock()
    }

    var all: [(String, CBORValue)] {
        lock.lock()
        let copy = events
        lock.unlock()
        return copy
    }
}

// MARK: - Test Suite

final class ScreenCaptureExclusionTests: XCTestCase {

    private func sampleRect(displayID: UInt64 = 1) throws -> RectPx {
        try RectPx(displayID: displayID, x: 100, y: 200, width: 1440, height: 900, scaleMilli: 2000)
    }

    private func samplePayload(
        bytes: Data = Data([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01]),
        mime: ScreenImageMime = .jpeg,
        fingerprint: UInt64 = 0xCAFE_BABE,
        appBundleID: String = "com.apple.TextEdit",
        windowTitle: String = "Notes.txt"
    ) throws -> CapturedFramePayload {
        CapturedFramePayload(
            imageData: bytes,
            mime: mime,
            widthPx: 1280,
            heightPx: 800,
            bounds: try sampleRect(),
            appBundleID: appBundleID,
            windowTitle: windowTitle,
            fingerprint: fingerprint
        )
    }

    private func makeSolidCGImage(width: Int, height: Int, r: UInt8, g: UInt8, b: UInt8) throws -> CGImage {
        let bytesPerRow = width * 4
        var pixels = [UInt8](repeating: 0, count: height * bytesPerRow)
        for offset in stride(from: 0, to: pixels.count, by: 4) {
            pixels[offset] = r
            pixels[offset + 1] = g
            pixels[offset + 2] = b
            pixels[offset + 3] = 255
        }
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let provider = try XCTUnwrap(CGDataProvider(data: Data(pixels) as CFData))
        return try XCTUnwrap(CGImage(
            width: width,
            height: height,
            bitsPerComponent: 8,
            bitsPerPixel: 32,
            bytesPerRow: bytesPerRow,
            space: colorSpace,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider,
            decode: nil,
            shouldInterpolate: false,
            intent: .defaultIntent
        ))
    }

    private func writeMultiPagePDF(to url: URL, pageCount: Int, textPerPage: (Int) -> String) throws {
        var mediaBox = CGRect(x: 0, y: 0, width: 612, height: 792)
        guard let consumer = CGDataConsumer(url: url as CFURL),
              let ctx = CGContext(consumer: consumer, mediaBox: &mediaBox, nil) else {
            XCTFail("Failed to create PDF CGContext")
            return
        }
        let font = CTFontCreateWithName("Helvetica" as CFString, 12, nil)
        let attrs: [NSAttributedString.Key: Any] = [.font: font]
        for index in 1...pageCount {
            ctx.beginPDFPage(nil)
            let attrStr = NSAttributedString(string: textPerPage(index), attributes: attrs)
            let framesetter = CTFramesetterCreateWithAttributedString(attrStr)
            let path = CGPath(rect: CGRect(x: 36, y: 36, width: 540, height: 720), transform: nil)
            let frame = CTFramesetterCreateFrame(framesetter, CFRangeMake(0, attrStr.length), path, nil)
            CTFrameDraw(frame, ctx)
            ctx.endPDFPage()
        }
        ctx.closePDF()
    }

    // MARK: 1. Softmax Window Exclusion

    func testSoftmaxWindowsExcludedFromCaptureFilter() {
        let registry = SoftmaxWindowExclusionRegistry()
        registry.register(windowNumber: 101) // Face panel
        registry.register(windowNumber: 102) // Orb
        registry.register(windowNumber: 103) // Talk HUD
        registry.register(windowNumber: 104) // S3a overlay panel
        registry.register(windowNumber: 0)   // Invalid window number ignored
        registry.register(windowNumber: -5)  // Invalid window number ignored

        XCTAssertEqual(registry.excludedWindowNumbers, [101, 102, 103, 104])

        let selfPID: pid_t = 9001
        let otherPID: pid_t = 4242
        let candidates: [CapturableWindowDescriptor] = [
            CapturableWindowDescriptor(windowID: 101, owningProcessID: otherPID, bundleIdentifier: "com.other.app"),
            CapturableWindowDescriptor(windowID: 104, owningProcessID: selfPID, bundleIdentifier: "com.softmax.app"),
            CapturableWindowDescriptor(windowID: 200, owningProcessID: selfPID, bundleIdentifier: "com.softmax.app"),
            CapturableWindowDescriptor(windowID: 201, owningProcessID: otherPID, bundleIdentifier: "com.softmax.app"),
            CapturableWindowDescriptor(windowID: 300, owningProcessID: otherPID, bundleIdentifier: "com.apple.Safari"),
            CapturableWindowDescriptor(windowID: 301, owningProcessID: otherPID, bundleIdentifier: "com.apple.Preview")
        ]

        let partition = registry.filterExcludedWindows(
            candidates,
            selfProcessID: selfPID,
            selfBundleIdentifier: "com.softmax.app"
        )
        XCTAssertEqual(partition.excluded.map(\.windowID), [101, 104, 200, 201])
        XCTAssertEqual(partition.included.map(\.windowID), [300, 301])

        // Unregistering overlay panel removes its explicit window number.
        registry.unregister(windowNumber: 104)
        XCTAssertFalse(registry.excludedWindowNumbers.contains(104))
        XCTAssertTrue(registry.excludedWindowNumbers.contains(101))
    }

    @MainActor
    func testMainActorWindowRegistrationAndUnregistration() {
        let registry = SoftmaxWindowExclusionRegistry()
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 120),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        registry.register(panel)
        let current = registry.currentExcludedWindowNumbers(includeApplicationWindows: false)
        if panel.windowNumber > 0 {
            XCTAssertTrue(current.contains(panel.windowNumber))
        }
        registry.unregister(panel)
        let after = registry.currentExcludedWindowNumbers(includeApplicationWindows: false)
        if panel.windowNumber > 0 {
            XCTAssertFalse(after.contains(panel.windowNumber))
        }
    }

    func testActiveWindowCaptureRefusesSoftmaxOwnedWindow() async throws {
        let clock = VirtualMonotonicClock()
        let registry = SoftmaxWindowExclusionRegistry()
        registry.register(windowNumber: 777)

        let windowProvider = MockWindowMetadataProvider(
            metadata: ActiveWindowMetadata(
                displayID: 1,
                windowID: 777,
                owningProcessID: 4242,
                appBundleID: "com.softmax.app",
                appName: "Softmax",
                windowTitle: "Softmax Face",
                bounds: try sampleRect()
            )
        )
        let captureProvider = MockFrameCaptureProvider(payloads: [try samplePayload()])
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: true,
            exclusionRegistry: registry,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: windowProvider,
            captureProvider: captureProvider,
            clock: clock
        )

        do {
            _ = try await adapter.capture(
                args: try ScreenCaptureArgs(scope: .activeWindow, settleMs: 0, maxEdgePx: 1024),
                cogletID: "face",
                ownerID: "owner-1"
            )
            XCTFail("Expected permissionDenied when targeting a Softmax-owned window")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }
        XCTAssertEqual(captureProvider.callCount, 0)
    }

    func testDisplayCapturePassesExclusionRegistryToProvider() async throws {
        let clock = VirtualMonotonicClock()
        let registry = SoftmaxWindowExclusionRegistry()
        registry.register(windowNumber: 501)
        registry.register(windowNumber: 502)

        let captureProvider = MockFrameCaptureProvider(payloads: [try samplePayload()])
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: true,
            exclusionRegistry: registry,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: MockWindowMetadataProvider(
                metadata: ActiveWindowMetadata(
                    displayID: 1,
                    windowID: 999,
                    owningProcessID: 4242,
                    appBundleID: "com.apple.TextEdit",
                    appName: "TextEdit",
                    windowTitle: "Notes.txt",
                    bounds: try sampleRect()
                )
            ),
            captureProvider: captureProvider,
            clock: clock
        )

        _ = try await adapter.capture(
            args: try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 0, maxEdgePx: 1024),
            cogletID: "face",
            ownerID: "owner-1"
        )
        XCTAssertEqual(captureProvider.lastObservedExclusions, [501, 502])
    }

    // MARK: 2. FrameSettleSampler Bounded Timeout & Settle Behavior

    func testFrameSettleSamplerZeroMsReturnsImmediately() async throws {
        let clock = VirtualMonotonicClock()
        let sampler = FrameSettleSampler(clock: clock, pollIntervalMs: 40)

        let result = try await sampler.sample(settleMs: 0) {
            SettleSample(frame: "frame-0", fingerprint: 42)
        }
        XCTAssertEqual(result.frame, "frame-0")
        XCTAssertTrue(result.settled)
        XCTAssertEqual(result.samplesTaken, 1)
        XCTAssertEqual(result.elapsedMs, 0)
        XCTAssertTrue(clock.recordedSleeps.isEmpty)
    }

    func testFrameSettleSamplerSettlesWhenConsecutiveFramesMatch() async throws {
        let clock = VirtualMonotonicClock()
        let sampler = FrameSettleSampler(clock: clock, pollIntervalMs: 40)
        let sequence = LockedSequence([
            SettleSample(frame: "scrolling-1", fingerprint: 1),
            SettleSample(frame: "scrolling-2", fingerprint: 2),
            SettleSample(frame: "settled-a", fingerprint: 3),
            SettleSample(frame: "settled-b", fingerprint: 3)
        ])

        let result = try await sampler.sample(settleMs: 250) {
            sequence.next()
        }
        XCTAssertEqual(result.frame, "settled-b")
        XCTAssertTrue(result.settled)
        XCTAssertEqual(result.samplesTaken, 4)
        XCTAssertEqual(result.elapsedMs, 120)
        XCTAssertEqual(clock.recordedSleeps, [40, 40, 40])
    }

    func testFrameSettleSamplerExpiresAt250MsHardBoundWithoutFailing() async throws {
        let clock = VirtualMonotonicClock()
        let sampler = FrameSettleSampler(clock: clock, pollIntervalMs: 60)
        let counter = LockedCounter()

        // Requesting 1000 ms must still be clamped to the 250 ms hard ceiling.
        let result = try await sampler.sample(settleMs: 1_000) {
            let n = counter.increment()
            return SettleSample(frame: "anim-\(n)", fingerprint: UInt64(n))
        }
        XCTAssertFalse(result.settled)
        XCTAssertEqual(result.elapsedMs, 250)
        XCTAssertEqual(clock.recordedSleeps, [60, 60, 60, 60, 10])
        XCTAssertEqual(result.samplesTaken, 6)
        XCTAssertEqual(result.frame, "anim-6")
    }

    func testPixelFingerprintDistinguishesChangedCGImages() throws {
        let redA = try makeSolidCGImage(width: 64, height: 64, r: 220, g: 20, b: 20)
        let redB = try makeSolidCGImage(width: 64, height: 64, r: 220, g: 20, b: 20)
        let blue = try makeSolidCGImage(width: 64, height: 64, r: 20, g: 40, b: 220)

        XCTAssertEqual(FrameSettleSampler.pixelFingerprint(of: redA), FrameSettleSampler.pixelFingerprint(of: redB))
        XCTAssertNotEqual(FrameSettleSampler.pixelFingerprint(of: redA), FrameSettleSampler.pixelFingerprint(of: blue))
    }

    // MARK: 3. Private Window Redaction & Permission Denied

    func testPrivateWindowRedactsTitleAndBlocksCaptureAndDocument() async throws {
        let cases: [(bundle: String, app: String, title: String, explicit: Bool)] = [
            ("com.1password.1password", "1Password", "Vault — Prod API Keys", false),
            ("com.bitwarden.desktop", "Bitwarden", "Master Vault", false),
            ("com.apple.Passwords", "Passwords", "Bank Login", false),
            ("com.apple.Safari", "Safari", "Secret Page — Private Browsing", false),
            ("com.google.Chrome", "Google Chrome", "Medical Portal (Incognito)", false),
            ("com.example.App", "CustomApp", "Flagged Secret", true)
        ]

        let clock = VirtualMonotonicClock()
        for entry in cases {
            let windowProvider = MockWindowMetadataProvider(
                metadata: ActiveWindowMetadata(
                    displayID: 1,
                    windowID: 555,
                    owningProcessID: 4242,
                    appBundleID: entry.bundle,
                    appName: entry.app,
                    windowTitle: entry.title,
                    bounds: try sampleRect(),
                    hasDocumentURL: true,
                    isPrivateWindow: entry.explicit
                )
            )
            let captureProvider = MockFrameCaptureProvider(payloads: [try samplePayload()])
            let docProvider = MockDocumentProvider(
                context: FrontmostDocumentContext(
                    documentURL: URL(fileURLWithPath: "/tmp/secret.txt"),
                    windowTitle: entry.title,
                    appBundleID: entry.bundle,
                    privateWindow: entry.explicit
                )
            )
            let docReader = ActiveDocumentReader(isGrantEnabled: true, provider: docProvider)
            let adapter = ScreenCaptureAdapter(
                isCaptureEnabled: true,
                documentReader: docReader,
                permissionProvider: MockPermissionProvider(granted: true),
                windowProvider: windowProvider,
                captureProvider: captureProvider,
                clock: clock
            )

            // screen.active_window sets private_window=true and redacts window_title & has_document_url.
            let active = try await adapter.activeWindow()
            XCTAssertTrue(active.privateWindow, "Expected private_window=true for \(entry.bundle) / \(entry.title)")
            XCTAssertEqual(active.windowTitle, "", "window_title must be redacted for private windows")
            XCTAssertFalse(active.hasDocumentURL, "has_document_url must be false for private windows")

            // screen.capture fails permission_denied and never invokes pixel capture.
            for scope in ScreenCaptureScope.allCases {
                do {
                    _ = try await adapter.capture(
                        args: try ScreenCaptureArgs(scope: scope, settleMs: 0, maxEdgePx: 1024),
                        cogletID: "face",
                        ownerID: "owner-1"
                    )
                    XCTFail("Expected permissionDenied on private window for scope \(scope)")
                } catch let error as ScreenPerceptionError {
                    XCTAssertEqual(error, .permissionDenied)
                    XCTAssertEqual(error.wireCode, "permission_denied")
                }
            }
            XCTAssertEqual(captureProvider.callCount, 0)

            // screen.document also fails permission_denied on private window.
            do {
                _ = try await adapter.readDocument(args: try ScreenDocumentArgs(maxBytes: 4096, maxPages: 4))
                XCTFail("Expected permissionDenied on private window for screen.document")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .permissionDenied)
            }
        }
    }

    // MARK: 4. Zero Raw/Base64 Image Bytes on CBOR Control Wire & Catalog Pin Conformance

    func testZeroRawOrBase64ImageBytesOnCBORControlWire() async throws {
        let clock = VirtualMonotonicClock()
        let rawPNG = Data([
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02, 0x03, 0x04,
            0xAA, 0xBB, 0xCC, 0xDD, 0x11, 0x22, 0x33, 0x44
        ])
        let base64PNG = rawPNG.base64EncodedString()
        let events = EventRecorder()
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: true,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: MockWindowMetadataProvider(
                metadata: ActiveWindowMetadata(
                    displayID: 1,
                    windowID: 888,
                    owningProcessID: 4242,
                    appBundleID: "com.apple.Preview",
                    appName: "Preview",
                    windowTitle: "Spec.pdf",
                    bounds: try sampleRect(),
                    hasDocumentURL: true
                )
            ),
            captureProvider: MockFrameCaptureProvider(
                payloads: [try samplePayload(bytes: rawPNG, mime: .png, appBundleID: "com.apple.Preview", windowTitle: "Spec.pdf")]
            ),
            clock: clock,
            eventHandler: { events.record($0, $1) }
        )

        let argsCBOR = CBORValue.map([
            CBORMapEntry("scope", .text("active_display")),
            CBORMapEntry("settle_ms", .unsigned(0)),
            CBORMapEntry("max_edge_px", .unsigned(1024))
        ])
        let resultCBOR = try await adapter.handleAction(
            "screen.capture",
            args: argsCBOR,
            cogletID: "face",
            ownerID: "owner-1",
            trigger: .ptt
        )

        let wireBytes = try CBORCodec.encodeProfile(resultCBOR)
        // Decode strictly under the float-free, binary-free profile (major type 2 forbidden).
        let decoded = try CBORCodec.decodeProfile(wireBytes)
        XCTAssertEqual(decoded, resultCBOR)

        let wireData = Data(wireBytes)
        XCTAssertNil(wireData.range(of: rawPNG), "Raw PNG bytes must never appear on CBOR wire")
        XCTAssertNil(wireData.range(of: Data(base64PNG.utf8)), "Base64 PNG bytes must never appear on CBOR wire")

        // Verify exact handle fields & regexes.
        let parsed = try ScreenCaptureResult(cborValue: decoded)
        XCTAssertEqual(parsed.frameID.count, 32)
        XCTAssertEqual(parsed.sha256, screenSHA256Hex(rawPNG))
        XCTAssertEqual(parsed.mime, .png)
        XCTAssertEqual(parsed.expiresMs, 300_000)

        // Verify screen.frame_ready event also carries zero raw/base64 image bytes.
        XCTAssertEqual(events.all.count, 1)
        XCTAssertEqual(events.all[0].0, "screen.frame_ready")
        let eventWire = Data(try CBORCodec.encodeProfile(events.all[0].1))
        XCTAssertNil(eventWire.range(of: rawPNG))
        XCTAssertNil(eventWire.range(of: Data(base64PNG.utf8)))

        // Dereferencing out-of-band with the same owner returns the exact raw PNG bytes.
        let deref = try await adapter.dereferenceFrame(frameID: parsed.frameID, ownerID: "owner-1")
        XCTAssertEqual(deref.data, rawPNG)
        XCTAssertEqual(deref.handle.sha256, parsed.sha256)
    }

    func testCatalogPinAndCanonicalFixtureVectors() throws {
        // Verify pinned screen.catalog.v1.json loads cleanly through TrustedExtensionCatalog.
        let testFileURL = URL(fileURLWithPath: #filePath)
        let softmaxMacRoot = testFileURL
            .deletingLastPathComponent() // ScreenCaptureExclusionTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/softmax-mac
        let catalogURL = softmaxMacRoot.appendingPathComponent("../../spec/catalogs/screen.catalog.v1.json")
        let catalog = try ScreenPerceptionCatalog.load(from: catalogURL)
        XCTAssertEqual(
            Set(catalog.operations.map(\.name)),
            ["screen.active_window", "screen.capture", "screen.document", "screen.frame_ready", "screen.revoked"]
        )

        // Verify canonical CBOR bytes match spec/fixtures/screen/cases.json exact hex vectors.
        let rect = try RectPx(displayID: 0, x: 0, y: 0, width: 1, height: 1, scaleMilli: 1000)
        let rectHex = try CBORCodec.encodeProfile(rect.cborValue()).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(
            rectHex,
            "a66178006179006577696474680166686569676874016a646973706c61795f6964006b7363616c655f6d696c6c691903e8"
        )

        let captureArgs = try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 250, maxEdgePx: 512)
        let argsHex = try CBORCodec.encodeProfile(captureArgs.cborValue()).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(
            argsHex,
            "a36573636f70656e6163746976655f646973706c617969736574746c655f6d7318fa6b6d61785f656467655f7078190200"
        )

        let revokedHex = try CBORCodec.encodeProfile(ScreenRevokedEvent(reason: .tccRevoked).cborValue())
            .map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(revokedHex, "a166726561736f6e6b7463635f7265766f6b6564")

        // Reject out-of-range args and inline base64/pixel injection fields.
        XCTAssertThrowsError(try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 251, maxEdgePx: 512))
        XCTAssertThrowsError(try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 0, maxEdgePx: 511))
        XCTAssertThrowsError(try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 0, maxEdgePx: 2561))
        XCTAssertThrowsError(try ScreenCaptureResult(cborValue: .map([
            CBORMapEntry("app_bundle_id", .text("x")),
            CBORMapEntry("bounds", rect.cborValue()),
            CBORMapEntry("expires_ms", .unsigned(0)),
            CBORMapEntry("frame_id", .text(String(repeating: "0", count: 32))),
            CBORMapEntry("height_px", .unsigned(1)),
            CBORMapEntry("image_base64", .text("iVBORw0KGgo=")),
            CBORMapEntry("mime", .text("image/jpeg")),
            CBORMapEntry("sha256", .text(String(repeating: "0", count: 64))),
            CBORMapEntry("width_px", .unsigned(1)),
            CBORMapEntry("window_title", .text("x"))
        ])))
        XCTAssertThrowsError(try ScreenCaptureResult(
            frameID: String(repeating: "A", count: 32), // uppercase hex invalid
            sha256: String(repeating: "0", count: 64),
            mime: .jpeg,
            widthPx: 1,
            heightPx: 1,
            bounds: rect,
            appBundleID: "x",
            windowTitle: "x",
            expiresMs: 0
        ))
    }

    // MARK: 5. PrivateFrameStore TTL, Max-16 Cap, Owner-Scoping, 0600 Spill, Immediate Purge

    func testPrivateFrameStore300sTTLMax16OwnerScopingAndImmediatePurge() async throws {
        let clock = VirtualMonotonicClock(startMs: 10_000)
        let spillDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-screen-test-spill-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: spillDir) }

        // Small memory budget (64 bytes) to exercise both memory-first and 0600 disk spill paths.
        let store = PrivateFrameStore(
            clock: clock,
            ttlMs: PrivateFrameStore.defaultTTLMs,
            maxLiveFrames: PrivateFrameStore.maxLiveFramesCap,
            maxMemoryBytes: 64,
            spillDirectory: spillDir
        )
        let rect = try sampleRect()

        // 1. Store 20 frames -> oldest 4 evicted, hard cap at 16 live frames.
        var handles: [StoredFrameHandle] = []
        for i in 0..<20 {
            let bytes = Data(repeating: UInt8(i), count: 32)
            let h = try await store.store(
                imageData: bytes,
                mime: .jpeg,
                widthPx: 640,
                heightPx: 480,
                bounds: rect,
                ownerID: i % 2 == 0 ? "owner-a" : "owner-b"
            )
            handles.append(h)
        }
        let liveCount = await store.liveFrameCount()
        XCTAssertEqual(liveCount, 16)

        // Evicted oldest frames return notFound.
        for evicted in handles.prefix(4) {
            do {
                _ = try await store.dereference(frameID: evicted.frameID, ownerID: evicted.ownerID)
                XCTFail("Expected oldest evicted frame \(evicted.frameID) to be absent")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .notFound)
            }
        }

        // Verify spilled files exist with strict 0600 permissions inside a 0700 directory.
        let spilledURLs = await store.spilledFileURLs()
        XCTAssertFalse(spilledURLs.isEmpty, "Expected excess frames beyond maxMemoryBytes to spill to disk")
        let dirAttrs = try FileManager.default.attributesOfItem(atPath: spillDir.path)
        XCTAssertEqual((dirAttrs[.posixPermissions] as? NSNumber)?.intValue, 0o700)
        for url in spilledURLs {
            let attrs = try FileManager.default.attributesOfItem(atPath: url.path)
            XCTAssertEqual((attrs[.posixPermissions] as? NSNumber)?.intValue, 0o600)
        }

        // 2. Owner-scoping: owner-a can dereference its frame, owner-b is denied.
        let targetHandle = handles[18] // owner-a
        let derefOK = try await store.dereference(frameID: targetHandle.frameID, ownerID: "owner-a")
        XCTAssertEqual(derefOK.data, Data(repeating: 18, count: 32))
        XCTAssertEqual(derefOK.handle.expiresMs, 300_000)

        do {
            _ = try await store.dereference(frameID: targetHandle.frameID, ownerID: "owner-b")
            XCTFail("Cross-owner dereference must fail permissionDenied")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }

        // 3. 300 s TTL boundary: valid at 299,999 ms, expired at 300,000 ms.
        clock.advance(byMs: 299_999)
        let justBeforeExpiry = try await store.dereference(frameID: targetHandle.frameID, ownerID: "owner-a")
        XCTAssertEqual(justBeforeExpiry.handle.expiresMs, 1)

        clock.advance(byMs: 1)
        let countAfterTTL = await store.liveFrameCount()
        XCTAssertEqual(countAfterTTL, 0)
        do {
            _ = try await store.dereference(frameID: targetHandle.frameID, ownerID: "owner-a")
            XCTFail("Expected frame to expire at 300,000 ms")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .notFound)
        }

        // 4. Immediate purge on TCC revocation, toggle off, or quit removes memory + disk files + rotates epoch.
        let freshA = try await store.store(
            imageData: Data(repeating: 0xAA, count: 100), // forces spill
            mime: .png,
            widthPx: 800,
            heightPx: 600,
            bounds: rect,
            ownerID: "owner-a"
        )
        let spilledBeforePurge = await store.spilledFileURLs()
        XCTAssertEqual(spilledBeforePurge.count, 1)
        let epochBefore = await store.currentGrantEpoch()

        let purged = await store.purge(reason: .tccRevoked)
        XCTAssertEqual(purged, 1)
        let liveAfterPurge = await store.liveFrameCount()
        XCTAssertEqual(liveAfterPurge, 0)
        let epochAfter = await store.currentGrantEpoch()
        XCTAssertEqual(epochAfter, epochBefore + 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: spilledBeforePurge[0].path))

        do {
            _ = try await store.dereference(frameID: freshA.frameID, ownerID: "owner-a")
            XCTFail("Purged handle must not be dereferenceable")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .notFound)
        }
    }

    // MARK: 6. Rate Limiting (<=4 captures / 10s per coglet) & TCC Opt-In / Revocation

    func testRateLimitResourceExhaustedPerCogletAndWindowRecovery() async throws {
        let clock = VirtualMonotonicClock(startMs: 50_000)
        let captureProvider = MockFrameCaptureProvider(payloads: [try samplePayload()])
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: true,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: MockWindowMetadataProvider(
                metadata: ActiveWindowMetadata(
                    displayID: 1,
                    windowID: 222,
                    owningProcessID: 4242,
                    appBundleID: "com.apple.Terminal",
                    appName: "Terminal",
                    windowTitle: "zsh",
                    bounds: try sampleRect()
                )
            ),
            captureProvider: captureProvider,
            clock: clock
        )
        let args = try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 0, maxEdgePx: 1024)

        // Captures 1..4 within 10s succeed for coglet-alpha.
        for step in 0..<4 {
            clock.advance(byMs: 500)
            let result = try await adapter.capture(args: args, cogletID: "coglet-alpha", ownerID: "owner-1")
            XCTAssertEqual(result.frameID.count, 32, "Capture \(step + 1) should succeed")
        }

        // Capture 5 within the same 10s window fails resource_exhausted.
        do {
            _ = try await adapter.capture(args: args, cogletID: "coglet-alpha", ownerID: "owner-1")
            XCTFail("5th capture within 10s must fail resource_exhausted")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .resourceExhausted)
            XCTAssertEqual(error.wireCode, "resource_exhausted")
        }

        // Different coglet has its own independent 4/10s quota.
        let betaResult = try await adapter.capture(args: args, cogletID: "coglet-beta", ownerID: "owner-2")
        XCTAssertEqual(betaResult.frameID.count, 32)

        // Advance past the first capture's 10,000 ms window -> coglet-alpha can capture again.
        clock.advance(byMs: 8_500) // 10,000 ms after capture #1 (which was at 50,500)
        let recovered = try await adapter.capture(args: args, cogletID: "coglet-alpha", ownerID: "owner-1")
        XCTAssertEqual(recovered.frameID.count, 32)
    }

    func testTCCOnlyRequestedOnExplicitUserOptInAndRevocationPurgesStore() async throws {
        let clock = VirtualMonotonicClock()
        let permissions = MockPermissionProvider(granted: false, grantOnRequest: true)
        let events = EventRecorder()
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: false,
            permissionProvider: permissions,
            windowProvider: MockWindowMetadataProvider(
                metadata: ActiveWindowMetadata(
                    displayID: 1,
                    windowID: 333,
                    owningProcessID: 4242,
                    appBundleID: "com.apple.Notes",
                    appName: "Notes",
                    windowTitle: "Draft",
                    bounds: try sampleRect()
                )
            ),
            captureProvider: MockFrameCaptureProvider(payloads: [try samplePayload()]),
            clock: clock,
            eventHandler: { events.record($0, $1) }
        )

        // Metadata read never prompts TCC.
        let win = try await adapter.activeWindow()
        XCTAssertEqual(win.windowTitle, "Draft")
        XCTAssertEqual(permissions.requestCallCount, 0)

        // Capture while opted-out fails permission_denied and never prompts TCC.
        let args = try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 0, maxEdgePx: 1024)
        do {
            _ = try await adapter.capture(args: args, cogletID: "face", ownerID: "owner-1")
            XCTFail("Expected permissionDenied before opt-in")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }
        XCTAssertEqual(permissions.requestCallCount, 0)

        // Explicit user opt-in requests permission and enables capture.
        let optedIn = await adapter.requestUserOptInPermission()
        XCTAssertTrue(optedIn)
        XCTAssertEqual(permissions.requestCallCount, 1)

        let captured = try await adapter.capture(args: args, cogletID: "face", ownerID: "owner-1")
        let countBefore = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(countBefore, 1)

        // Simulate macOS Screen Recording TCC revocation: next capture purges frames and emits screen.revoked.
        permissions.setGranted(false)
        do {
            _ = try await adapter.capture(args: args, cogletID: "face", ownerID: "owner-1")
            XCTFail("Expected permissionDenied after TCC revocation")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }
        let countAfterTCC = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(countAfterTCC, 0)
        XCTAssertEqual(events.all.last?.0, "screen.revoked")
        XCTAssertEqual(events.all.last?.1, ScreenRevokedEvent(reason: .tccRevoked).cborValue())

        // Re-grant, capture, then toggle off -> immediate policy_disabled purge.
        permissions.setGranted(true)
        _ = try await adapter.capture(args: args, cogletID: "face", ownerID: "owner-1")
        let countBeforeToggle = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(countBeforeToggle, 1)

        await adapter.setCaptureEnabled(false)
        let countAfterToggle = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(countAfterToggle, 0)
        XCTAssertEqual(events.all.last?.0, "screen.revoked")
        XCTAssertEqual(events.all.last?.1, ScreenRevokedEvent(reason: .policyDisabled).cborValue())

        // Quit / shutdown also emits session_closed and purges.
        await adapter.setCaptureEnabled(true)
        _ = try await adapter.capture(args: args, cogletID: "face", ownerID: "owner-1")
        await adapter.shutdown()
        let countAfterQuit = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(countAfterQuit, 0)
        XCTAssertEqual(events.all.last?.0, "screen.revoked")
        XCTAssertEqual(events.all.last?.1, ScreenRevokedEvent(reason: .sessionClosed).cborValue())

        _ = captured
    }

    // MARK: 7. ActiveDocumentReader PDF/Text Extraction & 65,536-byte / 32-page Hard Caps

    func testActiveDocumentReaderRequiresSeparateGrantAndRefusesDirectories() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-doc-test-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let noteURL = tempDir.appendingPathComponent("notes.md")
        try "# Hello Softmax\n".write(to: noteURL, atomically: true, encoding: .utf8)

        let docProvider = MockDocumentProvider(
            context: FrontmostDocumentContext(
                documentURL: noteURL,
                windowTitle: "notes.md",
                appBundleID: "com.apple.TextEdit"
            )
        )
        let reader = ActiveDocumentReader(isGrantEnabled: false, provider: docProvider)
        let args = try ScreenDocumentArgs(maxBytes: 4096, maxPages: 8)

        // Without separate screen.document grant -> permissionDenied.
        do {
            _ = try await reader.readDocument(args: args)
            XCTFail("Expected permissionDenied when screen.document grant is off")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }

        await reader.setGrantEnabled(true)
        let result = try await reader.readDocument(args: args)
        XCTAssertEqual(result.mime, "text/markdown")
        XCTAssertEqual(result.title, "notes.md")
        XCTAssertEqual(result.pageCount, 1)
        XCTAssertFalse(result.truncated)
        XCTAssertEqual(result.text, "# Hello Softmax\n")
        XCTAssertEqual(result.docSHA256, screenSHA256Hex(try Data(contentsOf: noteURL)))

        // Never walks folders: directory URL must return notFound.
        docProvider.setContext(FrontmostDocumentContext(
            documentURL: tempDir,
            windowTitle: "Folder",
            appBundleID: "com.apple.finder"
        ))
        do {
            _ = try await reader.readDocument(args: args)
            XCTFail("Expected notFound for directory URL")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .notFound)
        }

        // Absent AXDocument URL returns notFound.
        docProvider.setContext(FrontmostDocumentContext(
            documentURL: nil,
            windowTitle: "Untitled",
            appBundleID: "com.apple.TextEdit"
        ))
        do {
            _ = try await reader.readDocument(args: args)
            XCTFail("Expected notFound when window has no AXDocument URL")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .notFound)
        }
    }

    func testActiveDocumentReaderEnforces65536ByteCapWithUTF8Safety() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-doc-bytes-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        // 70,000+ bytes of multi-byte UTF-8 CSV data (4-byte emoji + ASCII).
        let row = "col1,col2,🚀\n" // 15 UTF-8 bytes per row
        let hugeCSV = String(repeating: row, count: 5_000) // 75,000 bytes
        let csvURL = tempDir.appendingPathComponent("metrics.csv")
        try hugeCSV.write(to: csvURL, atomically: true, encoding: .utf8)

        let reader = ActiveDocumentReader(
            isGrantEnabled: true,
            provider: MockDocumentProvider(
                context: FrontmostDocumentContext(
                    documentURL: csvURL,
                    windowTitle: "metrics.csv",
                    appBundleID: "com.apple.Numbers"
                )
            )
        )

        // Hard cap at 65,536 bytes.
        let fullCapArgs = try ScreenDocumentArgs(maxBytes: 65_536, maxPages: 32)
        let result = try await reader.readDocument(args: fullCapArgs)
        XCTAssertEqual(result.mime, "text/csv")
        XCTAssertTrue(result.truncated)
        XCTAssertLessThanOrEqual(result.text.utf8.count, 65_536)
        XCTAssertGreaterThan(result.text.utf8.count, 65_500)
        XCTAssertEqual(result.docSHA256, screenSHA256Hex(try Data(contentsOf: csvURL)))

        // Round-trip through strict CBOR encoding to verify wire compliance.
        let encoded = try CBORCodec.encodeProfile(result.cborValue())
        let roundTripped = try ScreenDocumentResult(cborValue: try CBORCodec.decodeProfile(encoded))
        XCTAssertEqual(roundTripped, result)

        // Out-of-bounds args rejected.
        XCTAssertThrowsError(try ScreenDocumentArgs(maxBytes: 1_023, maxPages: 1))
        XCTAssertThrowsError(try ScreenDocumentArgs(maxBytes: 65_537, maxPages: 1))
        XCTAssertThrowsError(try ScreenDocumentArgs(maxBytes: 1_024, maxPages: 0))
        XCTAssertThrowsError(try ScreenDocumentArgs(maxBytes: 1_024, maxPages: 33))
    }

    func testActiveDocumentReaderPDFExtractionAnd32PageHardCap() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-doc-pdf-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let pdfURL = tempDir.appendingPathComponent("report.pdf")
        try writeMultiPagePDF(to: pdfURL, pageCount: 40) { pageNumber in
            "Softmax Report PageMarker-\(pageNumber)"
        }

        let reader = ActiveDocumentReader(
            isGrantEnabled: true,
            provider: MockDocumentProvider(
                context: FrontmostDocumentContext(
                    documentURL: pdfURL,
                    windowTitle: "report.pdf",
                    appBundleID: "com.apple.Preview"
                )
            )
        )

        // 32-page hard cap on a 40-page PDF.
        let result32 = try await reader.readDocument(args: try ScreenDocumentArgs(maxBytes: 65_536, maxPages: 32))
        XCTAssertEqual(result32.mime, "application/pdf")
        XCTAssertEqual(result32.pageCount, 40)
        XCTAssertTrue(result32.truncated)
        XCTAssertTrue(result32.text.contains("PageMarker-1"))
        XCTAssertTrue(result32.text.contains("PageMarker-32"))
        XCTAssertFalse(result32.text.contains("PageMarker-33"), "Must never extract beyond the 32-page cap")
        XCTAssertEqual(result32.docSHA256, screenSHA256Hex(try Data(contentsOf: pdfURL)))

        // Smaller max_pages (3) extracts only pages 1..3.
        let result3 = try await reader.readDocument(args: try ScreenDocumentArgs(maxBytes: 65_536, maxPages: 3))
        XCTAssertEqual(result3.pageCount, 40)
        XCTAssertTrue(result3.truncated)
        XCTAssertTrue(result3.text.contains("PageMarker-3"))
        XCTAssertFalse(result3.text.contains("PageMarker-4"))

        // Small PDF within limits is not truncated.
        let smallPDF = tempDir.appendingPathComponent("short.pdf")
        try writeMultiPagePDF(to: smallPDF, pageCount: 2) { "ShortPage-\($0)" }
        let shortResult = try await reader.extractDocument(
            at: smallPDF,
            windowTitle: "short.pdf",
            args: try ScreenDocumentArgs(maxBytes: 4_096, maxPages: 10)
        )
        XCTAssertEqual(shortResult.pageCount, 2)
        XCTAssertFalse(shortResult.truncated)
        XCTAssertTrue(shortResult.text.contains("ShortPage-1"))
        XCTAssertTrue(shortResult.text.contains("ShortPage-2"))
    }

    // MARK: 8. Review Hardening & Reentrancy Regressions

    func testMidSettleRevocationAndDisableCancelCaptureWithoutStoringOrEmittingFrameReady() async throws {
        // Case A: setCaptureEnabled(false) runs mid-settle while capture() is suspended in settleSampler.
        do {
            let clock = HookedMonotonicClock(startMs: 5_000)
            let spillDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("softmax-reentrancy-a-\(UUID().uuidString)", isDirectory: true)
            defer { try? FileManager.default.removeItem(at: spillDir) }

            let store = PrivateFrameStore(clock: clock, maxMemoryBytes: 1, spillDirectory: spillDir)
            let events = EventRecorder()
            let adapter = ScreenCaptureAdapter(
                isCaptureEnabled: true,
                frameStore: store,
                permissionProvider: MockPermissionProvider(granted: true),
                windowProvider: MockWindowMetadataProvider(
                    metadata: ActiveWindowMetadata(
                        displayID: 1,
                        windowID: 400,
                        owningProcessID: 4242,
                        appBundleID: "com.apple.TextEdit",
                        appName: "TextEdit",
                        windowTitle: "Doc.txt",
                        bounds: try sampleRect()
                    )
                ),
                captureProvider: MockFrameCaptureProvider(payloads: [
                    try samplePayload(fingerprint: 1),
                    try samplePayload(fingerprint: 1)
                ]),
                clock: clock,
                eventHandler: { events.record($0, $1) }
            )

            clock.setOnSleep {
                await adapter.setCaptureEnabled(false)
            }

            do {
                _ = try await adapter.capture(
                    args: try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 80, maxEdgePx: 1024),
                    cogletID: "face",
                    ownerID: "owner-1"
                )
                XCTFail("Expected permissionDenied when disabled mid-settle")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .permissionDenied)
            }

            let liveCount = await store.liveFrameCount()
            let spilled = await store.spilledFileURLs()
            XCTAssertEqual(liveCount, 0)
            XCTAssertTrue(spilled.isEmpty)
            XCTAssertEqual(events.all.map(\.0), ["screen.revoked"])
            XCTAssertEqual(events.all.first?.1, ScreenRevokedEvent(reason: .policyDisabled).cborValue())
        }

        // Case B: handleRevocation(.tccRevoked) runs mid-settle while capture() is suspended.
        do {
            let clock = HookedMonotonicClock(startMs: 6_000)
            let spillDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("softmax-reentrancy-b-\(UUID().uuidString)", isDirectory: true)
            defer { try? FileManager.default.removeItem(at: spillDir) }

            let store = PrivateFrameStore(clock: clock, maxMemoryBytes: 1, spillDirectory: spillDir)
            let permissions = MockPermissionProvider(granted: true)
            let events = EventRecorder()
            let adapter = ScreenCaptureAdapter(
                isCaptureEnabled: true,
                frameStore: store,
                permissionProvider: permissions,
                windowProvider: MockWindowMetadataProvider(
                    metadata: ActiveWindowMetadata(
                        displayID: 1,
                        windowID: 401,
                        owningProcessID: 4242,
                        appBundleID: "com.apple.TextEdit",
                        appName: "TextEdit",
                        windowTitle: "Doc.txt",
                        bounds: try sampleRect()
                    )
                ),
                captureProvider: MockFrameCaptureProvider(payloads: [
                    try samplePayload(fingerprint: 2),
                    try samplePayload(fingerprint: 2)
                ]),
                clock: clock,
                eventHandler: { events.record($0, $1) }
            )

            clock.setOnSleep {
                permissions.setGranted(false)
                await adapter.handleRevocation(reason: .tccRevoked)
            }

            do {
                _ = try await adapter.capture(
                    args: try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 80, maxEdgePx: 1024),
                    cogletID: "face",
                    ownerID: "owner-1"
                )
                XCTFail("Expected permissionDenied when TCC revoked mid-settle")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .permissionDenied)
            }

            let liveCount = await store.liveFrameCount()
            let spilled = await store.spilledFileURLs()
            XCTAssertEqual(liveCount, 0)
            XCTAssertTrue(spilled.isEmpty)
            XCTAssertEqual(events.all.map(\.0), ["screen.revoked"])
            XCTAssertEqual(events.all.first?.1, ScreenRevokedEvent(reason: .tccRevoked).cborValue())
        }

        // Case C: PrivateFrameStore atomically rejects stale expectedGrantEpoch without writing a spill file.
        do {
            let clock = VirtualMonotonicClock()
            let spillDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("softmax-stale-epoch-\(UUID().uuidString)", isDirectory: true)
            defer { try? FileManager.default.removeItem(at: spillDir) }

            let store = PrivateFrameStore(clock: clock, maxMemoryBytes: 1, spillDirectory: spillDir)
            let staleEpoch = await store.currentGrantEpoch()
            _ = await store.purge(reason: .tccRevoked)

            do {
                _ = try await store.store(
                    imageData: Data(repeating: 0x55, count: 64),
                    mime: .jpeg,
                    widthPx: 640,
                    heightPx: 480,
                    bounds: try sampleRect(),
                    ownerID: "owner-1",
                    expectedGrantEpoch: staleEpoch
                )
                XCTFail("Expected permissionDenied for stale grant epoch")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .permissionDenied)
            }
            let liveCount = await store.liveFrameCount()
            let spilled = await store.spilledFileURLs()
            XCTAssertEqual(liveCount, 0)
            XCTAssertTrue(spilled.isEmpty)
            XCTAssertFalse(FileManager.default.fileExists(atPath: spillDir.path))
        }
    }

    func testWindowSwitchToPrivateMidSettleIsRefused() async throws {
        let clock = HookedMonotonicClock(startMs: 7_000)
        let windowProvider = MockWindowMetadataProvider(
            metadata: ActiveWindowMetadata(
                displayID: 1,
                windowID: 500,
                owningProcessID: 4242,
                appBundleID: "com.apple.TextEdit",
                appName: "TextEdit",
                windowTitle: "Notes.txt",
                bounds: try sampleRect()
            )
        )
        let events = EventRecorder()
        let adapter = ScreenCaptureAdapter(
            isCaptureEnabled: true,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: windowProvider,
            captureProvider: MockFrameCaptureProvider(payloads: [
                try samplePayload(fingerprint: 9),
                try samplePayload(fingerprint: 9)
            ]),
            clock: clock,
            eventHandler: { events.record($0, $1) }
        )

        let privateMeta = ActiveWindowMetadata(
            displayID: 1,
            windowID: 501,
            owningProcessID: 7777,
            appBundleID: "com.1password.1password",
            appName: "1Password",
            windowTitle: "Vault",
            bounds: try sampleRect()
        )
        clock.setOnSleep {
            windowProvider.setMetadata(privateMeta)
        }

        do {
            _ = try await adapter.capture(
                args: try ScreenCaptureArgs(scope: .activeDisplay, settleMs: 80, maxEdgePx: 1024),
                cogletID: "face",
                ownerID: "owner-1"
            )
            XCTFail("Expected permissionDenied when frontmost window switches to private mid-settle")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .permissionDenied)
        }

        let liveCount = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(liveCount, 0)
        XCTAssertTrue(events.all.isEmpty)
    }

    func testCGDisplayCoordinateMatchingAcrossStackedMultiMonitorLayout() {
        // CoreGraphics top-left global coordinates:
        // Main laptop display at (0, 0, 1728, 1117), external display stacked ABOVE it at (0, -1440, 2560, 1440).
        let displays: [(displayID: UInt64, bounds: CGRect)] = [
            (displayID: 10, bounds: CGRect(x: 0, y: 0, width: 1728, height: 1117)),
            (displayID: 20, bounds: CGRect(x: 0, y: -1440, width: 2560, height: 1440))
        ]

        // Window on upper external display (negative Y in CoreGraphics top-left coordinates).
        let upperWindow = CGRect(x: 400, y: -1000, width: 1200, height: 700)
        XCTAssertEqual(
            LiveActiveWindowMetadataProvider.displayIDContaining(cgRect: upperWindow, displayBounds: displays),
            20
        )

        // Window on lower main display (positive Y in CoreGraphics top-left coordinates).
        let lowerWindow = CGRect(x: 100, y: 200, width: 800, height: 600)
        XCTAssertEqual(
            LiveActiveWindowMetadataProvider.displayIDContaining(cgRect: lowerWindow, displayBounds: displays),
            10
        )

        // Window whose center is off-screen to the right of display 20 still resolves by intersection area.
        let partiallyOffscreen = CGRect(x: 2400, y: -800, width: 600, height: 400)
        XCTAssertEqual(
            LiveActiveWindowMetadataProvider.displayIDContaining(cgRect: partiallyOffscreen, displayBounds: displays),
            20
        )
    }

    func testActiveDocumentReaderRejectsNonRegularFilesAndEnforcesFileSizeCeiling() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("softmax-doc-hardening-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        // Verify default file-size ceiling matches 64 MiB.
        XCTAssertEqual(ActiveDocumentReader.maxDocumentFileSizeBytes, 64 * 1024 * 1024)

        // 1. Non-regular file (POSIX FIFO) must fail unsupported immediately without blocking.
        let fifoURL = tempDir.appendingPathComponent("named-pipe.txt")
        XCTAssertEqual(mkfifo(fifoURL.path, 0o600), 0, "mkfifo should succeed in temp dir")

        let reader = ActiveDocumentReader(
            isGrantEnabled: true,
            provider: MockDocumentProvider(
                context: FrontmostDocumentContext(
                    documentURL: fifoURL,
                    windowTitle: "named-pipe.txt",
                    appBundleID: "com.apple.TextEdit"
                )
            ),
            maxFileSizeBytes: 2_048
        )
        let args = try ScreenDocumentArgs(maxBytes: 1_024, maxPages: 4)

        do {
            _ = try await reader.readDocument(args: args)
            XCTFail("Expected unsupported for non-regular FIFO file")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .unsupported)
        }

        // 2. Oversized text file exceeding file-size ceiling fails resourceExhausted before hashing/reading.
        let oversizedTxt = tempDir.appendingPathComponent("oversized.txt")
        try String(repeating: "A", count: 4_096).write(to: oversizedTxt, atomically: true, encoding: .utf8)
        do {
            _ = try await reader.extractDocument(at: oversizedTxt, windowTitle: "oversized.txt", args: args)
            XCTFail("Expected resourceExhausted when text file exceeds maxFileSizeBytes")
        } catch let error as ScreenPerceptionError {
            XCTAssertEqual(error, .resourceExhausted)
        }

        // 3. Regular text file within ceiling succeeds.
        let withinCapTxt = tempDir.appendingPathComponent("small.txt")
        try String(repeating: "B", count: 1_024).write(to: withinCapTxt, atomically: true, encoding: .utf8)
        let ok = try await reader.extractDocument(at: withinCapTxt, windowTitle: "small.txt", args: args)
        XCTAssertEqual(ok.text.utf8.count, 1_024)
        XCTAssertFalse(ok.truncated)
    }

    func testRectPxClampedNeverTrapsOnExtremeFiniteOrNonFiniteDoubles() {
        let huge = RectPx.clamped(
            displayID: 1,
            x: 1e20,
            y: -1e20,
            width: 1e20,
            height: Double.greatestFiniteMagnitude,
            scaleFactor: 1e20
        )
        XCTAssertEqual(huge.x, RectPx.maxCoordinate)
        XCTAssertEqual(huge.y, RectPx.minCoordinate)
        XCTAssertEqual(huge.width, RectPx.maxDimension)
        XCTAssertEqual(huge.height, RectPx.maxDimension)
        XCTAssertEqual(huge.scaleMilli, RectPx.maxScaleMilli)

        let nonFinite = RectPx.clamped(
            displayID: 2,
            x: .nan,
            y: -.infinity,
            width: .infinity,
            height: -50.0,
            scaleFactor: .nan
        )
        XCTAssertEqual(nonFinite.x, 0)
        XCTAssertEqual(nonFinite.y, 0)
        XCTAssertEqual(nonFinite.width, RectPx.minDimension)
        XCTAssertEqual(nonFinite.height, RectPx.minDimension)
        XCTAssertEqual(nonFinite.scaleMilli, RectPx.minScaleMilli)
    }
}

// MARK: - Thread-safe Test Helpers

private final class HookedMonotonicClock: ScreenMonotonicClock, @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64
    private var onSleep: (@Sendable () async -> Void)?

    init(startMs: UInt64 = 1_000) {
        self.currentMs = startMs
    }

    func setOnSleep(_ hook: (@Sendable () async -> Void)?) {
        lock.withLock {
            onSleep = hook
        }
    }

    func nowMs() -> UInt64 {
        lock.withLock { currentMs }
    }

    func sleep(milliseconds: UInt64) async throws {
        let hook = lock.withLock { () -> (@Sendable () async -> Void)? in
            currentMs &+= milliseconds
            let currentHook = onSleep
            onSleep = nil
            return currentHook
        }
        if let hook {
            await hook()
        }
    }
}

private final class LockedSequence<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private let items: [T]
    private var idx = 0

    init(_ items: [T]) {
        self.items = items
    }

    func next() -> T {
        lock.lock()
        let item = items[min(idx, items.count - 1)]
        idx += 1
        lock.unlock()
        return item
    }
}

private final class LockedCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0

    func increment() -> Int {
        lock.lock()
        value += 1
        let v = value
        lock.unlock()
        return v
    }
}

// MARK: - Screen context (ADR-0063)

/// `screen.capture` for computer use: policy, rate limit and the size of the picture.
final class ComputerScreenshotTests: XCTestCase {
    /// Noise, so that JPEG cannot make it small by itself.
    private func noise(width: Int, height: Int) throws -> Data {
        var generator = SystemRandomNumberGenerator()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        for index in bytes.indices { bytes[index] = UInt8.random(in: 0...255, using: &generator) }
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        let image = try XCTUnwrap(CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
            bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: provider,
            decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        return try LiveScreenCaptureKitProvider.encode(cgImage: image, mime: .jpeg, jpegQuality: 0.95)
    }

    private func makeAdapter(enabled: Bool, app: String = "com.apple.Terminal", limit: Int = 30,
                             width: Int = 1536, height: Int = 960) throws
        -> ScreenCaptureAdapter {
        let bounds = try RectPx(displayID: 5, x: 0, y: 0, width: 1440, height: 900, scaleMilli: 2000)
        let data = try noise(width: width, height: height)
        return ScreenCaptureAdapter(isCaptureEnabled: enabled,
            permissionProvider: MockPermissionProvider(granted: true),
            windowProvider: MockWindowMetadataProvider(metadata: ActiveWindowMetadata(displayID: 5,
                windowID: 9, owningProcessID: 1, appBundleID: app, appName: "App", windowTitle: "title",
                bounds: bounds)),
            captureProvider: MockFrameCaptureProvider(payloads: [CapturedFramePayload(imageData: data,
                mime: .jpeg, widthPx: 1536, heightPx: 960, bounds: bounds, appBundleID: app,
                windowTitle: "title", fingerprint: 1)]),
            capturesPerRateWindow: limit)
    }

    private func take(_ adapter: ScreenCaptureAdapter) async throws -> ComputerScreenshot.Shot {
        try await ComputerScreenshot.take(scope: .activeDisplay, maxEdgePx: 1536, adapter: adapter)
    }

    func testAPictureFitsTheLimitAndNothingStaysCached() async throws {
        let adapter = try makeAdapter(enabled: true)
        let shot = try await take(adapter)
        XCTAssertLessThanOrEqual(shot.picture.base64.utf8.count, ScreenPictureEncoder.maxBase64Bytes)
        let decoded = try XCTUnwrap(Data(base64Encoded: shot.picture.base64))
        XCTAssertEqual(Array(decoded.prefix(2)), [0xff, 0xd8])
        XCTAssertEqual(shot.displayID, 5)
        XCTAssertEqual(shot.windowTitle, "title")
        let left = await adapter.frameStore.liveFrameCount()
        XCTAssertEqual(left, 0)
    }

    func testASmallPictureKeepsItsSize() throws {
        let picture = try ScreenPictureEncoder.jpeg(from: try noise(width: 48, height: 48))
        XCTAssertEqual([picture.width, picture.height], [48, 48])
        XCTAssertEqual(Data(base64Encoded: picture.base64)?.prefix(2), Data([0xff, 0xd8]))
    }

    func testAPictureTooLargeAtAnyQualityIsMadeSmaller() throws {
        let picture = try ScreenPictureEncoder.jpeg(from: try noise(width: 1536, height: 960), maxBase64Bytes: 40_000)
        XCTAssertLessThan(picture.width, 1536)
        XCTAssertLessThanOrEqual(picture.base64.utf8.count, 40_000)
    }

    func testOffOrPrivateTakesNoPicture() async throws {
        for adapter in [try makeAdapter(enabled: false), try makeAdapter(enabled: true, app: "com.bitwarden.desktop")] {
            do {
                _ = try await take(adapter)
                XCTFail("expected permissionDenied")
            } catch { XCTAssertEqual(error as? ScreenPerceptionError, .permissionDenied) }
        }
    }

    func testTheRaisedRateLimitIsStillALimit() async throws {
        let adapter = try makeAdapter(enabled: true, limit: 5, width: 64, height: 64)
        for _ in 0..<5 { _ = try await take(adapter) }
        do {
            _ = try await take(adapter)
            XCTFail("expected resourceExhausted")
        } catch { XCTAssertEqual(error as? ScreenPerceptionError, .resourceExhausted) }
        XCTAssertGreaterThan(ScreenCaptureAdapter.computerUseCapturesPerRateWindow,
                             ScreenCaptureAdapter.maxCapturesPerRateWindow)
    }
}

final class ScreenContextTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)

    func testClicksAreFewAndShortLived() {
        var clicks = ScreenContextClicks()
        clicks.add(bundleID: "a", app: "Old", at: now.addingTimeInterval(-601))
        clicks.add(bundleID: "a", app: "Older than shown", at: now.addingTimeInterval(-301))
        clicks.add(bundleID: "a", app: "New", at: now.addingTimeInterval(-5))
        XCTAssertEqual(clicks.recent(now: now).map(\.app), ["New"])
        for _ in 0..<50 { clicks.add(bundleID: "a", app: "Many", at: now) }
        XCTAssertEqual(clicks.recent(now: now).count, ScreenContextClicks.kept)
        clicks.clear()
        XCTAssertTrue(clicks.recent(now: now).isEmpty)
    }

    func testFactsLeaveOutPasswordManagersAndMergeTheBrowser() throws {
        let chrome = ScreenContextObserver.App(bundleID: "com.google.Chrome", name: "Google Chrome")
        let vault = ScreenContextObserver.App(bundleID: "com.apple.Passwords", name: "Passwords")
        func click(_ app: ScreenContextObserver.App) -> ScreenContextClicks.Click {
            var clicks = ScreenContextClicks()
            clicks.add(bundleID: app.bundleID, app: app.name, at: now.addingTimeInterval(-9))
            return clicks.recent(now: now)[0]
        }
        let clicks = [click(chrome), click(vault), click(.init(bundleID: "com.apple.finder", name: "Finder"))]
        let browser: [String: Any] = ["tab": "open", "site": "www.wikipedia.org", "page": ["scrolled_percent": 0], "clicks": [["seconds_ago": 2, "site": "www.wikipedia.org", "kind": "link"]]]
        let facts = ScreenContextObserver.facts(front: chrome, mouse: (chrome, now), clicks: clicks,
                                                browser: browser, browserBundleID: chrome.bundleID, now: now)
        XCTAssertEqual(facts["app_in_front"] as? String, "Google Chrome")
        XCTAssertEqual((facts["chrome"] as? [String: Any])?.keys.sorted(), ["in_front", "page", "site", "tab"])
        let behind = ScreenContextObserver.facts(front: .init(bundleID: "com.apple.finder", name: "Finder"), mouse: nil, clicks: [],
                                                 browser: browser, browserBundleID: chrome.bundleID, now: now)
        XCTAssertEqual((behind["chrome"] as? [String: Any])?.keys.sorted(), ["site", "tab"])
        let rows = try XCTUnwrap(facts["clicks"] as? [[String: Any]])
        XCTAssertEqual(rows.map { $0["app"] as? String ?? $0["site"] as? String }, ["Finder", "www.wikipedia.org"])
        // Without the extension, the app's own note about Chrome is all there is.
        let plain = ScreenContextObserver.facts(front: vault, mouse: (vault, now), clicks: clicks,
                                                browser: nil, browserBundleID: chrome.bundleID, now: now)
        XCTAssertEqual(plain.keys.sorted(), ["clicks"])
        XCTAssertEqual((plain["clicks"] as? [[String: Any]])?.count, 2)
        XCTAssertTrue(JSONSerialization.isValidJSONObject(facts))
    }

    func testTheTopmostWindowOwnsThePointer() {
        let display = CGRect(x: 0, y: 0, width: 1000, height: 800)
        func window(_ pid: Int, layer: Int, _ rect: CGRect) -> [String: Any] {
            [kCGWindowOwnerPID as String: pid, kCGWindowLayer as String: layer, kCGWindowAlpha as String: 1,
             kCGWindowBounds as String: rect.dictionaryRepresentation]
        }
        let windows = [window(1, layer: 25, display), window(9, layer: 3, CGRect(x: 0, y: 0, width: 300, height: 300)),
                       window(2, layer: 24, CGRect(x: 0, y: 0, width: 1000, height: 30)), window(3, layer: 0, display)]
        func owner(_ x: Double, _ y: Double) -> pid_t? {
            ScreenContextObserver.owner(at: CGPoint(x: x, y: y), in: windows, display: display, excluding: 9)
        }
        XCTAssertEqual(owner(500, 10), 2, "the menu bar is not the window under it")
        XCTAssertEqual(owner(500, 400), 3, "a clear system window over the display is not in the way")
        XCTAssertEqual(owner(100, 100), 3, "Softmax's own panel is not either")
        XCTAssertNil(owner(2000, 10))
    }
}

import AppKit
import SoftmaxCore

/// Serves `screen.capture` while the Screen & Monitoring switch is on.
@MainActor final class ComputerScreenCapture: SoftmaxPlugin, ScreenShooting {
    let descriptor = ComputerUseCapability.screen.descriptor
    let adapter: ScreenCaptureAdapter
    /// The last switch change on its way to the adapter, so that changes arrive in order.
    private var pending: Task<Void, Never>?

    init(adapter: ScreenCaptureAdapter = ScreenCaptureAdapter(
        capturesPerRateWindow: ScreenCaptureAdapter.computerUseCapturesPerRateWindow)) {
        self.adapter = adapter
    }

    func activate() { sync(true) }
    func deactivate() { sync(false) }

    private func sync(_ on: Bool) {
        let previous = pending, adapter = adapter
        pending = Task {
            await previous?.value
            await adapter.setCaptureEnabled(on)
        }
    }

    func shoot(_ request: ScreenShotRequest) async -> [String: Any] {
        await pending?.value
        do {
            let shot = try await ComputerScreenshot.take(request, adapter: adapter)
            let app = NSRunningApplication.runningApplications(withBundleIdentifier: shot.appBundleID)
                .first?.localizedName ?? shot.appBundleID
            return ["data": shot.picture.base64, "width": shot.picture.width, "height": shot.picture.height,
                    "display_id": shot.displayID, "app": app, "window_title": shot.windowTitle]
        } catch let error as ScreenPerceptionError {
            return ["error": error.wireCode]
        } catch { return ["error": "Unavailable"] }
    }
}

extension ComputerScreenshot {
    static func take(_ request: ScreenShotRequest, adapter: ScreenCaptureAdapter) async throws -> Shot {
        let scope: ScreenCaptureScope = switch request.scope {
        case .activeDisplay: .activeDisplay
        case .activeWindow: .activeWindow
        case .cursorDisplay: .cursorDisplay
        case .window(let id): .window(id)
        }
        return try await take(scope: scope, maxEdgePx: UInt64(request.maxEdge), adapter: adapter)
    }
}

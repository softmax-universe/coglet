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

    /// A fresh element snapshot of an app, or nil while Mouse, Keyboard & UI Control is off.
    var elements: (@MainActor (String) async -> AXSnapshot?)?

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
            var answer: [String: Any] = ["data": shot.picture.base64, "width": shot.picture.width,
                "height": shot.picture.height, "display_id": shot.displayID, "app": app, "window_title": shot.windowTitle]
            if request.annotateElements { await annotate(&answer, shot) }
            return answer
        } catch let error as ScreenPerceptionError {
            return ["error": error.wireCode]
        } catch { return ["error": "Unavailable"] }
    }

    private func annotate(_ answer: inout [String: Any], _ shot: ComputerScreenshot.Shot) async {
        guard let snapshot = await elements?(shot.appBundleID) else {
            answer["annotation"] = "No element tags: Mouse, Keyboard & UI Control is off, or this app cannot be read."
            return
        }
        let area = CGRect(x: CGFloat(shot.bounds.x), y: CGFloat(shot.bounds.y),
                          width: CGFloat(shot.bounds.width), height: CGFloat(shot.bounds.height))
        let tags = MacOSElementTags.tags(snapshot.nodes, area: area,
            picture: CGSize(width: shot.picture.width, height: shot.picture.height))
        let base64 = shot.picture.base64
        let drawing = Task.detached(priority: .userInitiated) { try MacOSElementTags.draw(tags, on: base64) }
        guard let picture = try? await drawing.value else { return }
        answer["data"] = picture.base64
        answer["width"] = picture.width
        answer["height"] = picture.height
        answer["elements"] = AXTree.bounded(tags.map(\.node), maxBytes: 16_000).nodes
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

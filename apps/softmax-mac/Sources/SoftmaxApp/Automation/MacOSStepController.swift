import AppKit
import CogletTypes
import SoftmaxRuntime
import SwiftUI

@MainActor
final class MacOSStepController {
    struct Desktop {
        let prepare: @MainActor (MacOSStep) throws -> MacOSStepTarget
        let execute: @MainActor (MacOSStep, MacOSStepTarget, MacOSEscapeInterlock, @escaping @Sendable () -> Bool) async throws -> Void
        let arm: @MainActor (MacOSEscapeInterlock) async -> Bool

        init(prepare: @escaping @MainActor (MacOSStep) throws -> MacOSStepTarget,
             execute: @escaping @MainActor (MacOSStep, MacOSStepTarget, MacOSEscapeInterlock, @escaping @Sendable () -> Bool) async throws -> Void,
             arm: @escaping @MainActor (MacOSEscapeInterlock) async -> Bool = { await $0.start() }) {
            self.prepare = prepare
            self.execute = execute
            self.arm = arm
        }
    }

    private let desktop: Desktop
    private let confirm: @MainActor (MacOSStep, MacOSStepTarget, @escaping @Sendable () -> Bool) async -> Bool
    private var executing = false

    init(desktop: Desktop,
         confirm: @escaping @MainActor (MacOSStep, MacOSStepTarget, @escaping @Sendable () -> Bool) async -> Bool) {
        self.desktop = desktop
        self.confirm = confirm
    }

    convenience init(targets: MacOSTargetValidator) {
        let input = MacOSDesktopInput(targets: targets)
        let consent = MacOSNativeConsent()
        self.init(desktop: Desktop(prepare: input.prepare, execute: input.execute), confirm: consent.confirm)
    }

    func perform(_ step: MacOSStep, authorized: @escaping @Sendable () -> Bool,
                 interrupted: @escaping @Sendable (MacOSInterruption) -> Void) async throws {
        guard !executing else { throw ExtensionSurfaceFailure.conflict }
        guard !Task.isCancelled, authorized() else { throw ExtensionSurfaceFailure.cancelled }
        executing = true
        defer { executing = false }

        let target = try desktop.prepare(step)
        let approved = await confirm(step, target, authorized)
        guard !Task.isCancelled, authorized() else { throw ExtensionSurfaceFailure.cancelled }
        guard approved else { throw ExtensionSurfaceFailure.permissionDenied }

        let interlock = MacOSEscapeInterlock(pid: target.identity.pid, interrupted: interrupted)
        defer { interlock.close() }
        do {
            try await withTaskCancellationHandler {
                guard await desktop.arm(interlock) else {
                    guard !Task.isCancelled else { throw ExtensionSurfaceFailure.cancelled }
                    throw ExtensionSurfaceFailure.permissionDenied
                }
                guard !Task.isCancelled, authorized() else {
                    interlock.abort(.kill)
                    throw ExtensionSurfaceFailure.cancelled
                }
                try await desktop.execute(step, target, interlock, authorized)
            } onCancel: {
                interlock.abort(.kill)
            }
            guard interlock.close() == nil else { throw ExtensionSurfaceFailure.cancelled }
        } catch {
            if interlock.close() != nil || error is CancellationError { throw ExtensionSurfaceFailure.cancelled }
            throw error
        }
    }
}

@MainActor
private final class MacOSNativeConsent: NSObject, NSWindowDelegate {
    private var pending: CheckedContinuation<Bool, Never>?
    private var panel: NSPanel?
    private var watchdog: Task<Void, Never>?

    func confirm(_ step: MacOSStep, target: MacOSStepTarget,
                 authorized: @escaping @Sendable () -> Bool) async -> Bool {
        guard pending == nil, !Task.isCancelled, authorized(), let screen = NSScreen.main else { return false }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                pending = continuation
                let card = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 390, height: 230),
                                   styleMask: [.titled, .nonactivatingPanel, .closable],
                                   backing: .buffered, defer: false)
                card.title = "Allow one macOS step?"
                card.isFloatingPanel = true
                card.becomesKeyOnlyIfNeeded = true
                card.hidesOnDeactivate = false
                card.canHide = false // a request for consent stays in sight while Softmax is hidden
                card.isReleasedWhenClosed = false
                card.delegate = self
                let confirmView = MacOSConsentCard(
                    app: target.identity.executable.lastPathComponent,
                    bundleID: target.identity.bundleID,
                    step: step.summary,
                    reason: Self.visibleReason(step.description),
                    respond: { [weak self] approved in self?.resolve(approved) }
                )
                card.contentView = NSHostingView(rootView: confirmView)
                let frame = screen.visibleFrame
                card.setFrameTopLeftPoint(NSPoint(x: max(frame.minX, frame.maxX - 410), y: frame.maxY - 20))
                panel = card
                card.orderFrontRegardless()
                watchdog = Task { [weak self] in
                    let deadline = ContinuousClock.now.advanced(by: .seconds(30))
                    while !Task.isCancelled {
                        if !authorized() || ContinuousClock.now >= deadline { self?.resolve(false); return }
                        try? await Task.sleep(for: .milliseconds(100))
                    }
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.resolve(false) }
        }
    }

    func windowWillClose(_ notification: Notification) { resolve(false) }

    private func resolve(_ approved: Bool) {
        guard let continuation = pending else { return }
        pending = nil
        watchdog?.cancel()
        watchdog = nil
        panel?.orderOut(nil)
        panel?.delegate = nil
        panel = nil
        continuation.resume(returning: approved)
    }

    private static func visibleReason(_ description: String) -> String {
        description.unicodeScalars.map { scalar in
            if CharacterSet.controlCharacters.contains(scalar) || scalar.properties.generalCategory == .format {
                return " "
            }
            return String(scalar)
        }.joined()
    }
}

private struct MacOSConsentCard: View {
    let app: String
    let bundleID: String
    let step: String
    let reason: String
    let respond: (Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(app).font(.headline)
            Text(bundleID).font(.caption)
            ScrollView {
                VStack(alignment: .leading, spacing: 6) {
                    Text(step)
                    Text("Reason from the coglet").font(.caption)
                    Text(reason)
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack {
                Spacer()
                Button("Deny") { respond(false) }
                Button("Allow Once") { respond(true) }
            }
        }.padding(14)
    }
}

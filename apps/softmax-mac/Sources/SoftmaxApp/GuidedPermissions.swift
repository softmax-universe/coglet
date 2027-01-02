import AppKit
import ApplicationServices
import AVFoundation
import Combine
import CoreGraphics
import SoftmaxCore
import SwiftUI

/// Guidance for the grants of Computer Use. The guided flow never asks for these on its own.
struct ManualPermissionGuide: Equatable {
    let id: String
    let button: String
    let explanation: String
    let privacyPane: String

    static let screenRecording = Self(id: "screen_recording", button: "Open Screen Recording Settings",
        explanation: "Screenshots need Softmax turned on under Screen Recording. macOS may ask you to relaunch.",
        privacyPane: "Privacy_ScreenCapture")
    static let accessibility = Self(id: "accessibility", button: "Open Accessibility Settings",
        explanation: "Control will need Accessibility. Input Monitoring is optional, for watching the keyboard.",
        privacyPane: "Privacy_Accessibility")
    static let fullDiskAccess = Self(id: "full_disk_access", button: "Open Full Disk Access Settings",
        explanation: "Reading Mail, Messages and other protected folders will need Full Disk Access.",
        privacyPane: "Privacy_AllFiles")
    static let automation = Self(id: "automation", button: "Open Automation Settings",
        explanation: "macOS asks the first time Softmax controls an app. Change the answers under Automation.",
        privacyPane: "Privacy_Automation")

    static func guide(for capability: ComputerUseCapability) -> Self? {
        switch capability {
        case .screen: .screenRecording
        case .control: .accessibility
        case .files: .fullDiskAccess
        case .automation: .automation
        case .shell, .clipboard: nil
        }
    }

    /// No button sends the person to grant something that nothing here uses yet. Automation is used
    /// already, by the Music and the Notes, Finder and Mail plugins.
    static func offersSettings(for capability: ComputerUseCapability) -> Bool {
        capability.isAvailable || capability == .automation
    }
}

/// User-only OS consent flow. Never enables capture or automation policy.
@MainActor final class GuidedPermissions: ObservableObject {
    @Published private(set) var step: GuidedPermission?
    private var skipped: Set<GuidedPermission> = []
    private var generation = 0
    private var active = false
    @Published private(set) var microphoneStatus: PermissionStatus = .unknown
    private var polling: Task<Void, Never>?
    private(set) var panel: NSPanel?
    /// Laid-out banner elements in banner coordinates, for native clipping tests.
    /// Deliberately not published: recording a frame must not trigger layout.
    fileprivate(set) var elementFrames: [String: CGRect] = [:]
    @Published private(set) var requesting = false
    private let openPrivacyOverride: ((String) -> Void)?
    private let microphoneOverride: (() async -> Void)?
    private weak var model: ShellModel?
    private let requestOverride: ((GuidedPermission) -> Void)?

    private let defaults: UserDefaults
    private static let skippedKey = "permissions.skipped"

    init(defaults: UserDefaults = .standard, requestOverride: ((GuidedPermission) -> Void)? = nil,
         openPrivacy: ((String) -> Void)? = nil, requestMicrophone: (() async -> Void)? = nil) {
        self.defaults = defaults
        self.requestOverride = requestOverride
        self.openPrivacyOverride = openPrivacy
        self.microphoneOverride = requestMicrophone
    }

    /// Explicit retry is independent of advance's same-step guard. Never advances
    /// the plan or changes what Skip / Not Now remember.
    func openCurrentSettings() async {
        guard active, let step, let model, !requesting else { return }
        let session = generation
        requesting = true
        defer { if generation == session { requesting = false } }
        model.refreshPermissions()
        microphoneStatus = model.permissions.microphone
        if step == .microphone, microphoneStatus == .notDetermined {
            if let microphoneOverride { await microphoneOverride() }
            else { await model.requestMicrophone() }
            guard active, generation == session, self.step == step else { return }
            microphoneStatus = model.permissions.microphone
        } else {
            openPrivacy(step, model: model)
        }
    }

    private func openPrivacy(_ permission: GuidedPermission, model: ShellModel) {
        if let openPrivacyOverride { openPrivacyOverride(permission.privacyPane) }
        else { model.openPrivacy(permission.privacyPane) }
    }

    /// Permissions the person passed over. Launch does not ask for them again; Settings still can.
    private(set) var declined: Set<GuidedPermission> {
        get { Set((defaults.array(forKey: Self.skippedKey) as? [Int] ?? []).compactMap(GuidedPermission.init)) }
        set { defaults.set(newValue.map(\.rawValue).sorted(), forKey: Self.skippedKey) }
    }
    func forgetDeclined(granted: Set<GuidedPermission>) {
        let kept = GuidedPermissionPlan.remembered(skipped: declined, granted: granted)
        if kept != declined { declined = kept }
    }

    func start(model: ShellModel, skipping skipped: Set<GuidedPermission> = []) async {
        guard !model.testing, !active else { return }
        begin(model: model, skipping: skipped)
        model.refreshPermissions()
        let session = generation
        await advance()
        guard active, generation == session, step != nil else { return }
        polling = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                guard let self, let model = self.model else { return }
                model.refreshPermissions()
                await self.advance()
                if self.step == nil { return }
            }
        }
    }

    /// Initialize the session separately from requesting OS access.
    func begin(model: ShellModel, skipping: Set<GuidedPermission> = []) {
        generation += 1
        active = true
        self.model = model
        skipped = skipping
    }

    func granted(_ model: ShellModel) -> Set<GuidedPermission> {
        var result: Set<GuidedPermission> = []
        if model.permissions.microphone == .granted { result.insert(.microphone) }
        if model.settingsConsent.accessibility == "granted" { result.insert(.accessibility) }
        if model.permissions.inputMonitoring == .granted { result.insert(.inputMonitoring) }
        if model.settingsConsent.screenRecording == "granted" { result.insert(.screenRecording) }
        return result
    }

    func advance() async {
        guard active, let model else { return }
        let session = generation
        microphoneStatus = model.permissions.microphone
        let next = GuidedPermissionPlan.next(granted: granted(model), skipped: skipped)
        guard let next else {
            stop()
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        guard next != step else { return }
        step = next
        showPanel()
        // Register each remaining pane before revealing it, not all at once:
        // concurrent native prompts can hide one another and steal focus.
        if let requestOverride { requestOverride(next); return }
        requesting = true
        defer { if generation == session { requesting = false } }
        switch next {
        case .microphone:
            if let microphoneOverride { await microphoneOverride() }
            else { await model.requestMicrophone() }
            guard active, generation == session, step == next else { return }
            microphoneStatus = model.permissions.microphone
            if model.permissions.microphone != .granted { openPrivacy(next, model: model) }
        case .accessibility, .inputMonitoring, .screenRecording:
            openPrivacy(next, model: model)
        }
    }

    func refreshOnActivation() {
        guard step != nil, let model else { return }
        model.refreshPermissions()
        let session = generation
        Task { guard active, generation == session else { return }; await advance() }
    }

    func skip() {
        guard let step else { return }
        skipped.insert(step)
        declined.insert(step)
        let session = generation
        Task { guard active, generation == session else { return }; await advance() }
    }

    /// The person closed the guide: every permission still missing counts as passed over.
    func decline() {
        if let model { declined.formUnion(Set(GuidedPermission.allCases).subtracting(granted(model))) }
        stop()
    }

    func stop() {
        active = false
        generation += 1
        polling?.cancel()
        polling = nil
        step = nil
        requesting = false
        if let panel {
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
            panel.orderOut(nil)
            panel.contentView = nil
            panel.close()
        }
        panel = nil
        elementFrames = [:]
    }

    private func showPanel() {
        guard panel == nil else { return }
        let panel = NSPanel(contentRect: .zero,
                            styleMask: [.titled, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.title = "Softmax permissions"
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isReleasedWhenClosed = false
        let hosting = SoftmaxHostingView(rootView: SoftmaxWindowRoot {
            GuidedPermissionBanner(flow: self)
                .onGeometryChange(for: CGSize.self) { $0.size } action: { [weak panel] size in
                    guard let panel, size.width > 0, size.height > 0 else { return }
                    panel.setContentSize(NSSize(width: ceil(size.width), height: ceil(size.height)))
                }
        })
        // The banner has a bounded width and its natural, uncompressed height.
        // Re-measure on both step and text-size changes, not only first display.
        hosting.sizingOptions = [.intrinsicContentSize]
        panel.contentView = hosting
        panel.setContentSize(hosting.fittingSize)
        SoftmaxWindowExclusionRegistry.shared.register(panel)
        self.panel = panel
        panel.center()
        panel.orderFrontRegardless()
    }
}

struct GuidedPermissionBanner: View {
    @ObservedObject var flow: GuidedPermissions
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.colorScheme) private var scheme
    private var muted: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.muted : SoftmaxDesignTokens.Light.muted }
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[2]) {
            if let step = flow.step {
                Text(GuidedPermissionPlan.banner(step: step, microphone: flow.microphoneStatus))
                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                    .fixedSize(horizontal: false, vertical: true)
                    .permissionElement("permissions.heading", in: flow)
                Text(step.explanation)
                    .fixedSize(horizontal: false, vertical: true)
                    .permissionElement("permissions.explanation", in: flow)
                if step.supportsDragToSettings {
                    DesignGroup(label: "Add Softmax to System Settings") {
                        HStack(alignment: .top, spacing: 8) {
                            Image(nsImage: NSWorkspace.shared.icon(forFile: Bundle.main.bundlePath))
                                .resizable().frame(width: 24, height: 24)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Drag Softmax into System Settings")
                                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
                                Text("Or click + in System Settings if Softmax isn't listed.")
                                    .softmaxFont(SoftmaxDesignTokens.fontCaption)
                                    .foregroundStyle(muted)
                            }.fixedSize(horizontal: false, vertical: true)
                        }
                        .contentShape(Rectangle())
                        .onDrag { NSItemProvider(object: Bundle.main.bundleURL as NSURL) }
                        .permissionElement("permissions.drag", in: flow)
                        Button("Reveal in Finder") {
                            NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
                        }
                        .permissionElement("permissions.reveal", in: flow)
                    }
                }
                if step.mayNeedRelaunch {
                    Text(GuidedPermissionPlan.relaunchNote)
                        .softmaxFont(SoftmaxDesignTokens.fontCaption)
                        .foregroundStyle(muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .permissionElement("permissions.relaunch", in: flow)
                }
                Button("Open System Settings") { Task { await flow.openCurrentSettings() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(flow.requesting)
                    .permissionElement("permissions.open_settings", in: flow)
                HStack(spacing: 12) {
                    Button("Skip") { flow.skip() }
                        .permissionElement("permissions.skip", in: flow)
                    Button("Not Now") { flow.decline() }
                        .permissionElement("permissions.not_now", in: flow)
                }
            }
        }
        .buttonStyle(.bordered)
        .padding(SoftmaxDesignTokens.spacing[3])
        .frame(width: 460 + 160 * (scale - 1), alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .coordinateSpace(.named("permissions.banner"))
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            flow.refreshOnActivation()
        }
    }
}

private extension View {
    func permissionElement(_ id: String, in flow: GuidedPermissions) -> some View {
        accessibilityIdentifier(id)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("permissions.banner")) } action: {
                flow.elementFrames[id] = $0
            }
    }
}

public enum PermissionStatus: String, CaseIterable, Sendable {
    case notDetermined, restricted, denied, granted, notGranted, unknown

    public static func microphone(rawValue: Int) -> Self {
        switch rawValue {
        case 0: .notDetermined
        case 1: .restricted
        case 2: .denied
        case 3: .granted
        default: .unknown
        }
    }

    public var microphoneGuidance: String? {
        switch self {
        case .denied: "Microphone access is denied. Open System Settings → Privacy & Security → Microphone, enable Softmax, then return here and refresh. Quit and reopen Softmax if needed."
        case .restricted: "Microphone access is restricted by macOS policy. Contact your device administrator; Softmax cannot request this permission again."
        case .unknown, .notGranted: "Microphone authorization is unavailable. Check System Settings → Privacy & Security → Microphone and restart Softmax."
        case .notDetermined, .granted: nil
        }
    }

    /// Human-readable badge text. Never show the raw enum case in UI.
    public var displayLabel: String {
        switch self {
        case .granted: "Granted"
        case .notGranted: "Not granted"
        case .notDetermined: "Not asked yet"
        case .denied: "Denied"
        case .restricted: "Restricted by macOS"
        case .unknown: "Unknown"
        }
    }

    // CoreGraphics does not distinguish never-requested from denied.
    public static func inputMonitoring(granted: Bool) -> Self {
        granted ? .granted : .notGranted
    }
}

public struct PermissionSnapshot: Equatable, Sendable {
    public var microphone: PermissionStatus
    public var inputMonitoring: PermissionStatus
    public init(microphone: PermissionStatus, inputMonitoring: PermissionStatus) {
        self.microphone = microphone
        self.inputMonitoring = inputMonitoring
    }
    public var canUseGlobalPushToTalk: Bool {
        microphone == .granted && inputMonitoring == .granted
    }
}

/// Register the app with macOS before revealing Input Monitoring settings.
/// The request result is deliberately ignored: denied access still needs the pane.
public enum InputMonitoringSettings {
    public static func open(status: PermissionStatus, requestAccess: () -> Void, openSettings: () -> Void) {
        if status != .granted { requestAccess() }
        openSettings()
    }
}

/// Guided "Grant All Permissions" order: lowest friction first, relaunch-prone last.
public enum GuidedPermission: Int, CaseIterable, Sendable {
    case microphone, accessibility, inputMonitoring, screenRecording

    public var title: String {
        switch self {
        case .microphone: "Microphone"
        case .accessibility: "Accessibility"
        case .inputMonitoring: "Input Monitoring"
        case .screenRecording: "Screen Recording"
        }
    }

    public var explanation: String {
        switch self {
        case .microphone: "Lets Softmax hear you while you hold the push-to-talk key."
        case .accessibility: "Lets Softmax read and act on the app you are using when you ask it to."
        case .inputMonitoring: "Lets the push-to-talk key work in any app. Typed text is not retained."
        case .screenRecording: "Optional. Lets Softmax see your screen when you turn on screen awareness."
        }
    }

    public var privacyPane: String {
        switch self {
        case .microphone: "Privacy_Microphone"
        case .accessibility: "Privacy_Accessibility"
        case .inputMonitoring: "Privacy_ListenEvent"
        case .screenRecording: "Privacy_ScreenCapture"
        }
    }

    /// macOS often only applies these toggles to a freshly launched process.
    public var mayNeedRelaunch: Bool { self == .inputMonitoring || self == .screenRecording }

    /// List-based System Settings panes accept dropping the .app bundle directly.
    public var supportsDragToSettings: Bool { self != .microphone }
}

public enum GuidedPermissionPlan {
    /// First step, in guided order, that is neither granted nor skipped.
    public static func next(granted: Set<GuidedPermission>, skipped: Set<GuidedPermission>) -> GuidedPermission? {
        GuidedPermission.allCases.first { !granted.contains($0) && !skipped.contains($0) }
    }

    /// Skips to keep: none for a permission granted since, so losing it later asks again.
    public static func remembered(skipped: Set<GuidedPermission>, granted: Set<GuidedPermission>) -> Set<GuidedPermission> {
        skipped.subtracting(granted)
    }

    public static func banner(step: GuidedPermission, microphone: PermissionStatus = .notDetermined) -> String {
        let number = step.rawValue + 1
        let total = GuidedPermission.allCases.count
        let action: String
        if step == .microphone {
            switch microphone {
            case .notDetermined: action = "Click Allow in the macOS prompt"
            case .restricted: action = "Microphone is restricted · contact your administrator or Skip"
            default: action = "Enable Softmax in Microphone settings"
            }
        } else { action = "Toggle Softmax ON in \(step.title)" }
        return "Step \(number) of \(total) · \(action)"
    }

    public static let relaunchNote =
        "Input Monitoring or Screen Recording may require relaunch."
}

public enum LoginItemStatus: String, Sendable {
    case disabled, enabled, requiresApproval, unavailable, unknown
    public init(serviceRawValue: Int) {
        self = switch serviceRawValue {
        case 0: .disabled
        case 1: .enabled
        case 2: .requiresApproval
        case 3: .unavailable
        default: .unknown
        }
    }
}

import SwiftUI
import Sparkle
import SoftmaxAppSurface

/// Owns one continuation. Re-check native state at the point of handoff so
/// barge-in and a newly queued buffer cannot slip through an idle notification.
@MainActor
final class UpdateAudioDeferral {
    var audioIsActive = { false }
    private var continuation: (() -> Void)?
    private var waiter: Task<Void, Never>?

    func postponeIfActive(_ resume: @escaping () -> Void) -> Bool {
        // Sparkle owns a single installation session. Keep its first continuation.
        if continuation != nil { return true }
        guard audioIsActive() else { return false }
        continuation = resume
        waiter = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(50)) } catch { return }
                guard let self else { return }
                if self.resumeIfIdle() { return }
            }
        }
        return true
    }

    @discardableResult
    func resumeIfIdle() -> Bool {
        guard !audioIsActive() else { return false }
        return resumeNow()
    }

    /// Always takes the handoff, then resumes once nothing has been active for `quiet`.
    func postponeUntilQuiet(for quiet: Duration, poll: Duration = .seconds(1), _ resume: @escaping () -> Void) {
        if continuation != nil { return }
        continuation = resume
        waiter = Task { [weak self] in
            // Time asleep is not quiet time: a wake must not relaunch at once.
            let clock = SuspendingClock()
            var quietSince = clock.now
            while !Task.isCancelled {
                do { try await Task.sleep(for: poll) } catch { return }
                guard let self else { return }
                if self.audioIsActive() { quietSince = clock.now }
                else if clock.now - quietSince >= quiet, self.resumeIfIdle() { return }
            }
        }
    }

    var isWaiting: Bool { continuation != nil }

    /// The person asked for it: skip the wait. The caller's later gates still apply.
    @discardableResult
    func resumeNow() -> Bool {
        guard let resume = continuation else { return false }
        reset()
        resume()
        return true
    }

    func reset() {
        waiter?.cancel()
        waiter = nil
        continuation = nil
    }
}

enum SignedUpdatePolicy {
    static func requireVerifiedFeed(_ status: SPUAppcastSigningValidationStatus) throws {
        guard status == .succeeded else {
            throw NSError(domain: "com.softmax.app.update", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "The Softmax update feed signature could not be verified."
            ])
        }
    }
}

@MainActor final class UpdateAvailability: NSObject, SPUUpdaterDelegate {
    var changed: ((Bool) -> Void)?
    let installation = UpdateAudioDeferral()
    /// Holds an automatically downloaded update until the person is not using Softmax.
    let automaticInstallation = UpdateAudioDeferral()
    var quietBeforeAutomaticInstall = Duration.seconds(60)
    /// Set from the automatic handoff until the cycle ends or the person asks for the install.
    private(set) var installsAutomatically = false
    private var verifiedUpdate = false
    private(set) var installationToken: UUID?

    func updater(_ updater: SPUUpdater, shouldProceedWithUpdate item: SUAppcastItem,
                 updateCheck: SPUUpdateCheck) throws {
        try SignedUpdatePolicy.requireVerifiedFeed(item.signingValidationStatus)
    }

    /// Audio holds every install. A turn that starts after the quiet period also
    /// holds an automatic one, including through the later relaunch and quit gates.
    func holdInstallation(audio: @escaping () -> Bool, turn: @escaping () -> Bool) {
        installation.audioIsActive = { [weak self] in
            audio() || (self?.installsAutomatically == true && turn())
        }
    }

    /// The person asked for the waiting update, so only audio may still hold it.
    @discardableResult
    func installWaitingUpdate() -> Bool {
        guard automaticInstallation.isWaiting else { return false }
        installsAutomatically = false
        return automaticInstallation.resumeNow()
    }

    // Sparkle calls this after preparing an automatic update, only for people who
    // chose automatic installs. A menu bar app rarely quits, so waiting for a quit
    // would strand the update. Take the handoff and relaunch once Softmax is quiet;
    // quitting first still installs it. The audio gates below apply as well.
    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem,
                 immediateInstallationBlock install: @escaping () -> Void) -> Bool {
        installsAutomatically = true
        automaticInstallation.postponeUntilQuiet(for: quietBeforeAutomaticInstall, install)
        return true
    }

    // Sparkle 2.10.1 calls this before it sends the installer its finish-stage
    // message. Holding the block delays the bundle replacement and the relaunch.
    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem,
                 untilInvokingBlock install: @escaping () -> Void) -> Bool {
        installation.postponeIfActive(install)
    }

    // Sparkle skips shouldProceedWithUpdate when resuming a staged update.
    // 2.10.1 checks this veto before instructing the installer to replace the app.
    func updaterShouldRelaunchApplication(_ updater: SPUUpdater) -> Bool {
        verifiedUpdate
    }

    func updater(_ updater: SPUUpdater, willInstallUpdate item: SUAppcastItem) {
        installationToken = UUID()
    }

    // Sparkle ab7d712: both SPUUpdater completion paths clear session state and
    // synchronously deliver abort/finish before returning on main. This delegate
    // and its availability observer never start a new cycle reentrantly. No old
    // finish is dispatched after a successor can enter this command. Requalify
    // that ordering on a Sparkle upgrade; these callbacks have no cycle id.
    let command = UpdateCheckCommand()
    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        verifiedUpdate = item.signingValidationStatus == .succeeded
        changed?(verifiedUpdate)
        if verifiedUpdate { command.foundUpdate() } else { command.aborted() }
    }
    func updaterDidNotFindUpdate(_ updater: SPUUpdater, error: Error) {
        verifiedUpdate = false
        changed?(false)
        command.noUpdateFound()
    }
    func updater(_ updater: SPUUpdater, didAbortWithError error: Error) {
        installation.reset()
        automaticInstallation.reset()
        installsAutomatically = false
        verifiedUpdate = false
        installationToken = nil
        changed?(false)
        command.aborted()
    }
    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: Error?) {
        installation.reset()
        automaticInstallation.reset()
        installsAutomatically = false
        verifiedUpdate = false
        installationToken = nil
        command.finishedCycle()
    }
}

/// The two Sparkle preferences Settings shows. Sparkle stores them; tests use a fake.
@MainActor protocol UpdatePreferences: AnyObject {
    var automaticallyChecksForUpdates: Bool { get set }
    var automaticallyDownloadsUpdates: Bool { get set }
}
extension SPUUpdater: UpdatePreferences {}

/// One updater shared by the menu and Settings. Development/UI-test builds never
/// start network checks; only a verified Developer ID release enables updating.
@MainActor
final class UpdateController: ObservableObject {
    private let controller: SPUStandardUpdaterController
    private let availability = UpdateAvailability()
    @Published private(set) var updateAvailable = false
    let enabled: Bool
    var installationToken: UUID? { availability.installationToken }
    private let preferences: any UpdatePreferences

    // Read through to Sparkle, so a switch never shows a value Sparkle did not keep.
    var automaticallyChecks: Bool {
        get { preferences.automaticallyChecksForUpdates }
        set {
            guard enabled else { return }
            objectWillChange.send()
            preferences.automaticallyChecksForUpdates = newValue
        }
    }
    var automaticallyInstalls: Bool {
        get { preferences.automaticallyDownloadsUpdates }
        set {
            guard canChooseAutomaticInstall else { return }
            objectWillChange.send()
            preferences.automaticallyDownloadsUpdates = newValue
        }
    }
    var canChooseAutomaticInstall: Bool { enabled && automaticallyChecks }

    /// Sparkle's own update dialog can change these too.
    func refreshPreferences() { objectWillChange.send() }

    init(preferences: (any UpdatePreferences)? = nil, enabled: Bool? = nil) {
        self.enabled = enabled
            ?? (Bundle.main.object(forInfoDictionaryKey: "SoftmaxReleaseChannel") as? String == "developer-id"
                && !ProcessInfo.processInfo.arguments.contains("--ui-testing"))
        let sparkle = SPUStandardUpdaterController(startingUpdater: false, updaterDelegate: availability, userDriverDelegate: nil)
        controller = sparkle
        self.preferences = preferences ?? sparkle.updater
        availability.changed = { [weak self] in self?.updateAvailable = $0 }
    }

    /// Read again when AppKit receives the installer's quit request.
    var installationIsHeld: Bool { availability.installation.audioIsActive() }

    func start(audioIsActive: @escaping () -> Bool, turnIsActive: @escaping () -> Bool,
               inUse: @escaping () -> Bool) {
        availability.holdInstallation(audio: audioIsActive, turn: turnIsActive)
        availability.automaticInstallation.audioIsActive = inUse
        if enabled { controller.startUpdater() }
    }

    /// A local menu press may foreground Sparkle's already-running update UI.
    /// Unlike adapter commands this does not claim completion of a fresh cycle.
    func showAvailableUpdate() {
        // Sparkle has no window for an update that is waiting for a quiet moment.
        if availability.installWaitingUpdate() { return }
        Self.presentAvailableUpdate(enabled: enabled, available: updateAvailable) {
            controller.checkForUpdates(nil)
        }
    }

    static func presentAvailableUpdate(enabled: Bool, available: Bool, present: () -> Void) {
        guard enabled, available else { return }
        present()
    }

    func checkForUpdates(context: ControlRegistry.EffectContext?) async throws {
        // Sparkle may transfer control to an OS-owned updater and terminate us.
        // Do not report adapter success without native completion/recovery proof.
        guard context == nil else { throw ControlRegistryFailure.unsupported }
        if availability.automaticInstallation.isWaiting {
            // Already downloaded, and Sparkle has no window for it.
            guard let window = NSApp.keyWindow else { return }
            let alert = NSAlert()
            alert.messageText = "An update is ready"
            alert.informativeText = "Softmax will restart to finish installing it. Otherwise it installs by itself once you stop using Softmax."
            alert.addButton(withTitle: "Install and Restart")
            alert.addButton(withTitle: "Later")
            // A sheet, not runModal: a modal loop here would stall every main-actor task.
            if await alert.beginSheetModal(for: window) == .alertFirstButtonReturn { availability.installWaitingUpdate() }
            return
        }
        try await availability.command.run(context: context, available: {
            // canCheckForUpdates alone permits existing sessions. Never attach
            // this command's completion to a pre-existing/background cycle.
            self.enabled && self.controller.updater.canCheckForUpdates && !self.controller.updater.sessionInProgress
        }, start: {
            self.controller.checkForUpdates(nil)
            return self.controller.updater.sessionInProgress
        })
    }
}

struct UpdatesView: View {
    @ObservedObject var updates: UpdateController
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    var window = "settings"
    var route = "general"
    var idPrefix = "settings.updates"
    var body: some View {
        SettingsRow(title: "Version \(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "development")",
            subtitle: updates.enabled ? nil : "Updates are disabled in development and ad-hoc builds. Install a notarized Developer ID release to enable them.") {
            CogletAsyncButton("Check for Updates…", id: "\(idPrefix).check", registry: registry, window: window, route: route,
                sensitive: true, failure: failure) { context in
                    try await updates.checkForUpdates(context: context)
                }.disabled(!updates.enabled)
        }
        SettingsRow(title: "Automatically check for updates") {
            CogletToggle("Automatically check for updates", id: "\(idPrefix).automatic_checks", registry: registry,
                window: window, route: route, showsLabel: false, isOn: $updates.automaticallyChecks, failure: failure)
                .toggleStyle(.switch).disabled(!updates.enabled)
        }
        AutomaticInstallRow(updates: updates, registry: registry, failure: failure, route: route,
            id: "\(idPrefix).automatic_installs")
    }
}

/// Installing and restarting unasked is the person's own choice: `.localOnlySetting`,
/// so the app surface refuses to turn it on for an adapter. Off is Sparkle's default.
struct AutomaticInstallRow: View {
    static let title = "Install updates automatically"
    static let subtitle = "Softmax restarts to install a new version once you stop using it."
    @ObservedObject var updates: UpdateController
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    var route = "general"
    var id = "settings.updates.automatic_installs"
    var body: some View {
        SettingsRow(title: Self.title, subtitle: Self.subtitle) {
            LocalSettingsSwitch(Self.title, isOn: $updates.automaticallyInstalls)
                .localOnlySetting(id: id, registry: registry, route: route, role: "toggle",
                    label: Self.title, verbs: ["toggle"], failure: failure)
                // Outside the registration, so the catalog reports it as disabled too.
                .disabled(!updates.canChooseAutomaticInstall)
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            updates.refreshPreferences()
        }
    }
}

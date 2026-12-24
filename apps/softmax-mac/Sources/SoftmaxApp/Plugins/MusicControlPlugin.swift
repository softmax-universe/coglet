import AppKit
import Combine
import SoftmaxAppSurface
import SoftmaxCore
import SoftmaxRuntime
import SwiftUI

/// Runs `MusicScript` in a bounded `osascript` child. macOS attributes the Apple events to
/// Softmax, so its own consent prompt and Automation settings decide.
@MainActor final class AppleScriptMusicController: ObservableObject, MusicControlling {
    typealias Execute = @MainActor (MacOSScriptCommand, Duration) async throws -> MacOSScriptResult

    /// Players macOS last refused to let Softmax control. A later answer from the player clears it.
    @Published private(set) var refused: Set<MusicPlayer> = []
    private let running: @MainActor (MusicPlayer) -> Bool
    private let execute: Execute

    init(running: @escaping @MainActor (MusicPlayer) -> Bool = { player in
        NSRunningApplication.runningApplications(withBundleIdentifier: player.bundleID).contains { !$0.isTerminated }
    }, execute: @escaping Execute = { script, limit in
        try await MacOSBoundedProcess.run(script, timeout: limit, authorized: { true })
    }) {
        self.running = running
        self.execute = execute
    }

    func isRunning(_ player: MusicPlayer) -> Bool {
        running(player)
    }

    func run(_ command: MusicCommand, on player: MusicPlayer, within limit: Duration) async -> MusicOutcome {
        let outcome = await ask(command, player, limit)
        switch outcome {
        case .notAllowed: refused.insert(player)
        case .status: refused.remove(player)
        case .noAnswer, .notStarted, .failed: break
        }
        return outcome
    }

    private func ask(_ command: MusicCommand, _ player: MusicPlayer, _ limit: Duration) async -> MusicOutcome {
        // A script would start a closed player, so look again right before it.
        guard isRunning(player) else { return .failed }
        let script = MacOSScriptCommand(executable: "/usr/bin/osascript", arguments: [""] + command.scriptArguments,
                                        input: Data(MusicScript.source(for: player).utf8), inputIndex: 0)
        do {
            let result = try await execute(script, limit)
            return MusicScript.outcome(exitStatus: result.status, output: result.output)
        } catch ExtensionSurfaceFailure.deadlineExceeded { return .noAnswer }
        catch { return .failed }
    }
}

/// Shows only after macOS has refused, where the person looks when music does not respond.
struct MusicAccessRow: View {
    @ObservedObject var music: AppleScriptMusicController
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let openAutomation: () -> Void

    var body: some View {
        if !music.refused.isEmpty {
            SettingsRow(title: Self.title(music.refused), subtitle: Self.subtitle) {
                Button("Open System Settings\u{2026}", action: openAutomation)
                    .localOnlySetting(id: "settings.plugins.music-control.automation", registry: registry,
                        route: "plugins", label: "Open Automation Settings", failure: failure)
            }
        }
    }

    static let subtitle = "Turn on the player under Softmax in System Settings, Privacy & Security, Automation. Then ask again."
    static func title(_ refused: Set<MusicPlayer>) -> String {
        let names = MusicPlayer.allCases.filter(refused.contains).map(\.name).joined(separator: " or ")
        return "macOS refused to let Softmax control \(names)"
    }
}

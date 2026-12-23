import AppKit
import SoftmaxCore
import SoftmaxRuntime

/// Runs `MusicScript` in a bounded `osascript` child. macOS attributes the Apple events to
/// Softmax, so its own consent prompt and Automation settings decide.
@MainActor final class AppleScriptMusicController: MusicControlling {
    func isRunning(_ player: MusicPlayer) -> Bool {
        NSRunningApplication.runningApplications(withBundleIdentifier: player.bundleID).contains { !$0.isTerminated }
    }

    func run(_ command: MusicCommand, on player: MusicPlayer, within limit: Duration) async -> MusicOutcome {
        // A script would start a closed player, so look again right before it.
        guard isRunning(player) else { return .failed }
        let script = MacOSScriptCommand(executable: "/usr/bin/osascript", arguments: [""] + command.scriptArguments,
                                        input: Data(MusicScript.source(for: player).utf8), inputIndex: 0)
        do {
            let result = try await MacOSBoundedProcess.run(script, timeout: limit, authorized: { true })
            return MusicScript.outcome(exitStatus: result.status, output: result.output)
        } catch ExtensionSurfaceFailure.deadlineExceeded { return .noAnswer }
        catch { return .failed }
    }
}

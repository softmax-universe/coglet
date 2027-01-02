import Combine
import Foundation
import SoftmaxAppSurface
import SoftmaxCore
import SoftmaxRuntime
import SwiftUI

/// Uses the same cancellable, output-bounded process as the other reviewed Apple scripts.
@MainActor final class AppleScriptPlugin: ObservableObject, AppleScriptControlling {
    typealias Execute = @MainActor (MacOSScriptCommand, Duration) async throws -> MacOSScriptResult
    @Published private(set) var refused: Set<String> = []
    private let execute: Execute

    init(execute: @escaping Execute = { command, timeout in
        try await MacOSBoundedProcess.run(command, timeout: timeout, authorized: { true })
    }) { self.execute = execute }

    func run(_ operation: AppleScriptOperation, arguments: [String]) async -> AppleScriptAnswer {
        guard !Task.isCancelled else { return .failed }
        let command = MacOSScriptCommand(executable: "/usr/bin/osascript", arguments: [""] + arguments,
                                        input: Data(operation.source.utf8), inputIndex: 0)
        do {
            // The router waits 30 seconds; never occupy that whole window with a consent prompt.
            let result = try await execute(command, .seconds(12))
            let answer = AppleScriptTools.answer(operation, status: result.status, output: result.output, truncated: result.truncated)
            switch answer {
            case .notAllowed: refused.insert(operation.target)
            case .text, .count, .created: refused.remove(operation.target)
            case .failed, .noAnswer: break
            }
            return answer
        } catch ExtensionSurfaceFailure.deadlineExceeded { return .noAnswer }
        catch { return .failed }
    }
}

/// `applescript.run`: the model's own AppleScript or JXA, only while the Computer Use automation switch is on.
/// The AppleScript plugin's switch never allows it.
extension AppleScriptPlugin: ComputerExecuting {
    func execute(_ call: ComputerCall) async -> ComputerReply {
        guard case .script(let javaScript, let source, let arguments, let timeout) = call else {
            return .error("Unsupported", "Not a script call.")
        }
        // The script goes over standard input, so it is never written to a file.
        let command = ["/usr/bin/osascript", "-l", javaScript ? "JavaScript" : "AppleScript", "-"] + arguments
        return await offMain { stop in
            guard let done = ChildProcess.run(command, environment: ChildProcess.environment([:]),
                directory: NSHomeDirectory(), input: Data(source.utf8), timeoutMilliseconds: timeout, stop: stop) else {
                return .error("NotStarted", "osascript could not be started.")
            }
            if done.stopped { return .error("Cancelled", "The script was stopped. Some of it may have run.") }
            if done.timedOut { return .error("NoAnswer", "No answer in time. macOS may be asking for permission. Some of it may have run; do not retry automatically.") }
            let errors = ToolText.fit(String(decoding: done.stderr.data, as: UTF8.self), 8_000, keepEnd: true)
            if done.exit != 0, errors.text.contains("(-1743)") {
                return .error("NotAllowed", "macOS refused Automation for that app. Enable it under Softmax in System Settings, Privacy & Security, Automation.")
            }
            let output = ToolText.fit(String(decoding: done.stdout.data, as: UTF8.self), 40_000)
            return ComputerReply(["untrusted_output": output.text, "errors": errors.text, "exit_code": done.exit,
                                  "truncated": output.cut || errors.cut || done.stdout.dropped || done.stderr.dropped])
        }
    }
}

struct AppleScriptAccessRow: View {
    @ObservedObject var scripts: AppleScriptPlugin
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let openAutomation: () -> Void

    var body: some View {
        if !scripts.refused.isEmpty {
            SettingsRow(title: "macOS refused Automation for " + scripts.refused.sorted().joined(separator: ", "),
                        subtitle: "Enable the app under Softmax in System Settings, Privacy & Security, Automation. Then ask again.") {
                Button("Open System Settings…", action: openAutomation)
                    .localOnlySetting(id: "settings.plugins.applescript.automation", registry: registry,
                                      route: "plugins", label: "Open Automation Settings", failure: failure)
            }
        }
    }
}

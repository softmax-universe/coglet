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

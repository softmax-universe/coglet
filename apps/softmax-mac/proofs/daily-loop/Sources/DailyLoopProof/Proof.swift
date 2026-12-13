import Foundation
import Darwin
import SoftmaxRuntime
import CogletTypes
import CogletSurface

// No microphone, playback, screen capture, overlay, or browser implementation.
final class UnavailableOwner: ExtensionSurfaceHandler, Sendable {
    let namespacePrefix: String
    let readOperations: Set<String> = []
    let actionOperations: Set<String> = []
    let eventOperations: Set<String> = []
    let exclusiveResource: String? = nil
    init(_ prefix: String) { namespacePrefix = prefix }
    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] { [:] }
    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        throw ExtensionSurfaceFailure.unavailable
    }
    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {}
    func acquireResource(owner: String) async throws {}
    func releaseResource(owner: String) async {}
}
func text(_ value: CBORValue?) -> String? {
    if case .text(let value)? = value { return value }; return nil
}
func resultMatches(_ arguments: CBORValue, expected: String?) -> Bool {
    let value = arguments["value"]
    guard text(arguments["status"]) == "succeeded",
          text(value?["status"]) == "succeeded",
          let summary = text(value?["summary"]) else { return false }
    return expected.map { summary.contains($0) } ?? true
}
func identifier() -> String { UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased() }
func receipt(_ phase: String, _ passed: Bool) {
    // Fixed vocabulary only: no provider replies, private memory, or credentials.
    print("{\"phase\":\"\(phase)\",\"passed\":\(passed)}")
}

@main struct DailyLoopProof {
    @MainActor static func main() async {
        setbuf(stdout, nil)
        let args = CommandLine.arguments
        guard args.count == 3, ["--acknowledge-live-write", "--check-peer-clock"].contains(args[2]),
              args[1].hasPrefix("/"),
              args[1].contains("/Library/Caches/hermes-coglet-fixtures/"),
              URL(fileURLWithPath: args[1]).standardizedFileURL.path == args[1],
              URL(fileURLWithPath: args[1]).resolvingSymlinksInPath().path == args[1],
              FileManager.default.fileExists(atPath: args[1] + "/runtime.json") else {
            receipt("preflight", false); exit(2)
        }
        let host = RuntimeHost(directory: URL(fileURLWithPath: args[1], isDirectory: true))
        // Runtime helpers own separate process groups. Use RuntimeHost's native
        // custody fence/reaper rather than assuming killpg reaches descendants.
        let signals = [SIGINT, SIGTERM].map { number in
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
            source.setEventHandler {
                MainActor.assumeIsolated {
                    host.beginTermination()
                    host.finishTermination()
                    exit(128 + number)
                }
            }
            source.resume()
            return source
        }
        defer { signals.forEach { $0.cancel() } }
        let environment = ProcessInfo.processInfo.environment
        if let command = environment["COGLET_PROOF_PEER_CLOCK_COMMAND"],
           let peer = environment["COGLET_PROOF_PEER"],
           let target = environment["COGLET_PROOF_RECEIVER"] {
            do {
                let sampler = try PeerClockSampler(executable: URL(fileURLWithPath: command), peer: peer, target: target)
                if args[2] == "--check-peer-clock" {
                    try sampler.preflight()
                    receipt("preflight", true); exit(0)
                }
                await host.configurePeerClockSamplerForTesting { try sampler.sample() }
            } catch {
                receipt("preflight", false); exit(2)
            }
        } else if ["COGLET_PROOF_PEER_CLOCK_COMMAND", "COGLET_PROOF_PEER", "COGLET_PROOF_RECEIVER"].contains(where: { environment[$0] != nil }) {
            receipt("preflight", false); exit(2)
        }
        guard args[2] != "--check-peer-clock" else { receipt("preflight", false); exit(2) }
        host.installScreenSurface(UnavailableOwner("screen."))
        host.installOverlaySurface(UnavailableOwner("overlay."))
        var session: String?
        var outstanding: String?
        var results: [String: RuntimeAction] = [:]
        var unexpected = false
        var provider = identifier()
        host.onAction = { action in
            switch action.capability {
            case "speech.session_open":
                session = text(action.arguments["session"]); host.complete(action)
            case "speech.work_result":
                if action.speechProviderGeneration == provider,
                   let call = text(action.arguments["call"]), call == outstanding, results[call] == nil {
                    results[call] = action; host.complete(action)
                } else {
                    unexpected = true; host.complete(action, error: "not_found")
                }
            case "speech.session_close": host.complete(action)
            default: unexpected = true; host.complete(action, error: "unavailable")
            }
        }
        func wait(_ seconds: Double, _ done: () -> Bool) async -> Bool {
            let deadline = ProcessInfo.processInfo.systemUptime + seconds
            while ProcessInfo.processInfo.systemUptime < deadline {
                await host.poll()
                if done() { return true }
                if host.state != .running { return false }
                try? await Task.sleep(nanoseconds: 40_000_000)
            }
            return false
        }
        func round(_ name: String, _ arguments: CBORValue, _ expected: String?, _ phase: String) async -> Bool {
            session = nil
            let generation = host.generation
            let started = await host.submitSpeechObservation(kind: "speech.start", payload: .record([
                ("utterance", .text(identifier())), ("position_ms", .unsigned(0))
            ]), providerGeneration: provider, generation: generation)
            guard started, await wait(8, { session != nil }), let current = session else {
                receipt(phase, false); return false
            }
            await host.poll()
            let call = identifier(); outstanding = call
            let submitted = await host.submitSpeechObservation(kind: "speech.tool_call", payload: .record([
                ("session", .text(current)), ("call", .text(call)), ("name", .text(name)), ("arguments", arguments)
            ]), providerGeneration: provider, generation: generation)
            guard submitted, await wait(35, { results[call] != nil }), let action = results[call] else {
                // Outcome is unknown: never retry or replay this assignment.
                receipt(phase, false); return false
            }
            await host.poll(); outstanding = nil
            let passed = resultMatches(action.arguments, expected: expected)
            receipt(phase, passed); return passed
        }
        await host.start()
        let started = host.state == .running
        receipt("start", started)
        var passed = false
        if started {
            let marker = "steelthread-proof-" + identifier()
            let remembered = await round("remember", .record([("note", .text("Synthetic acceptance note: " + marker))]), nil, "remember")
            let recalled = remembered ? await round("recall", .record([("query", .text(marker))]), marker, "recall") : false
            let asked = recalled ? await round("ask", .record([("question", .text("Reply exactly SILENT_PROOF_OK. Synthetic connectivity check; do not access private memory."))]), "SILENT_PROOF_OK", "ask") : false
            if asked, let oldPID = await host.helperPIDForTesting() {
                let oldGeneration = host.generation
                let killed = await host.killHelperForTesting()
                let faulted = await wait(5, { host.state == .error })
                let contained = killed == oldPID && faulted && host.generation != oldGeneration
                receipt("crash_contained", contained)
                if contained {
                    await host.restart(); provider = identifier(); session = nil
                    let newPID = await host.helperPIDForTesting()
                    let restarted = host.state == .running && newPID != nil && newPID != oldPID
                    receipt("explicit_restart", restarted)
                    if restarted {
                        passed = await round("recall", .record([("query", .text(marker))]), marker, "durable_recall")
                    }
                }
            }
        }
        await host.stop(); host.onAction = nil
        passed = passed && !unexpected && host.state == .stopped
        receipt("silent_daily_loop", passed)
        exit(passed ? 0 : 3)
    }
}

import Foundation
import Darwin
import SoftmaxCore

/// Owns only the bundled loopback hub. Invitations and child output are never logged.
@MainActor final class CogentHubSupervisor {
    private let executable: URL
    let root: URL
    private let signInSession: SoftmaxSignInSession?
    private var tokenServer: CogoraTokenServer?
    private var child: Process?
    /// Write end of the child's stdin pipe. When this app dies (even via SIGKILL)
    /// the kernel closes it and the hub's `--watch-stdin` watcher shuts it down.
    private var lifeline: FileHandle?
    private var reader: Task<Void, Never>?
    private var retry: Task<Void, Never>?
    private var generation: UInt64 = 0
    private var failures = 0
    /// Starts in a row that ended without a pairing. One or two can be an ordinary start or restart.
    private var failedStarts = 0
    /// Why the Console asks for attention: a fixed text, never an error, a path or child output.
    var startFailure: String? {
        failedStarts >= 3 ? "The bundled hub keeps failing to start. Softmax is still retrying." : nil
    }
    private var transitioning = false
    private var device: String?
    private var face: String?
    var paired: ((HubPairing?) -> Void)?
    /// Whether another face has the person, as the hub's face arbitration says.
    var faceElsewhere: ((Bool) -> Void)?
    /// Cogora says that the person's appearance changed.
    var appearanceChanged: (() -> Void)?
    /// Whether the hub has a stream to Cogora that reports appearance changes.
    var cogoraConnected: ((Bool) -> Void)?
    private var awaitingPairing = false

    init(executable: URL, root: URL, signInSession: SoftmaxSignInSession? = nil) {
        self.executable = executable
        self.root = root
        self.signInSession = signInSession
    }

    /// The running hub's process.
    var pid: Int32? { child.flatMap { $0.isRunning ? $0.processIdentifier : nil } }

    func start(device: String, face: String) {
        guard HubPairing.isHex(device), face.hasPrefix("coglet:"), HubPairing.isHex(String(face.dropFirst(7))) else { return }
        guard !transitioning else { return }
        guard self.device != device || self.face != face || (child == nil && retry == nil) else { return }
        transitioning = true
        defer { transitioning = false }
        stop()
        self.device = device; self.face = face
        launch()
    }

    private func launch() {
        guard let device, let face else { return }
        generation &+= 1
        let current = generation
        do {
            let fm = FileManager.default
            let authSocketPath = root.appendingPathComponent("auth.sock").path
            guard root.appendingPathComponent("domains.sock").path.utf8.count < 104,
                  authSocketPath.utf8.count < 104 else { throw HubError.unavailable }
            try fm.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            var info = stat()
            guard lstat(root.path, &info) == 0, info.st_uid == geteuid(),
                  info.st_mode & S_IFMT == S_IFDIR, info.st_mode & 0o777 == 0o700 else { throw HubError.unavailable }
            let activeTokenSocket: String?
            if let session = signInSession {
                if tokenServer == nil {
                    let server = CogoraTokenServer(socketPath: authSocketPath) { rejected in
                        await MainActor.run {
                            if let rejected { session.reject(rejected) }
                        }
                        if await MainActor.run(body: { session.signedIn }),
                           let token = try? await session.token(), !token.isEmpty {
                            return .bearer(token)
                        }
                        return nil
                    }
                    try server.start()
                    tokenServer = server
                }
                activeTokenSocket = authSocketPath
            } else {
                activeTokenSocket = nil
            }
            let config = Self.hubConfiguration(device: device, face: face,
                environment: Self.childEnvironment(ProcessInfo.processInfo.environment, home: fm.homeDirectoryForCurrentUser),
                home: fm.homeDirectoryForCurrentUser, language: VoiceLanguage.preferred()?.tag,
                sharesConversation: UserDefaults.standard.bool(forKey: Self.shareConversation),
                tokenSocket: activeTokenSocket)
            let url = root.appendingPathComponent("config.json")
            try JSONSerialization.data(withJSONObject: config).write(to: url, options: [.atomic])
            guard chmod(url.path, 0o600) == 0 else { throw HubError.unavailable }
            let process = Process(), output = Pipe()
            // A failed launch can cache missing-file resource values on the URL on
            // Darwin. Retry the path afresh: the helper may have appeared since then.
            process.executableURL = URL(fileURLWithPath: executable.path)
            process.arguments = ["serve", root.path, url.path, "--watch-stdin"]
            let stdinPipe = Pipe()
            process.environment = Self.childEnvironment(ProcessInfo.processInfo.environment, home: fm.homeDirectoryForCurrentUser)
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            process.standardInput = stdinPipe
            // No offline credential in argv, files, or diagnostics. The bundled hub
            // resolves the configured broker scope in its inherited host environment.
            process.terminationHandler = { [weak self] _ in
                Task { @MainActor in self?.exited(current) }
            }
            try process.run()
            try? stdinPipe.fileHandleForReading.close()
            lifeline = stdinPipe.fileHandleForWriting
            child = process
            let lines = Self.lines(output.fileHandleForReading)
            awaitingPairing = true
            reader = Task { [weak self] in
                for await data in lines {
                    guard let self, self.generation == current, !Task.isCancelled else { return }
                    // Face and Cogora reports share the pipe and may come before the pairing.
                    if let elsewhere = Self.faceReport(data) { self.faceElsewhere?(elsewhere); continue }
                    if self.cogoraReport(data) { continue }
                    guard self.awaitingPairing else { continue }
                    guard let pairing = try? Self.bootstrap(data, device: device) else {
                        self.child?.terminate(); return
                    }
                    self.retry?.cancel(); self.retry = nil
                    self.awaitingPairing = false; self.failures = 0; self.failedStarts = 0; self.paired?(pairing)
                }
                guard let self, self.generation == current, !Task.isCancelled else { return }
                self.child?.terminate()
            }
            retry = Task { [weak self] in
                try? await Task.sleep(for: .seconds(15))
                guard !Task.isCancelled, let self, self.generation == current, self.awaitingPairing else { return }
                self.child?.terminate()
            }
        } catch {
            // No process was started, so no exit will tell the app.
            failedStarts += 1; schedule(current); paired?(nil)
        }
    }

    /// Finder inherits launchd's system-only PATH; retain caller fixture precedence.
    static func childEnvironment(_ inherited: [String: String], home: URL) -> [String: String] {
        var environment = inherited
        let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        var paths = (inherited["PATH"] ?? system.joined(separator: ":")).split(separator: ":", omittingEmptySubsequences: true).map(String.init)
        if paths.isEmpty { paths = system }
        let tools = [home.appendingPathComponent(".local/bin").path, "/opt/homebrew/bin", "/usr/local/bin"].filter { !paths.contains($0) }
        let insertion = paths.firstIndex(where: { system.contains($0) }) ?? paths.endIndex
        paths.insert(contentsOf: tools, at: insertion)
        environment["PATH"] = paths.joined(separator: ":")
        // LaunchServices/Finder launches may omit HOME; the broker resolves ~/.config/token-broker from it.
        environment["HOME"] = inherited["HOME"] ?? home.path
        return environment
    }

    static func bootstrap(_ data: Data, device: String) throws -> HubPairing {
        guard data.count <= 16384,
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let hub = object["hub"] as? String, HubPairing.isHex(hub),
              let addresses = object["direct_addresses"] as? [String], !addresses.isEmpty,
              addresses.allSatisfy({ address in
                  guard address.hasPrefix("127.0.0.1:"), let port = UInt16(address.dropFirst(10)) else { return false }
                  return port > 0
              }),
              let invites = object["invites"] as? [String: String]
        else { throw HubError.unavailable }
        // The hub omits invitations for devices already enrolled in its database.
        let invite = invites[device]
        guard invite.map(HubPairing.isHex) ?? true else { throw HubError.unavailable }
        var envelope: [String: Any] = ["name": "This Mac", "hub": hub, "addresses": addresses, "device": device]
        if let invite { envelope["invite"] = invite }
        return try HubPairing.parse(String(decoding: JSONSerialization.data(withJSONObject: envelope), as: UTF8.self))
    }
    /// The child's output, line by line until it closes or a line is too long. It reads on a
    /// thread of its own, because it waits for as long as the hub runs.
    nonisolated static func lines(_ handle: FileHandle) -> AsyncStream<Data> {
        AsyncStream { continuation in
            Thread.detachNewThread {
                var line = Data()
                while line.count <= 16384, let byte = try? handle.read(upToCount: 1), !byte.isEmpty {
                    if byte[0] == 10 { continuation.yield(line); line = Data() } else { line.append(byte) }
                }
                continuation.finish()
            }
        }
    }
    static func faceReport(_ data: Data) -> Bool? {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: String] else { return nil }
        switch object["face"] {
        case "quiet": return true
        case "local": return false
        default: return nil
        }
    }
    private func exited(_ current: UInt64) {
        guard generation == current else { return }
        if awaitingPairing { failedStarts += 1; awaitingPairing = false }
        reader?.cancel(); reader = nil; child = nil
        try? lifeline?.close(); lifeline = nil
        schedule(current); faceElsewhere?(false); cogoraConnected?(false); paired?(nil)
    }
    /// Passes on a report about Cogora; false when the line is something else.
    private func cogoraReport(_ data: Data) -> Bool {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: String] else { return false }
        if object["appearance"] == "changed" { appearanceChanged?(); return true }
        switch object["cogora"] {
        case "connected": cogoraConnected?(true)
        case "disconnected": cogoraConnected?(false)
        default: return false
        }
        return true
    }
    private func schedule(_ current: UInt64) {
        retry?.cancel()
        let delay = min(30.0, pow(2.0, Double(min(failures, 5))))
        failures = min(failures + 1, 6)
        retry = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(delay)) } catch { return }
            guard let self, self.generation == current, !Task.isCancelled else { return }
            self.launch()
        }
    }
    /// Starts the hub again, so that it reads a changed setting.
    func restart() {
        guard let device, let face else { return }
        stop()
        // The old hub can still hold its lock for a moment; the person's choice must not wait for earlier failures.
        failures = 0
        start(device: device, face: face)
    }
    func stop() {
        let wasTransitioning = transitioning
        transitioning = true
        defer { transitioning = wasTransitioning }
        generation &+= 1
        retry?.cancel(); retry = nil; reader?.cancel(); reader = nil
        child?.terminationHandler = nil
        if child?.isRunning == true { child?.terminate() }
        try? lifeline?.close(); lifeline = nil
        tokenServer?.stop(); tokenServer = nil
        child = nil; device = nil; face = nil; failedStarts = 0; awaitingPairing = false
        faceElsewhere?(false); cogoraConnected?(false); paired?(nil)
    }

    /// Whether what is said here also goes to the person's cogent on Cogora, and what they said
    /// to it elsewhere comes here (ADR-0072). Off until they choose it.
    static let shareConversation = "cogent.shareConversation"

    /// Hub configuration. Realtime transcription is provisioned only when the host-only
    /// `token-broker` and a safe `python3` exist; provider keys never enter this file.
    static func hubConfiguration(device: String, face: String, environment: [String: String], home: URL,
                                 language: String? = nil, sharesConversation: Bool = false,
                                 tokenSocket: String? = nil,
                                 isExecutable: (String) -> Bool = FileManager.default.isExecutableFile(atPath:),
                                 pathExists: (String) -> Bool = FileManager.default.fileExists(atPath:)) -> [String: Any] {
        var brokerCandidates: [String] = []
        if let override = environment["TOKEN_BROKER_BIN"], !override.isEmpty { brokerCandidates.append(override) }
        brokerCandidates += [home.appendingPathComponent(".local/bin/token-broker").path,
                             "/opt/homebrew/bin/token-broker", "/usr/local/bin/token-broker"]
        var pythonCandidates = ["/opt/homebrew/bin/python3", "/usr/local/bin/python3",
                                "/Library/Developer/CommandLineTools/usr/bin/python3",
                                "/Applications/Xcode.app/Contents/Developer/usr/bin/python3"]
        // /usr/bin/python3 is a shim that opens the interactive Command Line Tools installer
        // when no developer tools are present; never probe it in that case.
        if pathExists("/Library/Developer/CommandLineTools") || pathExists("/Applications/Xcode.app") {
            pythonCandidates.append("/usr/bin/python3")
        }
        // The language to transcribe and reply in; without one both are guessed.
        let spoken: [String: Any] = language.map { ["language": $0] } ?? [:]
        var presence: [String: Any] = ["paired_device": device, "face_coglet": face,
            "openai_scope": "user/openai-bb-phone", "model": "gpt-5.4"]
        var cogoraConfig: [String: Any] = [:]
        if let tokenSocket, !tokenSocket.isEmpty { cogoraConfig["token_socket"] = tokenSocket }
        if let tool = cloudflared(home: home, isExecutable: isExecutable) { cogoraConfig["cloudflared"] = tool }
        if !cogoraConfig.isEmpty {
            presence["web_presence"] = cogoraConfig
            if sharesConversation { presence["cogent"] = cogoraConfig }
        }
        var config: [String: Any] = ["bind_loopback": true,
            "app_presence": presence.merging(spoken) { current, _ in current }]
        guard let broker = brokerCandidates.first(where: isExecutable),
              let python = pythonCandidates.first(where: isExecutable) else {
            config["peers"] = [["device": device, "grants": [] as [Any]]]
            return config
        }
        config["peers"] = [["device": device, "grants": [
            ["method": "hub.realtime_token", "target": NSNull(), "expires": 4_102_444_800, "generation": 1]]]]
        config["realtime"] = [
            "broker": ["executable": broker, "python_executable": python, "timeout_secs": 5,
                       "secrets": ["openai": "openai_bb_phone", "gemini": "gemini_live"]],
            "routes": ([
                ["route": "openai_realtime", "intent": "transcription",
                 "endpoint": "https://api.openai.com/v1/realtime/client_secrets",
                 "model": "gpt-4o-transcribe", "secret_name": "openai", "ttl_secs": 300, "timeout_secs": 5],
                ["route": "gemini_live", "intent": "transcription",
                 "endpoint": "https://generativelanguage.googleapis.com/v1beta/auth_tokens",
                 "model": "gemini-transcribe-live-1", "secret_name": "gemini", "ttl_secs": 300, "timeout_secs": 5]] as [[String: Any]])
                .map { $0.merging(spoken) { current, _ in current } }]
        return config
    }

    /// The tool that keeps the person's sign-in to Cogora, in the same places as in the Console,
    /// which signs in with it.
    static func cloudflared(home: URL,
                            isExecutable: (String) -> Bool = FileManager.default.isExecutableFile(atPath:)) -> String? {
        ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared",
         home.appendingPathComponent(".local/bin/cloudflared").path].first(where: isExecutable)
    }
}

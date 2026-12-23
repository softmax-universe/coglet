import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Direct child processes retain the app's responsible-process chain. Adapters must
/// watch stdin for EOF (without consuming commands) and exit when the parent dies.
@MainActor public final class AdapterHostSupervisor {
    public struct Adapter: Identifiable {
        public let manifest: ExternalAdapterManifest
        public var id: String { manifest.id }
        public let enabled: Bool
        public let running: Bool
        public let failed: Bool
    }
    public private(set) var adapters: [Adapter] = []
    public private(set) var discoveryFailed = false
    public var onChange: (() -> Void)?
    private let root: URL
    private let defaults: UserDefaults
    private let verify: (URL, String) throws -> Void
    private var children: [String: Process] = [:]
    private var lifelines: [String: FileHandle] = [:]
    private var retries: [String: Task<Void, Never>] = [:]
    private var failures: [String: Int] = [:]
    private var generations: [String: UUID] = [:]
    private var manifests: [String: ExternalAdapterManifest] = [:]
    private var failed: Set<String> = []
    private var stopped = true

    public convenience init(root: URL = ExternalAdapterVerification.defaultRoot, defaults: UserDefaults = .standard) {
        self.init(root: root, defaults: defaults, verify: ExternalAdapterVerification.verifySignature)
    }

    /// Internal injection only: production always uses Apple's static-code verifier.
    init(root: URL, defaults: UserDefaults, verify: @escaping (URL, String) throws -> Void) {
        self.root = root; self.defaults = defaults; self.verify = verify
    }

    public func refresh() {
        stopAll()
        stopped = false
        manifests = [:]; failed = []; discoveryFailed = false
        do {
            // An absent installation root is an empty catalog; never create or chmod it.
            var info = stat()
            if lstat(root.path, &info) != 0 && errno == ENOENT { publish(); return }
            try ExternalAdapterVerification.checkPrivate(root, directory: true)
            let entries = try FileManager.default.contentsOfDirectory(atPath: root.path).sorted()
            for id in entries {
                do {
                    let (manifest, executable) = try ExternalAdapterVerification.load(root: root, id: id)
                    try verify(executable, manifest.signingIdentifier)
                    manifests[id] = manifest
                } catch { discoveryFailed = true }
            }
        } catch { discoveryFailed = true }
        for manifest in manifests.values {
            // `launch` reaps for enabled adapters; a disabled one must not linger either.
            if isEnabled(manifest) { launch(manifest.id) } else { reapStale(manifest) }
        }
        publish()
    }

    private func reapStale(_ manifest: ExternalAdapterManifest) {
        #if canImport(Darwin)
        StaleAdapterReaper.reap(directory: root.appendingPathComponent(manifest.id),
            executableName: (manifest.executable as NSString).lastPathComponent)
        #endif
    }

    private func isEnabled(_ manifest: ExternalAdapterManifest) -> Bool {
        let key = "externalAdapter.enabled.\(manifest.id)"
        return defaults.object(forKey: key) == nil ? manifest.enabledByDefault : defaults.bool(forKey: key)
    }

    public func setEnabled(_ enabled: Bool, id: String) {
        guard let manifest = manifests[id] else { return }
        defaults.set(enabled, forKey: "externalAdapter.enabled.\(id)")
        stop(id)
        if enabled && !stopped { launch(manifest.id) }
        publish()
    }

    public static func childEnvironment(_ inherited: [String: String], additions: [String: String], home: URL) -> [String: String] {
        var environment = inherited.merging(additions) { _, new in new }
        // Filter AFTER merging so manifest-supplied loader/interpreter injection is
        // refused too. Credentials are not printed in status or failure messages.
        environment = environment.filter { key, _ in
            !key.uppercased().hasPrefix("DYLD_") && !key.uppercased().hasPrefix("PYTHON")
        }
        let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        var paths = (environment["PATH"] ?? system.joined(separator: ":")).split(separator: ":").map(String.init)
        if paths.isEmpty { paths = system }
        let tools = [home.appendingPathComponent(".local/bin").path, "/opt/homebrew/bin", "/usr/local/bin"].filter { !paths.contains($0) }
        paths.insert(contentsOf: tools, at: paths.firstIndex(where: system.contains) ?? paths.endIndex)
        environment["PATH"] = paths.joined(separator: ":")
        return environment
    }

    private func launch(_ id: String) {
        guard !stopped, let previous = manifests[id], isEnabled(previous), children[id] == nil else { return }
        let generation = UUID()
        generations[id] = generation
        do {
            // Re-read and re-verify on every restart, including staged-update exit 75.
            let (manifest, executable) = try ExternalAdapterVerification.load(root: root, id: id)
            guard manifest.signingIdentifier == previous.signingIdentifier else { throw ExternalAdapterError.invalidSignature }
            try verify(executable, manifest.signingIdentifier)
            let child = Process(), pipe = Pipe()
            child.executableURL = executable
            child.arguments = manifest.arguments
            child.currentDirectoryURL = root.appendingPathComponent(id)
            child.environment = Self.childEnvironment(ProcessInfo.processInfo.environment, additions: manifest.environment,
                home: FileManager.default.homeDirectoryForCurrentUser)
            // A process spawned elsewhere in the app must not inherit the write end:
            // any surviving copy would stop EOF from reaching this adapter.
            _ = fcntl(pipe.fileHandleForWriting.fileDescriptor, F_SETFD, FD_CLOEXEC)
            child.standardInput = pipe
            reapStale(manifest)
            child.standardOutput = FileHandle.nullDevice
            child.standardError = FileHandle.nullDevice
            child.terminationHandler = { [weak self] process in
                let status = process.terminationStatus
                Task { @MainActor in self?.exited(id, generation: generation, status: status) }
            }
            do { try child.run() }
            catch {
                try? pipe.fileHandleForReading.close(); try? pipe.fileHandleForWriting.close()
                throw error
            }
            try? pipe.fileHandleForReading.close()
            lifelines[id] = pipe.fileHandleForWriting
            children[id] = child
            failed.remove(id)
        } catch {
            failed.insert(id)
            schedule(id, generation: generation, temporary: false)
        }
        publish()
    }

    private func exited(_ id: String, generation: UUID, status: Int32) {
        guard generations[id] == generation, !stopped else { return }
        children.removeValue(forKey: id)
        try? lifelines.removeValue(forKey: id)?.close()
        failed.insert(id)
        schedule(id, generation: generation, temporary: status == 75)
        publish()
    }

    private func schedule(_ id: String, generation: UUID, temporary: Bool) {
        retries[id]?.cancel()
        let count = failures[id, default: 0]
        let delay = temporary ? 0 : min(30.0, pow(2.0, Double(min(count, 5))))
        failures[id] = temporary ? 0 : min(count + 1, 6)
        retries[id] = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(delay)) } catch { return }
            guard let self, !Task.isCancelled, self.generations[id] == generation else { return }
            self.retries.removeValue(forKey: id)
            self.launch(id)
        }
    }

    private func stop(_ id: String) {
        generations.removeValue(forKey: id)
        retries.removeValue(forKey: id)?.cancel()
        guard let child = children.removeValue(forKey: id) else { return }
        child.terminationHandler = nil
        if child.isRunning { child.terminate() }
        try? lifelines.removeValue(forKey: id)?.close()
        let deadline = Date().addingTimeInterval(1)
        while child.isRunning && Date() < deadline { Thread.sleep(forTimeInterval: 0.01) }
        if child.isRunning { _ = kill(child.processIdentifier, SIGKILL) }
        // Bounded even if the OS cannot reap immediately; never wait on MainActor callbacks.
        let killDeadline = Date().addingTimeInterval(0.5)
        while child.isRunning && Date() < killDeadline { Thread.sleep(forTimeInterval: 0.01) }
    }

    /// Synchronous termination hook, including installer relaunch. Invalidate all
    /// restart generations before closing pipes or sending any termination signal.
    public func stopAll() {
        stopped = true
        for retry in retries.values { retry.cancel() }
        retries.removeAll(); generations.removeAll()
        for id in Array(children.keys) { stop(id) }
        failures.removeAll()
        publish()
    }

    private func publish() {
        adapters = manifests.values.sorted { $0.id < $1.id }.map {
            Adapter(manifest: $0, enabled: isEnabled($0), running: children[$0.id]?.isRunning == true, failed: failed.contains($0.id))
        }
        onChange?()
    }
}

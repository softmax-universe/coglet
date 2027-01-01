import Darwin
import Foundation

/// Reads `ConsoleCohort` while the Console is on screen. It only reads: from the hub over
/// its private socket, the list of running programs, and Cogora with the sign-in that
/// `cloudflared` keeps. That token stays in this process's memory.
@MainActor
final class ConsoleCohortReader {
    nonisolated static let handlerName = "softmaxCohort"
    nonisolated static let cogora = "https://cogora.nexus.softmax.com"

    private(set) var cohort = ConsoleCohort() {
        didSet { if cohort != oldValue { changed?() } }
    }
    var changed: (() -> Void)?
    private var local: Task<Void, Never>?
    private var cloud: Task<Void, Never>?
    /// The running `cloudflared access login`, if a sign-in is under way.
    private var login: Process?
    /// The running native OAuth sign-in task, if one is under way.
    private var nativeLogin: Task<Void, Never>?
    /// Counts the sign-ins, to tell the end of an old one from the end of the running one.
    private var attempt = 0
    /// A sign-in ended, and no read has said since whether there is one now.
    private var loginToCheck = false
    /// Cached `cloudflared` token only; native OAuth tokens stay cached inside `SoftmaxSignInSession`.
    private var token: String?
    private var isWatched: @MainActor () -> Bool = { false }
    private let toolPath: String?
    private let signInSession: SoftmaxSignInSession?
    private let askHub: @Sendable (URL) -> ConsoleCohort.Hub?
    private let signInIsMissing: @Sendable () async -> Bool
    private let listCoglets: @Sendable (CogoraCredential) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool)

    /// Tests pass a stand-in for `cloudflared` and answer for Cogora and the hub.
    init(toolPath: String? = nil,
         signInSession: SoftmaxSignInSession? = nil,
         signInIsMissing: (@Sendable () async -> Bool)? = nil,
         listCoglets: (@Sendable (String) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool))? = nil,
         askHub: (@Sendable (URL) -> ConsoleCohort.Hub?)? = nil) {
        self.toolPath = toolPath
        self.signInSession = signInSession
        self.askHub = askHub ?? { ConsoleCohortReader.readHub(root: $0) }
        self.signInIsMissing = signInIsMissing ?? { await ConsoleCohortReader.asksForSignIn() }
        if let listCoglets {
            self.listCoglets = { try await listCoglets($0.rawToken) }
        } else {
            self.listCoglets = { try await ConsoleCohortReader.coglets($0) }
        }
    }

    /// `hubPID`: the process of the hub that the app runs on this Mac, if it runs one.
    func start(hubRoot: @escaping @MainActor () -> URL?, hubPID: @escaping @MainActor () -> Int32? = { nil },
               isWatched: @escaping @MainActor () -> Bool) {
        guard local == nil else { return }
        self.isWatched = isWatched
        let askHub = self.askHub
        local = Task { [weak self] in
            var tally = ConsoleCohort.Tally()
            // The reads in a row that the hub did not answer.
            var missed = 0
            while !Task.isCancelled {
                if isWatched() {
                    let root = hubRoot()
                    let own = Bundle.main.bundlePath + "/"
                    let before = tally
                    let answer = await Self.offMain { root.flatMap(askHub) }
                    // One missed answer keeps the last one, so that its coglets don't leave the page and
                    // come right back. Where the app runs no hub, nothing is kept.
                    missed = root != nil && answer == nil ? missed + 1 : 0
                    let hub = missed == 1 ? self?.cohort.hub : answer
                    // Asked right before the processes are listed: a hub that starts in between would
                    // be taken for the runtime's.
                    let ownHub = hubPID()
                    let (programs, after) = await Self.offMain { () -> ([ConsoleCohort.Program], ConsoleCohort.Tally) in
                        let connected = Set(hub?.domains.compactMap(\.pid) ?? [])
                        var tally = before
                        let programs = Self.readPrograms(excluding: own, connected: connected, hub: ownHub, tally: &tally)
                        return (programs, tally)
                    }
                    tally = after
                    guard !Task.isCancelled, let self else { return }
                    var next = self.cohort
                    next.hub = hub
                    next.programs = programs
                    next.macRead = true
                    self.cohort = next
                }
                try? await Task.sleep(for: .seconds(2))
            }
        }
        watchCloud()
    }

    /// App-wide connection status needs no local process or router inventory.
    func startCloudOnly() {
        guard cloud == nil else { return }
        isWatched = { true }
        watchCloud()
    }

    /// Closing the Console ends the reading and a sign-in that is under way, and forgets what was read.
    /// Only `ProjectNames` stays, for speech recognition on this Mac.
    func stop() {
        local?.cancel(); local = nil
        cloud?.cancel(); cloud = nil
        login?.terminate(); login = nil
        nativeLogin?.cancel(); nativeLogin = nil
        loginToCheck = false
        token = nil
        changed = nil
        cohort = ConsoleCohort()
    }

    /// Triggers an immediate cloud reload (for example after native sign-in or sign-out).
    func refreshCloudNow() {
        token = nil
        if cloud != nil { watchCloud() }
    }

    private func watchCloud() {
        cloud?.cancel()
        cloud = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                if self.login != nil || self.nativeLogin != nil { self.cohort.cloud = .signingIn }
                if self.isWatched(), self.login == nil, self.nativeLogin == nil { await self.readCloud() }
                let pause = self.cohort.cloud == .loaded ? 10 : 30
                try? await Task.sleep(for: .seconds(pause))
            }
        }
    }

    private func readCloud() async {
        let outcome: Outcome
        if let session = signInSession, session.signedIn {
            outcome = await fetchCloudWithNativeSession(session)
        } else {
            outcome = await Self.fetchCloud(token: token, tool: cloudflaredPath(),
                                            hasNativeSignIn: signInSession != nil,
                                            signInIsMissing: signInIsMissing, listCoglets: listCoglets)
        }
        guard !Task.isCancelled else { return }
        token = outcome.token
        // A sign-in that began meanwhile stays on show; the list is read again when it ends.
        guard (login == nil && nativeLogin == nil) || outcome.state == .loaded else { return }
        var next = cohort
        next.readCloud(outcome.state, coglets: outcome.coglets, hasMore: outcome.hasMore,
                       at: Date().timeIntervalSince1970 * 1000)
        if loginToCheck, outcome.state == .signedOut { next.signInUnfinished = true }
        // A read that failed without a token doesn't say whether there is a sign-in.
        if outcome.state != .failed || outcome.token != nil || signInSession?.signedIn == true { loginToCheck = false }
        // An older list gets its date at midnight, though nothing that was read changed.
        if next == cohort { changed?() } else { cohort = next }
    }

    private func fetchCloudWithNativeSession(_ session: SoftmaxSignInSession) async -> Outcome {
        for attempt in 0..<2 {
            let accessToken: String
            do {
                accessToken = try await session.token()
            } catch SoftmaxSignInFailure.signedOut {
                return Outcome(state: .signedOut)
            } catch {
                return Outcome(state: .failed)
            }
            do {
                let list = try await listCoglets(.bearer(accessToken))
                // Never cache native OAuth tokens in `ConsoleCohortReader.token`.
                return Outcome(state: .loaded, coglets: list.coglets, hasMore: list.hasMore, token: nil)
            } catch CloudError.signedOut {
                session.reject(accessToken)
                if attempt == 0 { continue }
                return Outcome(state: .signedOut)
            } catch CloudError.refused {
                return Outcome(state: .refused)
            } catch {
                return Outcome(state: .failed)
            }
        }
        return Outcome(state: .signedOut)
    }

    /// Opens Cogora's sign-in in the person's browser. Uses native OAuth when wired,
    /// falling back to `cloudflared` only when a legacy tool override is injected.
    func signIn() {
        if let session = signInSession, (toolPath ?? "").isEmpty {
            guard nativeLogin == nil, !session.signedIn else { return }
            loginToCheck = false
            cohort.signInUnfinished = false
            cohort.cloud = .signingIn
            attempt += 1
            let number = attempt
            nativeLogin = Task { [weak self] in
                do {
                    try await session.signIn()
                } catch {
                    // Handled below via state check.
                }
                guard let self, self.attempt == number else { return }
                self.nativeLogin = nil
                self.loginToCheck = !session.signedIn
                if self.cloud != nil { self.watchCloud() }
            }
            return
        }
        guard login == nil, cloud != nil, cohort.cloud == .signedOut else { return }
        loginToCheck = false
        cohort.signInUnfinished = false
        guard let tool = cloudflaredPath() else { cohort.signInUnfinished = true; return }
        // It prints the token: nothing reads or keeps that output.
        let process = Self.command(tool, ["access", "login", Self.cogora])
        attempt += 1
        let number = attempt
        process.terminationHandler = { @Sendable [weak self] _ in
            Task { @MainActor [weak self] in self?.loginEnded(number) }
        }
        do { try process.run() } catch { cohort.signInUnfinished = true; return }
        login = process
        cohort.cloud = .signingIn
        Task {
            try? await Task.sleep(for: .seconds(180))
            if process.isRunning { process.terminate() }
        }
    }

    private func loginEnded(_ number: Int) {
        // One that `stop()` ended says nothing about a sign-in that began since.
        guard number == attempt, login != nil else { return }
        login = nil
        loginToCheck = true
        if cloud != nil { watchCloud() }
    }

    // MARK: This Mac

    private nonisolated static let queue = DispatchQueue(label: "com.softmax.app.console-cohort", qos: .utility, attributes: .concurrent)
    private nonisolated static func offMain<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in queue.async { continuation.resume(returning: work()) } }
    }

    nonisolated static func readHub(root: URL) -> ConsoleCohort.Hub? {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        do {
            try ComputerDomainBridge.connect(fd, root: root)
            try ComputerDomainBridge.write(["kind": "cohort"], fd: fd)
            return ConsoleCohort.hub(from: try ComputerDomainBridge.read(fd: fd, deadline: Date().addingTimeInterval(2)))
        } catch { return nil }
    }

    /// This user's coglet programs, the programs behind the app domains (`connected`) and this app's
    /// helpers, of which `hub` is the local hub. See `ConsoleCohort.programs`.
    nonisolated static func readPrograms(excluding own: String, connected: Set<Int32>,
                                         hub: Int32? = nil, tally: inout ConsoleCohort.Tally) -> [ConsoleCohort.Program] {
        let at = Date().timeIntervalSince1970 * 1000
        var pids = [pid_t](repeating: 0, count: Int(max(0, proc_listallpids(nil, 0))) + 64)
        let count = proc_listallpids(&pids, Int32(pids.count * MemoryLayout<pid_t>.size))
        var running: [ConsoleCohort.Running] = []
        for pid in pids.prefix(Int(max(0, count))) where pid > 0 {
            var info = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size, info.pbi_uid == geteuid() else { continue }
            var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
            let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
            // Empty where it can't be read. A connected program is measured all the same.
            let path = String(decoding: buffer.prefix(Int(max(0, length))), as: UTF8.self)
            let started = Double(info.pbi_start_tvsec) * 1000 + Double(info.pbi_start_tvusec) / 1000
            running.append(.init(pid: pid, parent: pid_t(info.pbi_ppid), path: path, started: started))
        }
        return ConsoleCohort.programs(of: running, excluding: own, connected: connected,
                                      app: getpid(), hub: hub, at: at, tally: &tally, use: use(of:))
    }

    /// Processor time comes in ticks of the Mac's clock, which are not nanoseconds on Apple silicon.
    private nonisolated static let secondsPerTick: Double = {
        var base = mach_timebase_info_data_t()
        guard mach_timebase_info(&base) == KERN_SUCCESS, base.denom > 0 else { return 1e-9 }
        return Double(base.numer) / Double(base.denom) / 1e9
    }()

    nonisolated static func use(of pid: pid_t) -> ConsoleCohort.Use? {
        var info = proc_taskinfo()
        let size = Int32(MemoryLayout<proc_taskinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTASKINFO, 0, &info, size) == size else { return nil }
        return .init(at: Date().timeIntervalSince1970 * 1000,
                     cpuSeconds: Double(info.pti_total_user + info.pti_total_system) * secondsPerTick,
                     residentBytes: Double(info.pti_resident_size))
    }

    // MARK: Cogora

    private struct Outcome: Sendable {
        var state: ConsoleCohort.Cloud
        var coglets: [ConsoleCohort.CloudCoglet] = []
        var hasMore = false
        var token: String?
    }
    enum CloudError: Error { case signedOut, refused, failed }

    /// Answers a redirect with itself: Cloudflare sends one to its sign-in page, and the token must not follow it.
    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    private nonisolated static func fetchCloud(token known: String?, tool: String?,
                                               hasNativeSignIn: Bool,
                                               signInIsMissing: @Sendable () async -> Bool,
                                               listCoglets: @Sendable (CogoraCredential) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool)
    ) async -> Outcome {
        func loaded(_ token: String) async throws -> Outcome {
            let list = try await listCoglets(.cloudflared(token))
            return Outcome(state: .loaded, coglets: list.coglets, hasMore: list.hasMore, token: token)
        }
        if let known {
            do { return try await loaded(known) }
            catch CloudError.signedOut { /* It ran out. cloudflared may hold a newer one. */ }
            // The token is dropped, so that the next read sees a sign-in with another account.
            catch CloudError.refused { return Outcome(state: .refused) }
            catch { return Outcome(state: .failed, token: known) }
        }
        guard let tool else {
            return Outcome(state: hasNativeSignIn ? .signedOut : .noTool)
        }
        // Prints the token of an earlier sign-in, or fails. It never opens a browser.
        let printed = await offMain { run(tool, ["access", "token", "--app=\(cogora)"], seconds: 10) }
        guard let token = printed.flatMap(token(printed:)) else {
            // It also fails without a network. Only an answer that asks for a sign-in means that one is missing.
            return Outcome(state: await signInIsMissing() ? .signedOut : .failed)
        }
        do { return try await loaded(token) }
        catch CloudError.signedOut { return Outcome(state: .signedOut) }
        catch CloudError.refused { return Outcome(state: .refused) }
        catch { return Outcome(state: .failed, token: token) }
    }

    private nonisolated static func asksForSignIn() async -> Bool {
        do { _ = try await coglets(nil) } catch CloudError.signedOut { return true } catch {}
        return false
    }

    private nonisolated static func coglets(_ credential: CogoraCredential?) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 15
        configuration.httpShouldSetCookies = false
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        return try await list { cursor in
            var request = URLRequest(url: page(after: cursor))
            if let credential {
                request.setValue(credential.headerValue, forHTTPHeaderField: credential.headerName)
            }
            let (data, response) = try await session.data(for: request)
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            return try answer(status: status, data: data)
        }
    }

    /// The page in one answer of Cogora, or what the answer says instead.
    nonisolated static func answer(status: Int, data: Data) throws -> (coglets: [ConsoleCohort.CloudCoglet], next: String?) {
        // Not 403: signing in again gives nobody a right they don't have.
        if (300..<400).contains(status) || status == 401 { throw CloudError.signedOut }
        if status == 403 { throw CloudError.refused }
        guard status == 200, let page = ConsoleCohort.cloudPage(from: data) else { throw CloudError.failed }
        return page
    }

    /// Reads page after page, up to `ConsoleCohort.mostCloudCoglets`, and says whether that cut the list.
    nonisolated static func list(
        page: @Sendable (String?) async throws -> (coglets: [ConsoleCohort.CloudCoglet], next: String?)
    ) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool) {
        var all: [ConsoleCohort.CloudCoglet] = [], cursor: String?
        repeat {
            let read = try await page(cursor)
            all += read.coglets
            cursor = read.next == cursor ? nil : read.next
        } while cursor != nil && all.count < ConsoleCohort.mostCloudCoglets
        return (Array(all.prefix(ConsoleCohort.mostCloudCoglets)), cursor != nil || all.count > ConsoleCohort.mostCloudCoglets)
    }

    nonisolated static func page(after cursor: String?) -> URL {
        var url = URLComponents(string: "\(cogora)/v1/coglets")!
        url.queryItems = [URLQueryItem(name: "links", value: "true"), URLQueryItem(name: "limit", value: "200")]
            + (cursor.map { [URLQueryItem(name: "cursor", value: $0)] } ?? [])
        // `+` is allowed in a query but means a space there.
        url.percentEncodedQuery = url.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return url.url!
    }

    /// The token in what `cloudflared access token` printed; anything else, such as an error text, is none.
    nonisolated static func token(printed: Data) -> String? {
        let text = String(decoding: printed, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.")
        guard text.utf8.count <= 16_384, text.split(separator: ".", omittingEmptySubsequences: false).count == 3,
              !text.split(separator: ".", omittingEmptySubsequences: false).contains(where: \.isEmpty),
              text.unicodeScalars.allSatisfy(allowed.contains) else { return nil }
        return text
    }

    private func cloudflaredPath() -> String? {
        if let toolPath { return toolPath.isEmpty ? nil : toolPath }
        return Self.cloudflared()
    }

    private nonisolated static func cloudflared() -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".local/bin/cloudflared").path
        return ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared", home]
            .first(where: FileManager.default.isExecutableFile(atPath:))
    }

    /// A tool to run, which reads nothing and whose output goes nowhere.
    private nonisolated static func command(_ tool: String, _ arguments: [String]) -> Process {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        process.arguments = arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        return process
    }

    /// Runs a tool to its end, at most `seconds` long, for what it prints. Nil if it failed. Blocks, so never on the main actor.
    private nonisolated static func run(_ tool: String, _ arguments: [String], seconds: Int) -> Data? {
        let process = command(tool, arguments)
        let pipe = Pipe()
        process.standardOutput = pipe
        do { try process.run() } catch { return nil }
        let deadline = DispatchSource.makeTimerSource(queue: .global())
        deadline.schedule(deadline: .now() + .seconds(seconds))
        deadline.setEventHandler { if process.isRunning { process.terminate() } }
        deadline.resume()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        deadline.cancel()
        return process.terminationStatus == 0 ? data : nil
    }
}

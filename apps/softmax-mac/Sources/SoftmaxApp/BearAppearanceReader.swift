import Foundation
import SoftmaxCore

/// Optional authenticated appearance sync; reads before conditional partial saves.
/// Never logs in, follows a redirect, keeps a token on disk, or tries a browser route.
@MainActor final class BearAppearanceReader {
    private var task: Task<Void, Never>?
    private let cache: BearAppearanceCache
    private weak var looks: BearLooks?

    init(looks: BearLooks, cache: BearAppearanceCache = BearAppearanceCache()) {
        self.looks = looks
        self.cache = cache
    }

    func configure(enabled: Bool) {
        if !enabled { task?.cancel(); task = nil; return }
        guard task == nil else { return }
        task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                if let token = await Task.detached(priority: .utility, operation: { Self.existingToken() }).value,
                   !Task.isCancelled {
                    await self.synchronize(token: token)
                }
                try? await Task.sleep(for: .seconds(30))
            }
        }
    }

    private func synchronize(token: String) async {
        guard let owner = BearAppearanceSync.account(token: token) else { return }
        let sync = BearAppearanceSync()
        guard let looks else { return }
        looks.bindAppearance(owner: owner)
        let generation = sync.generation
        guard let appearance = try? await Self.read(token: token), !Task.isCancelled else { return }
        // Refresh credentials after the read. Never send a queued choice with a
        // newly selected account's token, nor apply a reply to a new local edit.
        guard let current = await Task.detached(priority: .utility, operation: { Self.existingToken() }).value,
              BearAppearanceSync.account(token: current) == owner,
              !Task.isCancelled else { return }
        if let change = sync.read(appearance, owner: owner, generation: generation) {
            guard let result = try? await Self.request(token: current, change: change), !Task.isCancelled,
                  let latest = await Task.detached(priority: .utility, operation: { Self.existingToken() }).value,
                  BearAppearanceSync.account(token: latest) == owner else { return }
            sync.finish(result.0, conflict: result.1 == 409, owner: owner, generation: generation)
        }
        if sync.generation == generation, !sync.hasPendingChoice, let saved = cache.saved {
            looks?.receive(saved)
        }
    }

    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    nonisolated static func read(token: String) async throws -> BearAppearance? {
        try await request(token: token, change: nil)?.0
    }

    nonisolated static func request(token: String, change: BearAppearanceSync.Change?) async throws -> (BearAppearance, Int)? {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpShouldSetCookies = false
        configuration.timeoutIntervalForRequest = 10
        configuration.timeoutIntervalForResource = 15
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        var request = URLRequest(url: URL(string: "https://cogora.nexus.softmax.com/v1/connect/appearance")!)
        request.setValue(token, forHTTPHeaderField: "cf-access-token")
        if let change {
            request.httpMethod = "PUT"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(change)
        }
        // Stream with a bound: a failed/older server's HTML is not an appearance.
        let (bytes, response) = try await session.bytes(for: request)
        guard let status = (response as? HTTPURLResponse)?.statusCode,
              status == 200 || (change != nil && status == 409) else { return nil }
        var data = Data()
        for try await byte in bytes {
            guard data.count < 65_536 else { return nil }
            data.append(byte)
        }
        guard let appearance = try? JSONDecoder().decode(BearAppearance.self, from: data) else { return nil }
        return (appearance, status)
    }

    private nonisolated static func existingToken() -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".local/bin/cloudflared").path
        guard let tool = ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared", home]
            .first(where: FileManager.default.isExecutableFile(atPath:)) else { return nil }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        // Only reads a previous login. Unlike `access login`, never opens a page.
        process.arguments = ["access", "token", "--app=https://cogora.nexus.softmax.com"]
        process.standardInput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        let pipe = Pipe()
        process.standardOutput = pipe
        do { try process.run() } catch { return nil }
        let deadline = DispatchSource.makeTimerSource(queue: .global())
        deadline.schedule(deadline: .now() + .seconds(10))
        deadline.setEventHandler { if process.isRunning { process.terminate() } }
        deadline.resume()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        deadline.cancel()
        guard process.terminationStatus == 0 else { return nil }
        return ConsoleCohortReader.token(printed: data)
    }
}

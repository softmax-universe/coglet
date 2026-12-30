import Foundation
import SoftmaxCore

/// The live side of `media.generate_video` and `media.generate_audio`: the broker's key and the network.
enum GeminiMedia {
    @MainActor static func live(testing: Bool) -> MediaGenerationCore {
        MediaGenerationCore(key: {
            if testing { return nil }
            return await key()
        }, send: { try await send($0) })
    }

    private static func key() async -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let environment = ProcessInfo.processInfo.environment
        guard let broker = GeminiKeyBroker.executable(environment: environment, home: home) else { return nil }
        // The same PATH and HOME as the bundled hub gets, so a Finder launch finds the broker's tools.
        let child = await MainActor.run { CogentHubSupervisor.childEnvironment(environment, home: home) }
        return await GeminiKeyBroker(executable: broker, environment: child).key()
    }

    /// A redirect is refused: the key goes to the Gemini API host only.
    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    private static func send(_ request: URLRequest) async throws -> (status: Int, body: Data) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForResource = MediaGenerationCore.requestSeconds
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let (bytes, response) = try await session.bytes(for: request)
        guard let status = (response as? HTTPURLResponse)?.statusCode else { throw URLError(.badServerResponse) }
        guard status == 200 else { return (status, Data()) }
        let limit = 40 * 1024 * 1024
        guard response.expectedContentLength <= limit else { throw URLError(.dataLengthExceedsMaximum) }
        var data = Data()
        for try await byte in bytes {
            guard data.count < limit else { throw URLError(.dataLengthExceedsMaximum) }
            data.append(byte)
        }
        return (status, data)
    }
}

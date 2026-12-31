import CoreImage
import Darwin
import ImageIO
import SoftmaxCore
import SwiftUI

/// Fixed words only: neither a path nor anything decoded from the image may reach the sheet or a log.
enum HubPairingQRFailure: Error, Equatable, CaseIterable {
    case unreadable, tooLarge, undecodable, noPairingCode

    var message: String {
        switch self {
        case .unreadable: "Softmax could not open that file. Choose another image, or paste the pairing code."
        case .tooLarge: "That image is too large. Choose one of at most 10 MB, 50 megapixels and 16,384 pixels a side, such as a screenshot of the QR code."
        case .undecodable: "Softmax could not read that image. Choose a PNG, JPEG, HEIC or TIFF file, or paste the pairing code."
        case .noPairingCode: "Choose an image containing one valid router pairing QR code."
        }
    }
}

/// Blocking file and image work; never call it on the main actor.
enum HubPairingQRDecoder {
    static let maxBytes = 10 * 1024 * 1024
    /// A compressed file says nothing about its decoded size. A 48 megapixel camera photo still fits.
    static let maxPixels = 50_000_000
    static let maxSide = 16_384

    static func decode(_ url: URL) throws -> String {
        let data = try read(url)
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        // The header gives the dimensions; refuse a large image before any pixel is decoded.
        guard let source = CGImageSourceCreateWithData(data as CFData, options) else { throw HubPairingQRFailure.undecodable }
        let index = CGImageSourceGetPrimaryImageIndex(source)
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, index, options) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int,
              width > 0, height > 0 else { throw HubPairingQRFailure.undecodable }
        guard width <= maxSide, height <= maxSide, width * height <= maxPixels else { throw HubPairingQRFailure.tooLarge }
        try Task.checkCancellation()
        guard let image = CGImageSourceCreateImageAtIndex(source, index, options),
              let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil,
                                        options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        else { throw HubPairingQRFailure.undecodable }
        let values = detector.features(in: CIImage(cgImage: image)).compactMap { ($0 as? CIQRCodeFeature)?.messageString }
        try Task.checkCancellation()
        guard values.count == 1, let value = values.first,
              (try? HubPairing.parse(value)) != nil else { throw HubPairingQRFailure.noPairingCode }
        return value
    }

    /// Checks and reads one descriptor, so a replaced or growing file cannot pass `maxBytes`.
    private static func read(_ url: URL) throws -> Data {
        try Task.checkCancellation()
        // Nonblocking: opening a FIFO without a writer returns at once, to be refused below.
        let descriptor = url.withUnsafeFileSystemRepresentation { path in
            path.map { Darwin.open($0, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOCTTY) } ?? -1
        }
        guard descriptor >= 0 else { throw HubPairingQRFailure.unreadable }
        defer { Darwin.close(descriptor) }
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_mode & S_IFMT == S_IFREG else { throw HubPairingQRFailure.unreadable }
        guard info.st_size <= off_t(maxBytes) else { throw HubPairingQRFailure.tooLarge }
        var data = Data()
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            try Task.checkCancellation()
            let count = chunk.withUnsafeMutableBytes { Darwin.read(descriptor, $0.baseAddress, $0.count) }
            if count == 0 { return data }
            if count < 0 {
                if errno == EINTR { continue }
                throw HubPairingQRFailure.unreadable
            }
            data.append(contentsOf: chunk[0..<count])
            if data.count > maxBytes { throw HubPairingQRFailure.tooLarge }
        }
    }
}

/// One import at a time: a newer one or `cancel` retires the older, even if its decoder ignores cancellation.
@MainActor
final class HubPairingQRImport: ObservableObject {
    enum Phase: Equatable { case idle, reading, failed(HubPairingQRFailure) }
    typealias Decode = @Sendable (URL) throws -> String
    @Published private(set) var phase: Phase = .idle
    private(set) var task: Task<Void, Never>?
    private var attempt = UUID()
    private let decode: Decode

    init(decode: @escaping Decode = { try HubPairingQRDecoder.decode($0) }) { self.decode = decode }

    deinit { task?.cancel() }

    /// `accept` runs only if this import is still the current one.
    func start(_ url: URL, accept: @escaping @MainActor (String) -> Void) {
        cancel()
        let current = attempt
        phase = .reading
        task = Task { [weak self, decode] in
            let worker = Task.detached(priority: .userInitiated) { try decode(url) }
            // A detached task does not inherit cancellation: pass it on.
            let result = await withTaskCancellationHandler { await worker.result } onCancel: { worker.cancel() }
            guard let self, !Task.isCancelled, self.attempt == current else { return }
            switch result {
            case .success(let value):
                self.phase = .idle
                accept(value)
            case .failure(let error):
                self.phase = .failed(error as? HubPairingQRFailure ?? .unreadable)
            }
        }
    }

    /// Also clears an old failure: the input it was about has been replaced.
    func cancel() {
        attempt = UUID()
        task?.cancel()
        task = nil
        if phase != .idle { phase = .idle }
    }
}

struct HubPairingQRStatus: View {
    let phase: HubPairingQRImport.Phase
    var body: some View {
        switch phase {
        case .idle: EmptyView()
        case .reading:
            HStack(spacing: SoftmaxDesignTokens.spacing[2]) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Reading QR image…").accessibilityIdentifier("hub.pairing.qr_status")
            }
        case .failed(let failure):
            Text(failure.message).modifier(SoftmaxErrorText())
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("hub.pairing.qr_status")
        }
    }
}

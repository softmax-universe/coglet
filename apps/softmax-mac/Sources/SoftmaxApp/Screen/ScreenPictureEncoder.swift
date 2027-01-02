import CoreGraphics
import Foundation
import ImageIO

/// Makes a captured frame small enough to show to a model. Pure and slow: never call it on the main actor.
public enum ScreenPictureEncoder {
    /// The longest base64 text the planner accepts with room to spare.
    public static let maxBase64Bytes = 350_000

    public struct Picture: Sendable, Equatable {
        public let base64: String
        public let width: Int
        public let height: Int
    }

    /// A JPEG of at most `maxBase64Bytes`, first at lower quality, then smaller.
    public static func jpeg(from data: Data, maxBase64Bytes: Int = ScreenPictureEncoder.maxBase64Bytes) throws -> Picture {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            throw ScreenPerceptionError.internalError
        }
        var edge = max(image.width, image.height)
        // Every picture is tried at its own size; the floor only limits how far it is shrunk.
        repeat {
            let scaled = try scale(image, longestEdge: edge)
            for quality in [0.8, 0.6, 0.45] {
                let encoded = try LiveScreenCaptureKitProvider.encode(cgImage: scaled, mime: .jpeg, jpegQuality: quality)
                if (encoded.count + 2) / 3 * 4 <= maxBase64Bytes {
                    return Picture(base64: encoded.base64EncodedString(), width: scaled.width, height: scaled.height)
                }
            }
            edge = edge * 3 / 4
        } while edge >= 64
        throw ScreenPerceptionError.resourceExhausted
    }

    private static func scale(_ image: CGImage, longestEdge: Int) throws -> CGImage {
        let longest = max(image.width, image.height)
        guard longestEdge < longest else { return image }
        let width = max(1, image.width * longestEdge / longest)
        let height = max(1, image.height * longestEdge / longest)
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else {
            throw ScreenPerceptionError.internalError
        }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let scaled = context.makeImage() else { throw ScreenPerceptionError.internalError }
        return scaled
    }
}

/// Capture, take the frame out of the private store, and shrink it. Nothing stays cached.
public enum ComputerScreenshot {
    public static let rateLimitID = "computer-use"

    public struct Shot: Sendable {
        public let picture: ScreenPictureEncoder.Picture
        public let displayID: UInt64
        public let appBundleID: String
        public let windowTitle: String
        /// The captured part of the screen, in points.
        public let bounds: RectPx
    }

    public static func take(scope: ScreenCaptureScope, maxEdgePx: UInt64,
                            adapter: ScreenCaptureAdapter) async throws -> Shot {
        let owner = "computer-use-" + UUID().uuidString
        let result = try await adapter.capture(
            args: try ScreenCaptureArgs(scope: scope, maxEdgePx: maxEdgePx),
            cogletID: rateLimitID, ownerID: owner)
        let frame: DereferencedFrame
        do { frame = try await adapter.dereferenceFrame(frameID: result.frameID, ownerID: owner) }
        catch {
            _ = await adapter.frameStore.purgeOwner(owner)
            throw error
        }
        _ = await adapter.frameStore.purgeOwner(owner)
        let data = frame.data
        let encoding = Task.detached(priority: .userInitiated) { try ScreenPictureEncoder.jpeg(from: data) }
        let picture = try await encoding.value
        try Task.checkCancellation()
        return Shot(picture: picture, displayID: result.bounds.displayID,
                    appBundleID: result.appBundleID, windowTitle: result.windowTitle, bounds: result.bounds)
    }
}

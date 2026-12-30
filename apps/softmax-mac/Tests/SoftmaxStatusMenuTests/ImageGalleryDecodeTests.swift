import AppKit
import ImageIO
import SoftmaxCore
import XCTest
@testable import Softmax

final class ImageGalleryDecodeTests: XCTestCase {
    private func fixture(width: Int = 80, height: Int = 40, orientation: Int = 1) throws -> Data {
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height,
            bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, "public.tiff" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()),
                                  [kCGImagePropertyOrientation: orientation] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    func testLargePixelsBecomeBoundedOwnedRGBAWithoutLosingOriginalDimensions() async throws {
        let raster = try await ImageGalleryDecode.decode(fixture(width: 8192, height: 32))
        XCTAssertEqual(raster.dimensions, "8192 × 32 pixels")
        XCTAssertEqual(raster.image.width, ImageGalleryDecode.maxEdge)
        XCTAssertLessThanOrEqual(raster.image.height, ImageGalleryDecode.maxEdge)
        XCTAssertEqual(raster.image.bitsPerComponent, 8)
        XCTAssertEqual(raster.image.bitsPerPixel, 32)
        XCTAssertLessThanOrEqual(raster.image.bytesPerRow * raster.image.height, 64 * 1024 * 1024)
        // Reading the owned provider does not need an encoded source or a live ImageIO source.
        let bytes = try XCTUnwrap(raster.image.dataProvider?.data)
        XCTAssertEqual(CFDataGetLength(bytes), raster.image.bytesPerRow * raster.image.height)
        XCTAssertEqual(CFDataGetBytePtr(bytes)?[0], 255)
    }

    func testOrientationIsAppliedToPixelsAndOriginalDimensionInfo() async throws {
        for orientation in 1...8 {
            let raster = try await ImageGalleryDecode.decode(fixture(orientation: orientation))
            let rotated = orientation >= 5
            XCTAssertEqual(raster.image.width, rotated ? 40 : 80)
            XCTAssertEqual(raster.image.height, rotated ? 80 : 40)
            XCTAssertEqual(raster.dimensions, rotated ? "40 × 80 pixels" : "80 × 40 pixels")
        }
    }

    func testExtremeSourcePixelsAreRefusedBeforeCodecDecode() throws {
        // Tiny little-endian TIFF with valid scalar dimensions, but no allocated pixel payload.
        var data = Data([0x49, 0x49, 42, 0, 8, 0, 0, 0, 2, 0])
        func append(_ value: UInt32) { var value = value.littleEndian; withUnsafeBytes(of: &value) { data.append(contentsOf: $0) } }
        for tag: UInt16 in [256, 257] {
            data.append(contentsOf: [UInt8(tag & 255), UInt8(tag >> 8), 4, 0])
            append(1); append(100_000)
        }
        append(0)
        XCTAssertThrowsError(try ImageGalleryDecode.raster(data))
        XCTAssertThrowsError(try ImageGalleryDecode.raster(Data("not an image".utf8)))
    }

    private final class HeldDecode: @unchecked Sendable {
        let release = DispatchSemaphore(value: 0)
        private let lock = NSLock()
        private var entered = false
        var started: Bool { lock.lock(); defer { lock.unlock() }; return entered }
        func decode(_ data: Data) throws -> ImageGalleryRaster {
            XCTAssertFalse(Thread.isMainThread)
            lock.lock(); entered = true; lock.unlock()
            guard release.wait(timeout: .now() + 5) == .success else { throw URLError(.timedOut) }
            // Deliberately ignores cancellation; the publication fence must still hold.
            return try ImageGalleryRaster(image: XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
                .flatImage(), originalWidth: 80, originalHeight: 40)
        }
    }

    @MainActor
    func testHeldWorkerLeavesMainActorResponsiveAndCloseOrReplacementRetiresPublication() async throws {
        let data = try fixture()
        let policy = DisplayURLPolicy(allowedFolders: [])
        let url = URL(string: "https://fixture.invalid/image.tiff")!
        for replace in [false, true] {
            let held = HeldDecode()
            let recovery = ImageSurfaceRecovery(load: { _, _ in data }, decode: { try held.decode($0) })
            recovery.open(url, policy: policy)
            let retired = recovery.task
            for _ in 0..<1000 where !held.started { try await Task.sleep(for: .milliseconds(1)) }
            defer { held.release.signal() }
            XCTAssertTrue(held.started, "worker entered while main actor kept making progress")
            var heartbeats = 0
            for _ in 0..<10 { await Task.yield(); heartbeats += 1 }
            XCTAssertEqual(heartbeats, 10)
            recovery.close()
            if replace { recovery.open(url, policy: policy) }
            held.release.signal()
            await retired?.value
            if replace {
                // The replacement is still held: no late image/failure from the retired attempt.
                guard case .loading = recovery.phase else { return XCTFail("retired decode published") }
                held.release.signal()
                await recovery.task?.value
                guard case .loaded(let raster) = recovery.phase else { return XCTFail("replacement did not load") }
                XCTAssertEqual(raster.dimensions, "80 × 40 pixels")
            } else {
                guard case .idle = recovery.phase else { return XCTFail("closed decode published") }
            }
        }
    }
}

private extension CGImageSource {
    func flatImage() throws -> CGImage {
        try XCTUnwrap(CGImageSourceCreateImageAtIndex(self, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary))
    }
}

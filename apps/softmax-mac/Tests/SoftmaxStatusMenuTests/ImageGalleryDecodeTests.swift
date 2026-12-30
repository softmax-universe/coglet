import AppKit
import ImageIO
import SoftmaxCore
import XCTest
@testable import Softmax

final class ImageGalleryDecodeTests: XCTestCase {
    private func fixture(width: Int = 80, height: Int = 40, orientation: Int = 1,
                         format: CFString = "public.tiff" as CFString) throws -> Data {
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height,
            bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, format, 1, nil))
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
        // TIFF readers can reject inconsistent strip sizes before exposing metadata,
        // which tests the codec's refusal rather than our pixel limit. PNG exposes
        // IHDR dimensions independently of IDAT; keep a real payload and valid CRC.
        var data = try fixture(format: "public.png" as CFString)
        XCTAssertEqual(String(data: data[12..<16], encoding: .ascii), "IHDR")
        func store(_ value: UInt32, at offset: Int) {
            for byte in 0..<4 { data[offset + byte] = UInt8((value >> (8 * (3 - byte))) & 255) }
        }
        store(16384, at: 16)
        store(8192, at: 20)
        var crc: UInt32 = 0xffff_ffff
        for byte in data[12..<29] {
            crc ^= UInt32(byte)
            for _ in 0..<8 { crc = (crc >> 1) ^ (crc & 1 == 1 ? 0xedb8_8320 : 0) }
        }
        store(crc ^ 0xffff_ffff, at: 29)
        let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData,
            [kCGImageSourceShouldCache: false] as CFDictionary))
        let properties = try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        XCTAssertEqual((properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue, 16384)
        XCTAssertEqual((properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue, 8192)
        XCTAssertGreaterThan(16384 * 8192, ImageGalleryDecode.maxSourcePixels)
        XCTAssertThrowsError(try ImageGalleryDecode.raster(data)) {
            XCTAssertEqual(($0 as? URLError)?.code, .dataLengthExceedsMaximum)
        }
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
            let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
            let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0,
                [kCGImageSourceShouldCacheImmediately: true] as CFDictionary))
            return ImageGalleryRaster(image: image, originalWidth: 80, originalHeight: 40)
        }
    }

    @MainActor
    func testHeldWorkerLeavesMainActorResponsiveAndCloseOrReplacementRetiresPublication() async throws {
        let data = try fixture()
        let policy = DisplayURLPolicy(allowedFolders: [])
        let url = URL(string: "https://fixture.invalid/image.tiff")!
        for replace in [false, true] {
            let held = HeldDecode()
            let recovery = ImageSurfaceRecovery(load: { requested, _ in
                requested == url ? data : Data([0])
            }, decode: { bytes in
                bytes == Data([0]) ? try ImageGalleryDecode.raster(data) : try held.decode(bytes)
            })
            recovery.open(url, policy: policy)
            let retired = recovery.task
            for _ in 0..<1000 where !held.started { try await Task.sleep(for: .milliseconds(1)) }
            defer { held.release.signal() }
            XCTAssertTrue(held.started, "worker entered while main actor kept making progress")
            var heartbeats = 0
            for _ in 0..<10 { await Task.yield(); heartbeats += 1 }
            XCTAssertEqual(heartbeats, 10)
            recovery.close()
            if replace {
                recovery.open(URL(string: "https://fixture.invalid/replacement.tiff")!, policy: policy)
                await recovery.task?.value
                guard case .loaded = recovery.phase else { return XCTFail("replacement did not load") }
            }
            held.release.signal()
            await retired?.value
            if replace {
                guard case .loaded(let raster) = recovery.phase else { return XCTFail("replacement did not load") }
                XCTAssertEqual(raster.dimensions, "80 × 40 pixels")
            } else {
                guard case .idle = recovery.phase else { return XCTFail("closed decode published") }
            }
        }
    }
}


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
        // Keep a real TIFF's complete IFD and payload, changing only its dimension metadata.
        var data = try fixture()
        let little = data[0] == 0x49
        func integer(_ offset: Int, _ count: Int) -> Int {
            (0..<count).reduce(0) { $0 | Int(data[offset + $1]) << (8 * (little ? $1 : count - 1 - $1)) }
        }
        let directory = integer(4, 4)
        let count = integer(directory, 2)
        var patched = 0
        for index in 0..<count {
            let offset = directory + 2 + index * 12
            guard [256, 257].contains(integer(offset, 2)) else { continue }
            let type = integer(offset + 2, 2)
            XCTAssertTrue([3, 4].contains(type))
            let size = type == 3 ? 2 : 4
            for byte in 0..<size {
                let shift = 8 * (little ? byte : size - 1 - byte)
                data[offset + 8 + byte] = UInt8((65535 >> shift) & 255)
            }
            patched += 1
        }
        XCTAssertEqual(patched, 2)
        // ImageIO may report no dimensions for a header its payload cannot satisfy. Such input
        // must be refused as unreadable; reported dimensions must be refused by the limit.
        let properties = CGImageSourceCreateWithData(data as CFData, nil).flatMap {
            CGImageSourceCopyPropertiesAtIndex($0, 0, nil) as? [CFString: Any]
        }
        let reported = [kCGImagePropertyPixelWidth, kCGImagePropertyPixelHeight].allSatisfy {
            ((properties?[$0] as? NSNumber)?.intValue ?? 0) > 0
        }
        XCTAssertThrowsError(try ImageGalleryDecode.raster(data)) {
            XCTAssertEqual(($0 as? URLError)?.code,
                           reported ? .dataLengthExceedsMaximum : .cannotDecodeContentData)
        }
        // A complete, decodable image just over the limit must be refused by the limit itself.
        let height = 10_000
        let width = ImageGalleryDecode.maxSourcePixels / height + 1
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height,
            bitsPerComponent: 8, bytesPerRow: width, space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGImageAlphaInfo.none.rawValue))
        let oversized = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(oversized, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()), nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        XCTAssertThrowsError(try ImageGalleryDecode.raster(oversized as Data)) {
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


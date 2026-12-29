import Foundation
import Metal

/// One checked boundary for fallible Metal resources. Injection is internal and
/// per asset collection, so tests cannot affect another view's allocations.
final class BearMetalAllocator {
    enum Resource { case buffer, texture, depth }
    var allows: (Resource) -> Bool = { _ in true }

    func buffer(_ device: MTLDevice, length: Int) throws -> MTLBuffer {
        guard allows(.buffer), length > 0,
              let value = device.makeBuffer(length: length, options: .storageModeShared) else {
            throw BearError.metal("buffer allocation")
        }
        return value
    }
    func buffer(_ device: MTLDevice, data: Data) throws -> MTLBuffer {
        let value = try buffer(device, length: data.count)
        data.withUnsafeBytes { bytes in
            if let base = bytes.baseAddress { value.contents().copyMemory(from: base, byteCount: bytes.count) }
        }
        return value
    }
    func texture(_ device: MTLDevice, _ descriptor: MTLTextureDescriptor) throws -> MTLTexture {
        guard allows(.texture), let value = device.makeTexture(descriptor: descriptor) else {
            throw BearError.metal("texture allocation")
        }
        return value
    }
    func depth(_ device: MTLDevice, _ descriptor: MTLDepthStencilDescriptor) throws -> MTLDepthStencilState {
        guard allows(.depth), let value = device.makeDepthStencilState(descriptor: descriptor) else {
            throw BearError.metal("depth state allocation")
        }
        return value
    }
}

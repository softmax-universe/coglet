import Foundation
import CogletTypes

/// Exact ABI-v1 signatures. The application supplies linked runtime symbols;
/// this package neither loads code nor supplies a fake runtime implementation.
public struct SurfaceRuntimeABI {
    public typealias Open = @convention(c) (UInt32, UnsafeMutablePointer<OpaquePointer?>?) -> Int32
    public typealias Send = @convention(c) (OpaquePointer?, UnsafePointer<UInt8>?, Int) -> Int32
    public typealias Recv = @convention(c) (OpaquePointer?, UnsafeMutablePointer<UInt8>?, Int, UnsafeMutablePointer<Int>?) -> Int32
    public typealias Close = @convention(c) (OpaquePointer?) -> Void
    public let open: Open
    public let send: Send
    public let recv: Recv
    public let close: Close
    public init(open: @escaping Open, send: @escaping Send, recv: @escaping Recv, close: @escaping Close) {
        self.open = open; self.send = send; self.recv = recv; self.close = close
    }
}

/// Existing opaque-instance C ABI. Supply statically linked symbols from the
/// same runtime image as send/recv/close; no symbol lookup or selector is used.
public struct SurfaceRuntimeInstanceABI {
    public typealias Create = @convention(c) (UnsafePointer<UInt8>?, Int, UnsafeMutablePointer<OpaquePointer?>?) -> Int32
    public typealias Start = @convention(c) (OpaquePointer?, UnsafePointer<UInt8>?, Int) -> Int32
    public typealias Control = @convention(c) (OpaquePointer?) -> Int32
    public typealias Open = @convention(c) (OpaquePointer?, UInt32, UnsafeMutablePointer<OpaquePointer?>?) -> Int32
    public let create: Create
    public let start: Start
    public let status: Control
    public let stop: Control
    public let destroy: Control
    public let open: Open
    public let send: SurfaceRuntimeABI.Send
    public let recv: SurfaceRuntimeABI.Recv
    public let close: SurfaceRuntimeABI.Close

    public init(create: @escaping Create, start: @escaping Start, status: @escaping Control,
                stop: @escaping Control, destroy: @escaping Control, open: @escaping Open,
                send: @escaping SurfaceRuntimeABI.Send, recv: @escaping SurfaceRuntimeABI.Recv,
                close: @escaping SurfaceRuntimeABI.Close) {
        self.create = create; self.start = start; self.status = status
        self.stop = stop; self.destroy = destroy; self.open = open
        self.send = send; self.recv = recv; self.close = close
    }
}

/// Exclusive Swift ownership of one immutable native binding. This object and
/// ALL its transports must be used on the same serialized non-audio queue.
/// Binding/startup bytes are trusted host configuration, not consent or grants.
public final class EmbeddedRuntimeInstance {
    fileprivate let abi: SurfaceRuntimeInstanceABI
    private var handle: OpaquePointer?

    public init(abi: SurfaceRuntimeInstanceABI, bindingJSON: [UInt8]) throws {
        self.abi = abi
        var instance: OpaquePointer?
        let result = bindingJSON.withUnsafeBufferPointer { abi.create($0.baseAddress, $0.count, &instance) }
        guard result == 0, let instance else {
            if let instance { _ = abi.destroy(instance) }
            throw SurfaceFailure.protocolViolation("ABI instance create failed: \(result)")
        }
        handle = instance
    }

    deinit {
        // Transports retain this owner until AFTER native close. The raw handle
        // is never exported, so a conforming ABI cannot have live links here.
        if let handle { _ = abi.destroy(handle) }
    }

    public func start(configurationJSON: [UInt8]) throws {
        guard let handle else { throw SurfaceFailure.closed }
        let result = configurationJSON.withUnsafeBufferPointer { abi.start(handle, $0.baseAddress, $0.count) }
        guard result == 0 else { throw SurfaceFailure.protocolViolation("ABI instance start failed: \(result)") }
    }

    /// Native status: 0 running, 1 stopped, -2 failure. Does not consume ownership.
    public func status() throws -> Int32 {
        guard let handle else { throw SurfaceFailure.closed }
        return abi.status(handle)
    }

    /// false means busy: close this owner's links and retry. Ownership is retained.
    @discardableResult public func stop() throws -> Bool {
        guard let handle else { throw SurfaceFailure.closed }
        let result = abi.stop(handle)
        if result == 1 { return false }
        guard result == 0 else { throw SurfaceFailure.protocolViolation("ABI instance stop failed: \(result)") }
        return true
    }

    /// Only status 0 consumes the native owner; busy/error leaves it usable.
    @discardableResult public func destroy() throws -> Bool {
        guard let handle else { return true }
        let result = abi.destroy(handle)
        if result == 1 { return false }
        guard result == 0 else { throw SurfaceFailure.protocolViolation("ABI instance destroy failed: \(result)") }
        self.handle = nil
        return true
    }

    fileprivate func open(_ out: UnsafeMutablePointer<OpaquePointer?>) throws -> Int32 {
        guard let handle else { throw SurfaceFailure.closed }
        return abi.open(handle, 1, out)
    }
}

/// Caller serializes all operations on a non-audio control queue, including
/// close. The independent native off-switch must never wait on this queue.
/// Binding MUST be installed in the runtime before constructing this adapter.
public final class EmbeddedSurfaceTransport {
    private let sendLink: SurfaceRuntimeABI.Send
    private let recvLink: SurfaceRuntimeABI.Recv
    private let closeLink: SurfaceRuntimeABI.Close
    private var owner: EmbeddedRuntimeInstance?
    private var version: SurfaceTransportVersion
    private var handle: OpaquePointer?
    public init(abi: SurfaceRuntimeABI, contractProfile: SurfaceContractProfile = .surface01) throws {
        self.sendLink = abi.send; self.recvLink = abi.recv; self.closeLink = abi.close
        self.version = SurfaceTransportVersion(contractProfile)
        var link: OpaquePointer?
        let result = abi.open(1, &link)
        guard result == 0, let link else {
            // A failed open may still return an owned link. It never reaches
            // handle, so release it here rather than relying on deinit.
            if let link { abi.close(link) }
            throw SurfaceFailure.protocolViolation("ABI open failed: \(result)")
        }
        handle = link
    }
    /// Opens only on this immutable owner, retaining it until native link close.
    public init(instance: EmbeddedRuntimeInstance, contractProfile: SurfaceContractProfile = .surface01) throws {
        self.sendLink = instance.abi.send; self.recvLink = instance.abi.recv; self.closeLink = instance.abi.close
        self.owner = instance
        self.version = SurfaceTransportVersion(contractProfile)
        var link: OpaquePointer?
        let result = try instance.open(&link)
        guard result == 0, let link else {
            if let link { instance.abi.close(link) }
            throw SurfaceFailure.protocolViolation("ABI instance open failed: \(result)")
        }
        handle = link
    }
    deinit { close() }
    public func close() {
        if let link = handle { handle = nil; closeLink(link) }
        owner = nil // Release only AFTER native close.
    }
    /// false means would-block: the runtime copied nothing. Retry identical bytes.
    public func send(_ bytes: [UInt8]) throws -> Bool {
        guard let link = handle else { throw SurfaceFailure.closed }
        try version.validateOutgoing(bytes)
        let result = bytes.withUnsafeBufferPointer { sendLink(link, $0.baseAddress, $0.count) }
        switch result {
        case 0: return true
        case 1: return false
        default: close(); throw SurfaceFailure.protocolViolation("ABI send failed: \(result)")
        }
    }
    /// nil means would-block. Uses the size query without dequeue, followed by an
    /// exact-sized read; all returned bytes are copied to caller-owned storage.
    public func receive() throws -> [UInt8]? {
        guard let link = handle else { throw SurfaceFailure.closed }
        var count = 0
        let query = recvLink(link, nil, 0, &count)
        if query == 1, count == 0 { return nil }
        guard query == 2, count > 0, count <= SurfaceWire.maximumFrame else {
            close(); throw SurfaceFailure.protocolViolation("invalid ABI size query")
        }
        var bytes = [UInt8](repeating: 0, count: count)
        let capacity = count
        let result = bytes.withUnsafeMutableBufferPointer { recvLink(link, $0.baseAddress, capacity, &count) }
        guard result == 0, count == capacity else {
            close(); throw SurfaceFailure.protocolViolation("invalid ABI exact read")
        }
        do { try version.validateIncoming(bytes) }
        catch { close(); throw error }
        return bytes
    }
}

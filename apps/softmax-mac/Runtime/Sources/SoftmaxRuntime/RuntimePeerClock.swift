import Foundation

/// Startup metadata obtained by the trusted test/proof supervisor over its
/// existing SSH channel. Not a provider grant or remote runtime authentication.
#if COGLET_RUNTIME_TEST_HOOKS
public struct RuntimePeerClockSample: Sendable {
    public let peer: String
    public let instance: String
    public let logicalUS: UInt64
    public let beforeUS: UInt64
    public let afterUS: UInt64

    public init(peer: String, instance: String, logicalUS: UInt64, beforeUS: UInt64, afterUS: UInt64) {
        self.peer = peer; self.instance = instance; self.logicalUS = logicalUS
        self.beforeUS = beforeUS; self.afterUS = afterUS
    }

    /// Both brackets use THIS host's Darwin continuous clock. Offset is rounded
    /// down to the lower bound, so observation uncertainty cannot extend a
    /// transport deadline at the receiver. Native Work admission remains separate.
    func conservativeOffset(origin: RuntimeWorkClockMapping, now: UInt64) throws -> Int64 {
        guard !peer.isEmpty, !instance.isEmpty, instance.utf8.count <= 128,
              beforeUS >= origin.continuousUS, afterUS >= beforeUS,
              afterUS - beforeUS <= 500_000, now >= afterUS,
              now - origin.continuousUS <= 2_000_000,
              let receiver = Int64(exactly: logicalUS),
              let originAtEnd = Int64(exactly: try origin.runtime(at: afterUS)) else {
            throw HostFailure("Peer clock observation invalid or uncertain")
        }
        let (offset, overflow) = receiver.subtractingReportingOverflow(originAtEnd)
        guard !overflow else { throw HostFailure("Peer clock offset overflow") }
        return offset
    }
}
#endif

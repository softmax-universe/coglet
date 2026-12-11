import Darwin
import Foundation
import SoftmaxRuntime

/// Operator-owned SSH wrapper, invoked only in the explicitly opted-in proof.
/// The wrapper queries query_runtime_clock.py on the receiver; stdout is closed
/// metadata, never a WAL diagnostic. No implicit default host or shell command.
final class PeerClockSampler: @unchecked Sendable {
    private let lock = NSLock()
    private let executable: URL
    private let peer: String
    private let target: String
    private var instance: String?
    private var daemon: String?

    init(executable: URL, peer: String, target: String) throws {
        guard executable.path.hasPrefix("/"), executable.resolvingSymlinksInPath() == executable,
              FileManager.default.isExecutableFile(atPath: executable.path),
              peer.hasPrefix("hub:"), target.hasPrefix("coglet:") else {
            throw NSError(domain: "DailyLoopProof", code: 1)
        }
        try Self.validateWrapper(executable)
        self.executable = executable; self.peer = peer; self.target = target
    }

    static func validateWrapper(_ executable: URL) throws {
        let attributes = try FileManager.default.attributesOfItem(atPath: executable.path)
        guard attributes[.type] as? FileAttributeType == .typeRegular,
              (attributes[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
              let mode = attributes[.posixPermissions] as? NSNumber,
              mode.uint16Value & 0o022 == 0 else { throw ClockCommandError() }
        // Caller chooses a private directory; parent replacement is not allowed.
        let parent = try FileManager.default.attributesOfItem(atPath: executable.deletingLastPathComponent().path)
        guard (parent[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
              let permissions = parent[.posixPermissions] as? NSNumber,
              permissions.uint16Value & 0o022 == 0 else { throw ClockCommandError() }
    }

    private func continuousUS() throws -> UInt64 {
        var info = mach_timebase_info_data_t()
        guard mach_timebase_info(&info) == KERN_SUCCESS, info.numer > 0, info.denom > 0 else {
            throw NSError(domain: "DailyLoopProof", code: 1)
        }
        let value = mach_continuous_time().multipliedFullWidth(by: UInt64(info.numer))
        let divisor = UInt64(info.denom) * 1000
        guard value.high < divisor else { throw NSError(domain: "DailyLoopProof", code: 1) }
        return divisor.dividingFullWidth(value).quotient
    }

    func sample() throws -> RuntimePeerClockSample {
        lock.lock(); defer { lock.unlock() }
        try Self.validateWrapper(executable)
        let before = try continuousUS()
        let data = try runClockCommand(executable)
        let after = try continuousUS()
        let fields: Set<String> = ["version", "ok", "challenge", "daemon_instance", "runtime_id", "instance", "anchor", "logical_us", "continuous_us"]
        guard data.count <= 8192,
              let value = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              Set(value.keys) == fields, value["runtime_id"] as? String == target,
              value["ok"] as? Bool == true, value["version"] as? Int == 2,
              let current = value["instance"] as? String, !current.isEmpty,
              let currentDaemon = value["daemon_instance"] as? String, !currentDaemon.isEmpty,
              let logical = value["logical_us"] as? NSNumber,
              CFGetTypeID(logical) != CFBooleanGetTypeID(), !CFNumberIsFloatType(logical as CFNumber), logical.doubleValue >= 0,
              instance == nil || instance == current,
              daemon == nil || daemon == currentDaemon else {
            throw NSError(domain: "DailyLoopProof", code: 3)
        }
        // Pin receiver across local helper restart; changed receiver means STOP,
        // not silently remapping an entered/uncertain remote Work lifetime.
        instance = current; daemon = currentDaemon
        return RuntimePeerClockSample(peer: peer, instance: current, logicalUS: logical.uint64Value,
                                      beforeUS: before, afterUS: after)
    }
}
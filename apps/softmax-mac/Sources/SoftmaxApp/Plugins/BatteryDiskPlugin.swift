import Foundation
import IOKit.ps
import SoftmaxCore

/// Reads the battery from IOKit's power sources and the startup disk from its URL resource values.
/// Both are public and need no permission or entitlement.
@MainActor final class SystemBatteryDiskReader: BatteryDiskReading {
    func read() async -> BatteryDiskStatus {
        // macOS may work out purgeable space first, so this stays off the main actor.
        await Task.detached {
            BatteryDiskStatus(battery: Self.battery(from: Self.powerSources()), disk: Self.startupDisk())
        }.value
    }

    /// One description per power source. Nil when macOS does not answer.
    nonisolated static func powerSources() -> [[String: Any]]? {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let list = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else { return nil }
        var sources: [[String: Any]] = []
        for source in list {
            guard let description = IOPSGetPowerSourceDescription(info, source)?.takeUnretainedValue()
                    as? [String: Any] else { return nil }
            sources.append(description)
        }
        return sources
    }

    /// Only the Mac's own battery counts: a UPS is a power source too.
    nonisolated static func battery(from sources: [[String: Any]]?) -> BatteryReading {
        guard let sources else { return .unreadable }
        guard let source = sources.first(where: {
            $0[kIOPSTypeKey] as? String == kIOPSInternalBatteryType && $0[kIOPSIsPresentKey] as? Bool != false
        }) else { return .noBattery }
        var percent: Int?
        if let current = source[kIOPSCurrentCapacityKey] as? Int, let full = source[kIOPSMaxCapacityKey] as? Int, full > 0 {
            percent = min(100, max(0, Int((Double(current) / Double(full) * 100).rounded())))
        }
        let state = source[kIOPSPowerSourceStateKey] as? String
        let onMains: Bool? = state == kIOPSACPowerValue ? true : state == kIOPSBatteryPowerValue ? false : nil
        return .battery(BatteryState(
            percent: percent, charging: source[kIOPSIsChargingKey] as? Bool, onMains: onMains,
            minutesToEmpty: source[kIOPSTimeToEmptyKey] as? Int,
            minutesToFull: source[kIOPSTimeToFullChargeKey] as? Int))
    }

    /// Free space counts what macOS can clear for the person, as Finder does.
    nonisolated static func startupDisk() -> DiskSpace? {
        let keys: Set<URLResourceKey> = [
            .volumeTotalCapacityKey, .volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey
        ]
        guard let values = try? URL(fileURLWithPath: "/").resourceValues(forKeys: keys),
              let total = values.volumeTotalCapacity, total > 0 else { return nil }
        // The first is 0 where the volume cannot clear anything.
        let important = values.volumeAvailableCapacityForImportantUsage ?? 0
        guard let free = important > 0 ? important : values.volumeAvailableCapacity.map(Int64.init) else { return nil }
        return DiskSpace(free: free, total: Int64(total))
    }
}

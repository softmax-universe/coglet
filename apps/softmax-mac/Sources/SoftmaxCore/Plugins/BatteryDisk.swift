import Foundation

/// The internal battery. Nil is a value macOS did not give.
public struct BatteryState: Equatable, Sendable {
    public let percent: Int?
    public let charging: Bool?
    public let onMains: Bool?
    /// Minutes of use left on battery.
    public let minutesToEmpty: Int?
    /// Minutes until a charging battery is full.
    public let minutesToFull: Int?
    public init(percent: Int?, charging: Bool?, onMains: Bool?, minutesToEmpty: Int? = nil, minutesToFull: Int? = nil) {
        self.percent = percent; self.charging = charging; self.onMains = onMains
        self.minutesToEmpty = minutesToEmpty; self.minutesToFull = minutesToFull
    }
}

public enum BatteryReading: Equatable, Sendable {
    case battery(BatteryState)
    /// A Mac without a battery of its own.
    case noBattery
    case unreadable
}

/// Space on the startup disk, in bytes.
public struct DiskSpace: Equatable, Sendable {
    public let free: Int64
    public let total: Int64
    public init(free: Int64, total: Int64) { self.free = free; self.total = total }
}

public struct BatteryDiskStatus: Equatable, Sendable {
    public let battery: BatteryReading
    /// Nil when macOS did not say.
    public let disk: DiskSpace?
    public init(battery: BatteryReading, disk: DiskSpace?) { self.battery = battery; self.disk = disk }
}

/// Seam over the system. The IOKit binding lives only in the app target.
@MainActor public protocol BatteryDiskReading: AnyObject {
    func read() async -> BatteryDiskStatus
}

/// The answer of the `system.battery_disk` agent tool: numbers and switches only, never a name,
/// path or serial number.
enum BatteryDiskAnswer {
    static func answer(_ status: BatteryDiskStatus) -> [String: Any] {
        var result: [String: Any] = [:]
        var unreadable: [String] = []
        switch status.battery {
        case .battery(let battery):
            if let percent = battery.percent { result["battery_percent"] = percent } else { unreadable.append("battery_percent") }
            if let charging = battery.charging { result["charging"] = charging }
            if let onMains = battery.onMains { result["on_mains"] = onMains }
            // macOS gives -1 while it is still estimating, and 0 where a time does not apply.
            if battery.onMains == false, let minutes = battery.minutesToEmpty, minutes > 0 { result["minutes_left"] = minutes }
            if battery.charging == true, let minutes = battery.minutesToFull, minutes > 0 { result["minutes_to_full"] = minutes }
        case .noBattery: break
        case .unreadable: unreadable.append("battery")
        }
        if let disk = status.disk {
            result["disk_free_bytes"] = disk.free
            result["disk_total_bytes"] = disk.total
        } else {
            unreadable.append("disk")
        }
        if result.isEmpty { return ["error": "Unavailable"] }
        if !unreadable.isEmpty { result["unreadable"] = unreadable }
        return result
    }
}

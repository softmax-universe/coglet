import IOKit.ps
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class BatteryDiskReaderTests: XCTestCase {
    private let internalBattery: [String: Any] = [
        kIOPSTypeKey: kIOPSInternalBatteryType, kIOPSIsPresentKey: true,
        kIOPSCurrentCapacityKey: 57, kIOPSMaxCapacityKey: 100,
        kIOPSPowerSourceStateKey: kIOPSACPowerValue, kIOPSIsChargingKey: true,
        kIOPSTimeToEmptyKey: 0, kIOPSTimeToFullChargeKey: 35
    ]

    func testPowerSourceDescriptions() {
        XCTAssertEqual(SystemBatteryDiskReader.battery(from: [internalBattery]), .battery(BatteryState(
            percent: 57, charging: true, onMains: true, minutesToEmpty: 0, minutesToFull: 35)))
        XCTAssertEqual(SystemBatteryDiskReader.battery(from: [[kIOPSTypeKey: kIOPSInternalBatteryType]]),
                       .battery(BatteryState(percent: nil, charging: nil, onMains: nil)))
        XCTAssertEqual(SystemBatteryDiskReader.battery(from: []), .noBattery)
        XCTAssertEqual(SystemBatteryDiskReader.battery(from: [[kIOPSTypeKey: kIOPSUPSType]]), .noBattery)
        XCTAssertEqual(SystemBatteryDiskReader.battery(from: nil), .unreadable)
    }

    func testThisMacAnswersForItsStartupDisk() async throws {
        let status = await SystemBatteryDiskReader().read()
        let disk = try XCTUnwrap(status.disk)
        XCTAssertGreaterThan(disk.total, 0)
        XCTAssertTrue((0...disk.total).contains(disk.free))
    }
}

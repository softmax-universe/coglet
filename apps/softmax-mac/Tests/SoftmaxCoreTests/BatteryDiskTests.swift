import XCTest
@testable import SoftmaxCore

@MainActor final class FakeBatteryDisk: BatteryDiskReading {
    var status = BatteryDiskStatus(
        battery: .battery(BatteryState(percent: 57, charging: false, onMains: false, minutesToEmpty: 190, minutesToFull: 0)),
        disk: DiskSpace(free: 120_000_000_000, total: 500_000_000_000))
    private(set) var reads = 0
    func read() async -> BatteryDiskStatus { reads += 1; return status }
}

@MainActor final class BatteryDiskTests: XCTestCase {
    private let disk = DiskSpace(free: 1, total: 2)

    private func answer(_ battery: BatteryReading, disk: DiskSpace?) -> [String: Any] {
        BatteryDiskAnswer.answer(BatteryDiskStatus(battery: battery, disk: disk))
    }

    private func perform(_ reader: FakeBatteryDisk, _ args: [String: Any] = [:]) async throws -> [String: Any] {
        let set = SystemVolumeCore(controller: FakeVolume(), batteryDisk: reader).toolSet
        let tool = try XCTUnwrap(set.tools.first { $0.name == SystemVolumeCore.batteryDiskTool })
        XCTAssertEqual(set.pluginID, SystemVolumeCore.pluginID)
        XCTAssertTrue(tool.properties.isEmpty)
        XCTAssertLessThanOrEqual(tool.description.utf8.count, 512, "the planner clips a longer one")
        return try await tool.perform(args)
    }

    func testALaptopOnBattery() async throws {
        let result = try await perform(FakeBatteryDisk())
        XCTAssertEqual(Set(result.keys), ["battery_percent", "charging", "on_mains", "minutes_left",
                                          "disk_free_bytes", "disk_total_bytes"])
        XCTAssertEqual(result["battery_percent"] as? Int, 57)
        XCTAssertEqual(result["charging"] as? Bool, false)
        XCTAssertEqual(result["on_mains"] as? Bool, false)
        XCTAssertEqual(result["minutes_left"] as? Int, 190)
        XCTAssertEqual(result["disk_free_bytes"] as? Int64, 120_000_000_000)
        XCTAssertEqual(result["disk_total_bytes"] as? Int64, 500_000_000_000)
    }

    func testMinutesAreLeftOutWhenTheyDoNotApplyOrAreUnknown() {
        let charging = answer(.battery(BatteryState(percent: 80, charging: true, onMains: true,
                                                    minutesToEmpty: 0, minutesToFull: 35)), disk: disk)
        XCTAssertEqual(charging["minutes_to_full"] as? Int, 35)
        XCTAssertNil(charging["minutes_left"])
        for minutes in [-1, 0] {
            let estimating = answer(.battery(BatteryState(percent: 80, charging: false, onMains: false,
                                                          minutesToEmpty: minutes, minutesToFull: minutes)), disk: disk)
            XCTAssertNil(estimating["minutes_left"])
            XCTAssertNil(estimating["minutes_to_full"])
        }
    }

    func testADesktopHasNoBatteryFields() {
        let result = answer(.noBattery, disk: disk)
        XCTAssertEqual(Set(result.keys), ["disk_free_bytes", "disk_total_bytes"])
    }

    func testUnreadableValuesAreNamedAndNothingIsGuessed() {
        let noBattery = answer(.unreadable, disk: disk)
        XCTAssertEqual(Set(noBattery.keys), ["disk_free_bytes", "disk_total_bytes", "unreadable"])
        XCTAssertEqual(noBattery["unreadable"] as? [String], ["battery"])
        let partial = answer(.battery(BatteryState(percent: nil, charging: nil, onMains: true)), disk: nil)
        XCTAssertEqual(Set(partial.keys), ["on_mains", "unreadable"])
        XCTAssertEqual(partial["unreadable"] as? [String], ["battery_percent", "disk"])
        for battery in [BatteryReading.unreadable, .noBattery] {
            XCTAssertEqual(answer(battery, disk: nil)["error"] as? String, "Unavailable")
        }
    }

    func testArgumentsAreRefusedBeforeReading() async {
        let reader = FakeBatteryDisk()
        do {
            _ = try await perform(reader, ["path": "/"])
            XCTFail("arguments must be refused")
        } catch {}
        XCTAssertEqual(reader.reads, 0)
    }
}

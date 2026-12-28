import AudioToolbox
import CoreAudio
import SoftmaxCore
import XCTest
@testable import Softmax

/// Models HAL properties independently of their values: fixed outputs can report
/// normal numbers and booleans even though the controls are absent or read-only.
@MainActor private final class VolumeDeviceFixture: SystemVolumeDevice {
    var volumeSettable = true
    var muteSettable = true
    var output: AudioObjectID? = 17
    var outputLevel: Float32 = 0.4
    var outputMute: UInt32 = 0
    var writes: [String] = []
    var devices: [AudioObjectID] = []
    var failWrites = false
    func defaultOutput() -> AudioObjectID? { output }
    func isSettable(_ device: AudioObjectID, _ selector: AudioObjectPropertySelector) -> Bool {
        devices.append(device)
        return selector == kAudioDevicePropertyMute ? muteSettable : volumeSettable
    }
    func level(_ device: AudioObjectID) -> Float32? { devices.append(device); return outputLevel }
    func muted(_ device: AudioObjectID) -> UInt32? { devices.append(device); return outputMute }
    func setLevel(_ device: AudioObjectID, _ value: Float32) -> Bool {
        devices.append(device); writes.append("level")
        guard !failWrites else { return false }
        outputLevel = value
        // A new default must not redirect the rest of this call to another output.
        output = 99
        return true
    }
    func setMuted(_ device: AudioObjectID, _ value: UInt32) -> Bool {
        devices.append(device); writes.append("mute")
        guard !failWrites else { return false }
        outputMute = value
        return true
    }
}

@MainActor final class SystemVolumeControllerTests: XCTestCase {
    func testReadAndCombinedChangeUseTheCapturedDeviceAndActualResult() async {
        let device = VolumeDeviceFixture(), controller = SystemVolumeController(device: device)
        let read = await controller.run(VolumeChange(), within: .seconds(1))
        XCTAssertEqual(read, .settings(VolumeSettings(level: 40, muted: false)))
        XCTAssertTrue(device.writes.isEmpty)
        let changed = await controller.run(VolumeChange(level: 30, muted: true), within: .seconds(1))
        XCTAssertEqual(changed, .settings(VolumeSettings(level: 30, muted: true)))
        XCTAssertEqual(device.writes, ["level", "mute"])
        XCTAssertTrue(device.devices.allSatisfy { $0 == 17 })
    }

    func testFixedVolumeWithOrdinaryValuesNeverReachesEitherSetter() async {
        let device = VolumeDeviceFixture(), controller = SystemVolumeController(device: device)
        device.volumeSettable = false
        for change in [VolumeChange(), VolumeChange(level: 20), VolumeChange(level: 20, muted: true)] {
            let result = await controller.run(change, within: .seconds(1))
            XCTAssertEqual(result, .noVolumeControl)
            XCTAssertTrue(device.writes.isEmpty)
            XCTAssertEqual(device.outputLevel, 0.4)
            XCTAssertEqual(device.outputMute, 0)
        }
    }

    func testUnsupportedMuteDoesNotPartiallySetLevel() async {
        let device = VolumeDeviceFixture(), controller = SystemVolumeController(device: device)
        device.muteSettable = false
        for change in [VolumeChange(muted: true), VolumeChange(level: 20, muted: true)] {
            let result = await controller.run(change, within: .seconds(1))
            XCTAssertEqual(result, .noVolumeControl)
            XCTAssertTrue(device.writes.isEmpty)
        }
    }

    func testMissingOutputAndFailedSetterAreNotSuccess() async {
        let device = VolumeDeviceFixture(), controller = SystemVolumeController(device: device)
        device.output = nil
        let missing = await controller.run(VolumeChange(), within: .seconds(1))
        XCTAssertEqual(missing, .failed)
        device.output = 17; device.failWrites = true
        let failed = await controller.run(VolumeChange(level: 20, muted: true), within: .seconds(1))
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(device.writes, ["level"])
    }

    /// Native, read-only qualification of the production HAL binding. Hosted Macs may
    /// expose no controllable output; that must be a refusal rather than fabricated state.
    func testThisMacReadsOrExplicitlyRefusesItsOutput() async {
        let device = HALSystemVolumeDevice()
        let result = await SystemVolumeController(device: device).run(VolumeChange(), within: .seconds(1))
        guard let output = device.defaultOutput() else {
            XCTAssertEqual(result, .failed)
            return
        }
        if !device.isSettable(output, kAudioHardwareServiceDeviceProperty_VirtualMainVolume) {
            XCTAssertEqual(result, .noVolumeControl)
        } else {
            guard case .settings(let settings) = result else { return XCTFail("\(result)") }
            XCTAssertNotNil(settings.level)
        }
    }
}

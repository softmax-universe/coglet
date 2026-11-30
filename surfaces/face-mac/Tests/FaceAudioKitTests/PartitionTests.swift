import Testing
import AVFoundation
import CAudioRing
@testable import FaceAudioKit

// Identical absolute-index PCM, not a phase restarted at each callback. The
// trailing quiet interval keeps converter drain latency out of the comparison.
private func partitionedCapture(rate: Double, channels: AVAudioChannelCount,
                                schedule: [Int], throughTap: Bool) throws -> [Int16] {
    let format = try #require(AVAudioFormat(standardFormatWithSampleRate: rate, channels: channels))
    let converter = try CaptureConverter(format: format)
    let queue = try PCMQueue(capacity: 24000)
    let tap = try AudioCallbacks.tap(capture: queue, format: format)
    let total = Int(rate * 0.75)
    var start = 0, part = 0
    var result: [Int16] = []
    while start < total {
        let count = min(schedule[part % schedule.count], total - start)
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)))
        buffer.frameLength = AVAudioFrameCount(count)
        for channel in 0..<Int(channels) {
            for i in 0..<count {
                let t = Double(start + i) / rate
                // First burst, gap, and different-frequency burst catch missing,
                // repeated and zeroed interior segments that DC tests cannot.
                let active = (t >= 0.05 && t < 0.30) || (t >= 0.35 && t < 0.60)
                let frequency = t < 0.30 ? 1000.0 : 1800.0
                buffer.floatChannelData![channel][i] = active ? Float(0.4 * sin(2 * .pi * frequency * t)) : 0
            }
        }
        if throughTap {
            tap(buffer, AVAudioTime(sampleTime: AVAudioFramePosition(start), atRate: rate))
            #expect(!fa_failed(queue.raw))
            var drained = [Int16](repeating: 0, count: 24000)
            let n = drained.withUnsafeMutableBufferPointer { fa_read(queue.raw, $0.baseAddress, $0.count) }
            result.append(contentsOf: drained.prefix(n))
        } else {
            // The converter reuses output storage: copy before the next call.
            result.append(contentsOf: try converter.convert(buffer))
        }
        start += count; part += 1
    }
    return result
}

@Test func captureConversionAndProductionTapPreserveInteriorAcrossPartitions() throws {
    for rate in [24000.0, 44100.0, 48000.0, 96000.0, 192000.0] {
        for channels: AVAudioChannelCount in [1, 2] {
            let reference = try partitionedCapture(rate: rate, channels: channels, schedule: [16384], throughTap: false)
            var schedules = [[1024], [511], [127], [1, 17, 1024, 3, 511, 127]]
            if rate == 24000 { schedules.append([1]) }
            for schedule in schedules {
                let converted = try partitionedCapture(rate: rate, channels: channels, schedule: schedule, throughTap: false)
                let tapped = try partitionedCapture(rate: rate, channels: channels, schedule: schedule, throughTap: true)
                #expect(converted == tapped, "tap differs: rate=\(rate), channels=\(channels), schedule=\(schedule)")
                // Fixed sample-index window, no time shifting or normalization.
                let end = 15600 // 650 ms: includes both complete bursts, excludes drain tail.
                #expect(reference.count >= end && converted.count >= end)
                if reference.count >= end && converted.count >= end {
                    let difference = zip(reference.prefix(end), converted.prefix(end)).map { abs(Int($0) - Int($1)) }.max() ?? 0
                    #expect(difference <= 1, "partition difference=\(difference), rate=\(rate), channels=\(channels), schedule=\(schedule)")
                }
            }
        }
    }
}

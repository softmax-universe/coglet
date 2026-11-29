import Testing
import AVFoundation
import CoreAudio
@testable import FaceAudioKit

private final class DeviceProperties {
    var resolved: AudioDeviceID = 79
    var bytes = UInt32(MemoryLayout<AudioDeviceID>.size)
    var lookupStatus: OSStatus = noErr
    var streamStatus: OSStatus = noErr
    var streams: UInt32 = 8
    var reads = 0
    var scopes: [AudioObjectPropertyScope] = []
    func reader(_ object: AudioObjectID, _ a: inout AudioObjectPropertyAddress,
                _ qsize: UInt32, _ qualifier: UnsafeRawPointer?, _ size: inout UInt32,
                _ data: UnsafeMutableRawPointer) -> OSStatus {
        reads += 1
        #expect(object == kAudioObjectSystemObject)
        #expect(a.mSelector == kAudioHardwarePropertyTranslateUIDToDevice)
        #expect(a.mScope == kAudioObjectPropertyScopeGlobal)
        #expect(a.mElement == kAudioObjectPropertyElementMain)
        #expect(qsize == UInt32(MemoryLayout<CFString>.size))
        #expect(qualifier!.assumingMemoryBound(to: CFString.self).pointee as String == "target-uid")
        #expect(size == UInt32(MemoryLayout<AudioDeviceID>.size))
        data.assumingMemoryBound(to: AudioDeviceID.self).pointee = resolved
        size = bytes
        return lookupStatus
    }
    func sizer(_ object: AudioObjectID, _ a: inout AudioObjectPropertyAddress,
               _ qsize: UInt32, _ qualifier: UnsafeRawPointer?, _ size: inout UInt32) -> OSStatus {
        #expect(object == resolved)
        #expect(a.mSelector == kAudioDevicePropertyStreams)
        #expect(a.mElement == kAudioObjectPropertyElementMain)
        #expect(qsize == 0 && qualifier == nil)
        scopes.append(a.mScope); size = streams
        return streamStatus
    }
    func resolve(input: Bool = false) throws -> AudioDeviceID {
        try AudioDevices.resolve("target-uid", input: input, read: reader, size: sizer)
    }
}

@Test func exactUIDTranslationDoesNotEnumerateUnrelatedDevices() throws {
    let p = DeviceProperties()
    #expect(try p.resolve() == 79)
    #expect(p.reads == 1)
    #expect(p.scopes == [kAudioDevicePropertyScopeOutput])
    #expect(try p.resolve(input: true) == 79)
    #expect(p.scopes.last == kAudioDevicePropertyScopeInput)
}
@Test func missingUIDFailsClosedWithoutStreamQuery() {
    let p = DeviceProperties(); p.resolved = kAudioObjectUnknown
    #expect(throws: (any Error).self) { try p.resolve() }
    #expect(p.reads == 1 && p.scopes.isEmpty)
}
@Test func malformedTranslationFailsClosed() {
    let p = DeviceProperties(); p.bytes = 0
    #expect(throws: (any Error).self) { try p.resolve() }
    #expect(p.scopes.isEmpty)
}
@Test func failedTranslationIsNotRetriedOrDefaulted() {
    let p = DeviceProperties(); p.lookupStatus = 1852797029
    #expect(throws: (any Error).self) { try p.resolve() }
    #expect(p.reads == 1 && p.scopes.isEmpty)
}
@Test func wrongDirectionFailsClosed() {
    let p = DeviceProperties(); p.streams = 0
    #expect(throws: (any Error).self) { try p.resolve(input: true) }
    #expect(p.scopes == [kAudioDevicePropertyScopeInput])
}
@Test func targetDisappearanceFailsClosed() {
    let p = DeviceProperties(); p.streamStatus = 1852797029
    #expect(throws: (any Error).self) { try p.resolve() }
    #expect(p.reads == 1 && p.scopes.count == 1)
}

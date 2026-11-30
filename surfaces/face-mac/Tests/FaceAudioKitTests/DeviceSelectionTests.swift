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
@Test func defaultInputValidationReadsWithoutSelectingDevice() throws {
    var reads = 0
    try AudioDevices.requireDefaultInput(94, uid: "expected-input", read: { object, a, qualifierSize, qualifier, bytes, data in
        reads += 1
        #expect(object == kAudioObjectSystemObject)
        #expect(a.mSelector == kAudioHardwarePropertyDefaultInputDevice)
        #expect(a.mScope == kAudioObjectPropertyScopeGlobal)
        #expect(a.mElement == kAudioObjectPropertyElementMain)
        #expect(qualifierSize == 0 && qualifier == nil && bytes == 4)
        data.assumingMemoryBound(to: AudioDeviceID.self).pointee = 94
        return noErr
    })
    #expect(reads == 1)
}
@Test func defaultInputValidationRejectsChangedUnknownAndMalformedRoute() {
    let invalid: [(AudioDeviceID, UInt32)] = [(73, 4), (0, 4), (94, 0)]
    for (id, size) in invalid {
        #expect(throws: (any Error).self) {
            try AudioDevices.requireDefaultInput(94, uid: "expected-input", read: { _, _, _, _, bytes, data in
                bytes = size; data.assumingMemoryBound(to: AudioDeviceID.self).pointee = id
                return noErr
            })
        }
    }
}
@Test func defaultInputValidationPreservesReadErrorWithoutRetry() {
    var reads = 0
    do {
        try AudioDevices.requireDefaultInput(94, uid: "expected-input", read: { _, _, _, _, _, _ in
            reads += 1; return -50
        })
        Issue.record("failed default read must throw")
    } catch let error as DeviceSelectionError {
        #expect(error.status == -50)
        #expect(error.operation == "read default input device")
        #expect(error.uid == "expected-input")
    } catch { Issue.record("wrong error: \(error)") }
    #expect(reads == 1)
}
@Test func deviceSetterSuccessDoesNotReadDiagnosticOrRetry() throws {
    var writes = 0
    try AudioDevices.setDevice(79, uid: "target-uid", input: false, running: false,
        write: { id, bytes in
            #expect(id == 79 && bytes == 4); writes += 1; return noErr
        }, read: { _, _ in Issue.record("success must not inspect diagnostics"); return -1 })
    #expect(writes == 1)
}
@Test func deviceSetterFailurePreservesStatusAndInspectsActualRoute() {
    var writes = 0, reads = 0
    do {
        try AudioDevices.setDevice(79, uid: "target-uid", input: false, running: false,
            write: { _, _ in writes += 1; return 1852797029 },
            read: { id, bytes in
                reads += 1; #expect(bytes == 4); id = 73; return noErr
            })
        Issue.record("failed setter must throw")
    } catch let error as DeviceSelectionError {
        #expect(error.status == 1852797029)
        #expect(error.operation == "set output device")
        #expect(error.uid == "target-uid")
        #expect(error.description.contains("requested=79 current=73"))
        #expect(error.description.contains("running=false"))
    } catch { Issue.record("wrong error: \(error)") }
    #expect(writes == 1 && reads == 1)
}
@Test func diagnosticReadFailureOrMalformedValueCannotMaskSetterFailure() {
    for failedRead in [true, false] {
        do {
            try AudioDevices.setDevice(79, uid: "target-uid", input: true, running: false,
                write: { _, _ in 1852797029 }, read: { id, bytes in
                    id = 79; bytes = 0; return failedRead ? -50 : noErr
                })
            Issue.record("failed setter must throw")
        } catch let error as DeviceSelectionError {
            #expect(error.status == 1852797029)
            #expect(error.operation == "set input device")
            #expect(error.description.contains("current=unknown"))
        } catch { Issue.record("wrong error: \(error)") }
    }
}
@Test func illegalOperationWithVerifiedRequestedRouteIsAcceptedAndRecorded() throws {
    var writes = 0, reads = 0
    try AudioDevices.setDevice(79, uid: "target-uid-nope", input: false, running: false,
        write: { _, _ in writes += 1; return 1852797029 },
        read: { id, bytes in reads += 1; id = 79; bytes = 4; return noErr })
    #expect(writes == 1 && reads == 1)
    // Tests run in parallel; match this test's unique UID rather than counts;
    // snapshot() avoids racing another test's drain.
    let recorded = RouteSetterRecoveries.snapshot().filter { $0.contains("[target-uid-nope]") }
    #expect(recorded == ["set output device [target-uid-nope]: OSStatus 1852797029 route_verified requested=79 current=79 running=false"])
}
@Test func otherSetterStatusIsNotAcceptedEvenWhenRouteMatches() {
    do {
        try AudioDevices.setDevice(79, uid: "target-uid-other", input: false, running: false,
            write: { _, _ in -10851 }, read: { id, bytes in id = 79; bytes = 4; return noErr })
        Issue.record("non-'nope' setter failure must throw")
    } catch let error as DeviceSelectionError {
        #expect(error.status == -10851)
        #expect(error.description.contains("requested=79 current=79"))
    } catch { Issue.record("wrong error: \(error)") }
    #expect(!RouteSetterRecoveries.snapshot().contains { $0.contains("[target-uid-other]") })
}
@Test func illegalOperationOnInputIsNotAcceptedEvenWhenRouteMatches() {
    do {
        try AudioDevices.setDevice(94, uid: "target-uid-input", input: true, running: false,
            write: { _, _ in 1852797029 }, read: { id, bytes in id = 94; bytes = 4; return noErr })
        Issue.record("input setter failure must throw")
    } catch let error as DeviceSelectionError {
        #expect(error.status == 1852797029)
        #expect(error.operation == "set input device")
    } catch { Issue.record("wrong error: \(error)") }
    #expect(!RouteSetterRecoveries.snapshot().contains { $0.contains("[target-uid-input]") })
}

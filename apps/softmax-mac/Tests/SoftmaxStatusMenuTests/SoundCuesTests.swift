import AppKit
import XCTest
@testable import Softmax

@MainActor
final class SoundCuesTests: XCTestCase {
    func testPlaySoundCuesSwitchSilencesStartSubmitErrorAndDrawing() {
        var enabled = false
        var played: [NSSound] = []
        let cues = SoundCues(soundCuesEnabled: { enabled }, output: { played.append($0) })
        let switched: [SoundCues.Cue] = [.start, .submit, .error, .drawing]

        for cue in switched { cues.play(cue) }
        XCTAssertTrue(played.isEmpty)

        enabled = true
        for cue in switched { cues.play(cue) }
        XCTAssertEqual(played.count, switched.count)
    }
}

import AppKit
import SwiftUI
import SoftmaxCore
import FaceMac
import BabybearFace

/// A presentation projection only. Playback receipts and expression expiry stay
/// with FaceHost/FaceDriver; no procedural level is used for a quiet speaker.
struct BabybearPresentation {
    let expression: String
    let animationSequence: Int
    let mode: FloatingBearMode
    let level: Double
    let mouth: Double
    let intensity: Double
    /// What a bundled bear does: listening, speaking and waiting come before any mood.
    let activity: String

    @MainActor func floatingBear(freezeMotion: Bool = false, reduceMotion: Bool = false) -> FloatingBear {
        var bear = FloatingBear(expression: expression, mouth: mouth,
            mode: mode, level: level, renderer: freezeMotion ? .plush : .automatic,
            still: freezeMotion || reduceMotion ? 0.5 : nil, bars: 5)
        bear.intensity = intensity
        bear.animationSequence = animationSequence
        return bear
    }

    @MainActor init(driver: any FaceDriver, routerInjured: Bool = false) {
        driver.tick()
        var expression = driver.state.label.lowercased()
        if driver.behaviour != "neutral" {
            expression = BearBehaviour.resolve(driver.behaviour, available: Set(BearFaceData.load().keys.filter { !$0.hasPrefix("_") }))
        }
        // Offline Babybear is visibly injured; connecting heals it straight back to "idle".
        let injured = routerInjured && driver.state == .idle
        self.expression = injured ? "disconnected" : expression
        switch driver.state {
        case .idle: mode = injured ? .dead : .quiet; level = 0; mouth = 0
        case .thinking: mode = .think; level = 0; mouth = 0
        case .listening(let input): mode = .mic; level = FloatingBearStyle.level(input); mouth = 0
        case .speaking(let output):
            mode = .reply; level = FloatingBearStyle.level(output); mouth = FloatingBearStyle.level(output)
        }
<<<<<<< ac1e16a9cdffa523d572b4c3b21ea9e6ebd4830d
        animationSequence = driver.animationSequence
        intensity = driver.behaviour == "neutral" ? 1 : driver.intensity
=======
        switch driver.state {
        case .idle: activity = self.expression
        case .thinking: activity = "thinking"
        case .listening: activity = "listening"
        case .speaking: activity = "speaking"
        }
        // Preserve the existing contract's continuous happy/concerned intensity.
        switch driver.expression {
        case .happy, .concerned: intensity = driver.intensity
        default: intensity = 1
        }
>>>>>>> b9b2104045a7bb52298c038e4dd53a49a9f3567c
    }
}

/// Drawing-only host: the native button retains mouse, drag and AX ownership.
final class BabybearCanvas<Content: View>: NSHostingView<Content> {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    // This host is a fixed-size drawing child of a native control. SwiftUI's
    // deferred constraint invalidation must not bubble into the owning window;
    // on macOS 26 that can trigger an unbounded window-layout pass cycle.
    override var needsUpdateConstraints: Bool {
        get { false }
        set {}
    }
}

struct BabybearPresence: View {
    @ObservedObject var host: FaceHost
    @Environment(\.softmaxFreezeMotion) private var freezeMotion
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var visible: Bool

    var body: some View {
        let state = BabybearPresentation(driver: host.driver, routerInjured: host.routerInjured)
<<<<<<< ac1e16a9cdffa523d572b4c3b21ea9e6ebd4830d
        let bear = state.floatingBear(freezeMotion: freezeMotion, reduceMotion: reduceMotion)
        return BearAvatarView(looks: host.looks, behaviour: state.expression, intensity: state.intensity,
=======
        var bear = FloatingBear(expression: state.expression, mouth: state.mouth,
            mode: state.mode, level: state.level, renderer: freezeMotion ? .plush : .automatic,
            still: freezeMotion || reduceMotion ? 0.5 : nil, bars: 5)
        bear.intensity = state.intensity
        let cues = host.voiceCues
        return BearAvatarView(looks: host.looks, behaviour: state.activity, intensity: state.intensity,
>>>>>>> b9b2104045a7bb52298c038e4dd53a49a9f3567c
                              mouth: state.mouth, mode: state.mode, level: state.level,
                              still: freezeMotion || reduceMotion, visible: visible) { bear }
            .environment(\.bearVoicePose, BearVoicePose(
                shape: state.mode == .reply ? cues.shape.rawValue : "closed",
                level: cues.level, emphasis: cues.emphasis,
                listening: state.mode == .mic ? state.level : 0,
                speaking: state.mode == .reply, calm: freezeMotion || reduceMotion))
            .environment(\.faceSceneVisible, visible)
            .overlay(alignment: .bottom) {
                if let status = host.voiceStatus {
                    Text(status).font(.caption2).multilineTextAlignment(.center)
                        .padding(4).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 6))
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(host.presenceBadge.map { "Babybear, present in \($0.label), \(host.voiceStatus ?? host.driver.state.label)" } ?? "Babybear, \(host.voiceStatus ?? host.driver.state.label)")
    }
}

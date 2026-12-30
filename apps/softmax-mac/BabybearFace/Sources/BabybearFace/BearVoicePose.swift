import SwiftUI

/// Drawing-only projection of acoustic values; no dependency on an audio engine.
public struct BearVoicePose: Equatable {
    public var shape: String
    public var level: Double
    public var emphasis: Double
    public var listening: Double
    public var speaking: Bool
    public var calm: Bool
    public init(shape: String = "closed", level: Double = 0, emphasis: Double = 0,
                listening: Double = 0, speaking: Bool = false, calm: Bool = false) {
        self.shape = shape; self.level = level; self.emphasis = emphasis
        self.listening = listening; self.speaking = speaking; self.calm = calm
    }
    public func apply(to base: BearPose) -> BearPose {
        var p = base
        if speaking {
            // Override procedural speech, including in the gaps between syllables.
            p.talk = 0; p.mouth = "shape"; p.mo = 0
            if shape != "closed" {
                p.mo = min(calm ? 0.22 : 0.8, FloatingBearStyle.level(level))
                switch shape {
                case "wide": p.mw = 31; p.mo *= 0.4
                case "round": p.mw = 15
                default: p.mw = 24
                }
            }
        }
        if listening > 0 { p.mo = 0; p.talk = 0 }
        guard !calm else { return p }
        let accent = FloatingBearStyle.level(emphasis)
        p.hy += accent * 2.5
        p.rot += accent * 1.5
        p.browOp = max(p.browOp, accent * 0.7)
        p.browY -= accent * 2
        let input = FloatingBearStyle.level(listening)
        if input > 0 {
            // Listening never articulates a mouth, even over an expression.
            p.mo = 0; p.talk = 0
            p.earL -= input * 5; p.earR += input * 5
            p.rot += input * 2; p.hy -= input * 1.5
        }
        return p
    }
}
private struct BearVoicePoseKey: EnvironmentKey { static let defaultValue = BearVoicePose() }
extension EnvironmentValues {
    public var bearVoicePose: BearVoicePose {
        get { self[BearVoicePoseKey.self] }
        set { self[BearVoicePoseKey.self] = newValue }
    }
}

import SwiftUI

public enum FloatingBearMode: String { case quiet, mic, think, reply, dead }


private struct BearForeheadBadgeKey: EnvironmentKey { static let defaultValue: BearForeheadBadge? = nil }

private struct FloatingFaceKey: EnvironmentKey { static let defaultValue: FloatingBearMode? = nil }
extension EnvironmentValues {
    public var bearForeheadBadge: BearForeheadBadge? {
        get { self[BearForeheadBadgeKey.self] }
        set { self[BearForeheadBadgeKey.self] = newValue }
    }
    public var floatingFace: FloatingBearMode? {
        get { self[FloatingFaceKey.self] }
        set { self[FloatingFaceKey.self] = newValue }
    }
}

// feature: face.floating
public enum FloatingBearStyle {
    public static func hex(_ mode: FloatingBearMode) -> String {
        switch mode {
        case .mic: return "#F4F2F8"
        case .reply: return "#FF2D9A"
        case .think, .quiet: return "#9C8FC2"
        case .dead: return "#FF5D8F"
        }
    }
    public static func color(_ mode: FloatingBearMode) -> Color {
        switch mode {
        case .mic: return BearPalette.hex(0xF4F2F8)
        case .reply: return BearPalette.hex(0xFF2D9A)
        case .think: return BearPalette.hex(0x9C8FC2)
        case .quiet: return BearPalette.hex(0x9C8FC2).opacity(0.4)
        case .dead: return BearPalette.hex(0xFF5D8F)
        }
    }
    public static func level(_ value: Double) -> Double { value.isFinite ? min(1, max(0, value)) : 0 }
    public static func bar(_ index: Int, mode: FloatingBearMode, level: Double, time: Double) -> Double {
        switch mode {
        case .quiet, .dead: return 0
        case .think: return 0.12 + 0.1 * max(0, sin(time * 3 - Double(index) * 0.7))
        case .mic, .reply: return Self.level(level) * (0.65 + 0.35 * abs(sin(Double(index) * 1.7 + time * 6)))
        }
    }
    static func pose(_ base: BearPose, mode: FloatingBearMode?) -> BearPose {
        guard let mode else { return base }
        var pose = base
        pose.ringHex = hex(mode)
        pose.ring = color(mode)
        return pose
    }
}

public struct FloatingLevelBars: View {
    public static var accessibilityLabel: String {
        #if os(watchOS)
        "Speech level"
        #else
        "Audio level"
        #endif
    }
    public var mode: FloatingBearMode
    public var level: Double
    public var count: Int
    public var time: Double?
    public init(mode: FloatingBearMode, level: Double, count: Int = 5, time: Double? = nil) {
        self.mode = mode; self.level = level; self.count = count; self.time = time
    }
    public var body: some View {
        FloatingClock(enabled: mode == .think, time: time) { bars(time: $0) }
    }
    private func bars(time: Double) -> some View {
        GeometryReader { geo in
            HStack(alignment: .center, spacing: 2) {
                ForEach(0..<max(0, count), id: \.self) { i in
                    Capsule().fill(FloatingBearStyle.color(mode))
                        .frame(width: 3, height: 2 + (geo.size.height - 2) * FloatingBearStyle.bar(i, mode: mode, level: level, time: time))
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: Self.accessibilityLabel))
        .accessibilityValue(String(format: "%.2f", FloatingBearStyle.level(level)))
        #if os(watchOS)
        .accessibilityIdentifier("speech-wave")
        #endif
    }
}

/// Outline pulses obey the same visibility, accessibility and power policy as the face.
private struct FloatingClock<Content: View>: View {
    var enabled: Bool
    var time: Double?
    var content: (Double) -> Content
    @State private var shown = false
    @State private var policy = FacePolicy()
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.faceSceneVisible) private var sceneVisibleOverride
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    #if os(watchOS)
    @Environment(\.isLuminanceReduced) private var luminanceReduced
    #else
    private let luminanceReduced = false
    #endif
    var body: some View {
        policy.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        policy.reduceMotion = reduceMotion
        let visible = BearFaceView.isVisible(shown: shown, scenePhase: scenePhase, luminanceReduced: luminanceReduced, sceneVisibleOverride: sceneVisibleOverride)
        return Group {
            if time == nil && enabled && visible {
                FaceTimeline(policy: policy, content: content)
            } else { content(time ?? 0) }
        }
        .onAppear { shown = true }
        .onDisappear { shown = false }
    }
}

public struct FloatingBear: View {
    public var badge: BearForeheadBadge? = nil
    public var expression: String
    public var animationSequence: Int = 0
    public var intensity: Double = 1
    public var mouth: Double?
    public var beat: BearBeat?
    public var mode: FloatingBearMode
    public var level: Double
    public var renderer: BearRenderer
    public var still: Double?
    public var library: BearLibrary
    public var bars: Int
    public var scene: BearScene?
    public var sceneLOD: BearSceneLOD
    public init(expression: String, mouth: Double? = nil, beat: BearBeat? = nil, mode: FloatingBearMode,
                level: Double = 0, renderer: BearRenderer = .automatic, still: Double? = nil,
                library: BearLibrary = .shared, bars: Int = 0,
                scene: BearScene? = nil, sceneLOD: BearSceneLOD = .full, badge: BearForeheadBadge? = nil) {
        self.badge = badge
        self.expression = expression; self.mouth = mouth; self.beat = beat; self.mode = mode; self.level = level
        self.renderer = renderer; self.still = still; self.library = library; self.bars = bars
        self.scene = scene; self.sceneLOD = sceneLOD
    }
    public var body: some View {
        FloatingClock(enabled: mode == .think, time: still) { frame(time: $0) }
    }
    private func frame(time: Double) -> some View {
        GeometryReader { geo in
            let side = min(geo.size.width, geo.size.height)
            let glow = 0.1 + 0.35 * FloatingBearStyle.bar(0, mode: mode, level: level, time: time)
            ZStack {
                Ellipse().fill(.black.opacity(0.3)).frame(width: side * 0.5, height: side * 0.055)
                    .blur(radius: side * 0.04).offset(y: side * 0.38)
                face.environment(\.floatingFace, mode).scaleEffect(1.12)
                    .shadow(color: FloatingBearStyle.color(mode).opacity(glow), radius: side * 0.025)
                    .shadow(color: .black.opacity(0.4), radius: side * 0.1, y: side * 0.06)
                if bars > 0 {
                    FloatingLevelBars(mode: mode, level: level, count: bars, time: time)
                        .frame(width: side * 0.45, height: side * 0.12).offset(y: side * 0.46)
                }
            }.frame(width: geo.size.width, height: geo.size.height)
        }
    }
    @ViewBuilder private var face: some View {
        if let still {
            BearFaceFrame(expression: beat?.name ?? expression, time: still, mouthLevel: mouth, library: library,
                          renderer: renderer, scene: scene, sceneLOD: sceneLOD, intensity: intensity, badge: badge)
        } else {
            BearFaceView(expression: expression, mouthLevel: mouth, renderer: renderer, beat: beat,
                         pokeable: false, scene: scene, sceneLOD: sceneLOD, intensity: intensity, badge: badge,
                         animationSequence: animationSequence)
        }
    }
}
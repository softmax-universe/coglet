import Foundation
import SwiftUI

/// Which bear renderer draws the face (design "Decision"): Clay (Metal) on iPhone and Mac, Plush (Canvas) on the
/// Watch, in Low Power Mode, when Metal is missing, or after Clay measured over its GPU budget on this device.
public enum BearRenderer: String, Equatable {
    case automatic, clay, plush

    /// `UserDefaults` override for testing ("clay" or "plush").
    public static let overrideKey = "BBFaceRenderer"

    /// Clay is available on this platform and device (Metal present, under budget).
    public static var clayAvailable: Bool {
        #if canImport(Metal) && canImport(MetalKit) && !os(watchOS)
        return ClayRenderer.shared != nil && !FaceStats.shared.clayOverBudget
        #else
        return false
        #endif
    }

    /// The renderer to use now. An explicit choice wins unless Clay can't run here.
    public func resolved(lowPower: Bool = ProcessInfo.processInfo.isLowPowerModeEnabled,
                         defaults: UserDefaults = .standard) -> BearRenderer {
        var want = self
        if want == .automatic, let o = defaults.string(forKey: Self.overrideKey).flatMap(BearRenderer.init(rawValue:)), o != .automatic {
            want = o
        }
        if want == .automatic { want = lowPower ? .plush : .clay }
        return want == .clay && Self.clayAvailable ? .clay : .plush
    }
}

/// Frame policy (design §4): 60 fps while speaking, during a beat or for 1 s after a change; 20 fps idle;
/// Low Power Mode 30/10; Reduce Motion a still-ish 4 fps. Hidden faces don't tick at all (BearFaceView).
public final class FacePolicy {
    public var speaking = false, lowPower = false, reduceMotion = false
    public var lastChange = -Double.infinity
    weak var player: BearFacePlayer?

    public init() {}

    public func interval(at now: Double) -> Double {
        if reduceMotion { return 1.0 / 4 }
        let active = speaking || (player?.inBeat ?? false) || now - lastChange < 1
        if lowPower { return active ? 1.0 / 30 : 1.0 / 10 }
        #if os(watchOS)
        // The watch draws the face on the CPU (Canvas) on the same main thread as the speech ring: 30 fps at most.
        return active ? 1.0 / 30 : 1.0 / 20
        #else
        return active ? 1.0 / 60 : 1.0 / 20
        #endif
    }
}

/// A TimelineSchedule whose spacing follows FacePolicy at every tick.
public struct FaceSchedule: TimelineSchedule {
    let policy: FacePolicy
    public func entries(from start: Date, mode: TimelineScheduleMode) -> AnyIterator<Date> {
        var next = start
        let policy = self.policy
        return AnyIterator {
            let d = next
            let step = mode == .lowFrequency ? 1.0 : policy.interval(at: d.timeIntervalSinceReferenceDate)
            next = d.addingTimeInterval(step)
            return d
        }
    }
}

/// A one-shot to play once (design §2 beats: perk yes time lights oops question poke no wink dizzy). A new `seq`
/// plays it again; the same `seq` never replays, so a surface can pass the latest presence beat on every update.
public struct BearBeat: Equatable, Sendable {
    public var name: String
    public var seq: Int
    public init(_ name: String, seq: Int) { self.name = name; self.seq = seq }
}

final class BeatMemo { var seq: Int? }

/// The last pose the live face put on screen.
final class DrawnPose { var pose: BearPose? }

enum BearFacePresentation {
    static func strength(_ pose: BearPose, intensity: Double, library: BearLibrary, time: Double, mouthLevel: Double? = nil) -> BearPose {
        guard intensity < 1 else { return pose }
        let neutral = BearFaceRig.pose(library.resolve("idle"), time, nil)
        var result = pose
        for key in BearPose.blended {
            result[keyPath: key] = neutral[keyPath: key] + (pose[keyPath: key] - neutral[keyPath: key]) * intensity
        }
        if let mouthLevel, mouthLevel > 0 {
            result.mo = pose.mo; result.mw = pose.mw; result.mouth = pose.mouth
        }
        return result
    }

    static func pose(_ base: BearPose) -> BearPose {
        var pose = base
        // BB-1524: keep facial expression, not the symbols floating around it.
        pose.fx = pose.fx.filter { ["tear", "streams", "blushlines", "tongueout", "headwrap"].contains($0) }
        return pose
    }
}

private struct FaceSceneVisibleKey: EnvironmentKey { static let defaultValue: Bool? = nil }
public extension EnvironmentValues {
    /// Overrides SwiftUI's `scenePhase != .background` visibility check for AppKit `NSHostingView` panels
    /// hosted in `LSUIElement` apps (where `scenePhase` is permanently `.background` because there is no SwiftUI `Scene`).
    var faceSceneVisible: Bool? {
        get { self[FaceSceneVisibleKey.self] }
        set { self[FaceSceneVisibleKey.self] = newValue }
    }
}

/// The Baby Bear face. `expression` is any key of expressions.json (idle, listening, thinking, speaking, sleeping,
/// oops, disconnected, happy, ...); unknown names fall back per `_fallbacks`, else idle. `mouthLevel` (0...1) drives
/// the mouth while speaking (nil = the rig's procedural talk noise). Changing `expression` blends over 0.22 s.
public struct BearFaceView: View {
    public var badge: BearForeheadBadge? = nil
    @Environment(\.bearForeheadBadge) private var environmentBadge
    @Environment(\.floatingFace) private var floating
    @Environment(\.bearVoicePose) private var voicePose
    public var expression: String
    public var intensity: Double = 1
    public var mouthLevel: Double? = nil
    public var renderer: BearRenderer = .automatic
    public var beat: BearBeat? = nil
    public var animationSequence: Int = 0
    // feature: face.poke
    /// Tapping the face plays `poke` locally. Surfaces whose bear already has a tap action
    /// (the iPhone's tap-to-wake) pass a poke as `beat` instead.
    public var pokeable = false
    // feature: face.scene
    /// Accepted for caller compatibility; task decorations are no longer presented on the face.
    public var scene: BearScene? = nil
    public var sceneLOD: BearSceneLOD = .full
    @State private var player = BearFacePlayer()
    @State private var policy = FacePolicy()
    @State private var memo = BeatMemo()
    @State private var drawn = DrawnPose()
    @State private var shown = false
    @State private var lastExpression: String?
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.faceSceneVisible) private var sceneVisibleOverride
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    #if os(watchOS)
    /// Wrist-down / Always-On: one still frame (design §4).
    @Environment(\.isLuminanceReduced) private var luminanceReduced
    #else
    private let luminanceReduced = false
    #endif

    public init(expression: String, mouthLevel: Double? = nil, renderer: BearRenderer = .automatic,
                beat: BearBeat? = nil, pokeable: Bool = false, scene: BearScene? = nil, sceneLOD: BearSceneLOD = .full,
                intensity: Double = 1, badge: BearForeheadBadge? = nil, animationSequence: Int = 0) {
        self.animationSequence = animationSequence
        self.badge = badge
        self.intensity = intensity
        self.expression = expression; self.mouthLevel = mouthLevel; self.renderer = renderer
        self.beat = beat; self.pokeable = pokeable; self.scene = scene; self.sceneLOD = sceneLOD
    }

    /// The player behind this face (one per view): plays `beat` when its seq is new.
    func play(_ beat: BearBeat?, now: Double) {
        guard let beat, beat.seq != memo.seq else { return }
        memo.seq = beat.seq
        player.set(state: expression, now: now)
        player.beat(beat.name, now: now)
        policy.lastChange = now
    }

    func poke() {
        let now = Date().timeIntervalSinceReferenceDate
        player.set(state: expression, now: now)
        player.beat("poke", now: now)
        policy.lastChange = now
    }

    static let speakingStates: Set<String> = ["speaking", "story", "singing"]

    /// Whether the face is visible and allowed to tick/animate. When `sceneVisibleOverride` is set (e.g. an AppKit
    /// `NSPanel` in an `LSUIElement` app where `scenePhase` is always `.background`), it replaces `scenePhase != .background`.
    public static func isVisible(shown: Bool, scenePhase: ScenePhase, luminanceReduced: Bool, sceneVisibleOverride: Bool?) -> Bool {
        shown && (sceneVisibleOverride ?? (scenePhase != .background)) && !luminanceReduced
    }

    /// Idle antics play only on a face someone can see, and never under Reduce Motion.
    public static func anticsEnabled(visible: Bool, reduceMotion: Bool) -> Bool { visible && !reduceMotion }

    /// A pending Clay budget step may be applied only outside a reply.
    public static func mayApplyBudgetStep(expression: String, mouthLevel: Double?) -> Bool {
        !speakingStates.contains(expression) && (mouthLevel ?? 0) <= 0.02
    }

    public var body: some View {
        let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        configure(lowPower: lowPower)
        let kind = renderer.resolved(lowPower: lowPower)
        let visible = Self.isVisible(shown: shown, scenePhase: scenePhase, luminanceReduced: luminanceReduced, sceneVisibleOverride: sceneVisibleOverride)
        // feature: face.idle-antics
        player.antics = Self.anticsEnabled(visible: visible, reduceMotion: reduceMotion)
        return Group {
            if visible {
                FaceTimeline(policy: policy, moved: { moved(at: $0) }) { face(kind, now: $0) }
            } else {
                // Paused when not visible: one still frame of the settled expression, no ticking.
                face(kind, now: Date().timeIntervalSinceReferenceDate, settled: true)
            }
        }
        .aspectRatio(1, contentMode: .fit)
        .modifier(PokeTap(enabled: pokeable, poke: poke))
        .onAppear { shown = true }
        .onDisappear { shown = false }
        .accessibilityLabel("Baby Bear, \(expression)")
    }

    private func configure(lowPower: Bool) {
        policy.player = player
        policy.lowPower = lowPower
        policy.reduceMotion = reduceMotion
        policy.speaking = Self.speakingStates.contains(expression) || (mouthLevel ?? 0) > 0.02
        // A Clay budget step (lower scale, or Plush) lands between replies, never while the bear talks.
        if Self.mayApplyBudgetStep(expression: expression, mouthLevel: mouthLevel) { FaceStats.shared.applyPendingClay() }
        if expression != lastExpression {
            let now = Date().timeIntervalSinceReferenceDate
            policy.lastChange = now
            DispatchQueue.main.async { lastExpression = expression }
        }
        play(beat, now: Date().timeIntervalSinceReferenceDate)
    }

    private func pose(at now: Double, settled: Bool) -> BearPose {
        let frame = BearFacePresentation.strength(player.frame(expression, now: now, level: mouthLevel, settled: settled, animationSequence: animationSequence), intensity: intensity,
                                                   library: .shared, time: now, mouthLevel: mouthLevel)
        var pose = FloatingBearStyle.pose(BearFacePresentation.pose(frame), mode: floating)
        pose = voicePose.apply(to: pose)
        pose.badge = badge ?? environmentBadge
        return pose
    }

    /// Computing a pose takes about a microsecond, a redraw about a millisecond.
    private func moved(at now: Double) -> Bool {
        guard let last = drawn.pose else { return true }
        return BearShot.visiblyDiffer(pose(at: now, settled: false), last)
    }

    @ViewBuilder func face(_ kind: BearRenderer, now: Double, settled: Bool = false) -> some View {
        let p = pose(at: now, settled: settled)
        let _ = drawn.pose = p
        switch kind {
        #if canImport(Metal) && canImport(MetalKit) && !os(watchOS)
        case .clay: ClayBearView(pose: p, backdrop: floating == nil)
        #endif
        default: BearPlushFace(pose: p, backdrop: floating == nil).equatable()
        }
    }
}

struct PokeTap: ViewModifier {
    let enabled: Bool
    let poke: () -> Void
    func body(content: Content) -> some View {
        if enabled { content.contentShape(Rectangle()).onTapGesture(perform: poke) } else { content }
    }
}

/// One Plush frame, redrawn only when its pose key changes (frame policy: skip unchanged frames).
public struct BearPlushFace: View, Equatable {
    public let pose: BearPose
    public let plan: BearScenePlan?
    public let backdrop: Bool
    let key: Int
    public init(pose: BearPose, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        self.pose = pose; self.plan = plan; self.backdrop = backdrop
        var h = Hasher()
        h.combine(BearShot(pose).frameKey(pose)); h.combine(plan?.key ?? 0); h.combine(backdrop)
        key = h.finalize()
    }
    public static func == (a: BearPlushFace, b: BearPlushFace) -> Bool { a.key == b.key }

    public var body: some View {
        Canvas { g, size in
            let side = Double(min(size.width, size.height))
            var c = g
            c.translateBy(x: (size.width - side) / 2, y: (size.height - side) / 2)
            let began = CFAbsoluteTimeGetCurrent()
            BearFaceRig.draw(c, pose, size: side, plan: plan, backdrop: backdrop)
            FaceStats.shared.record(size: size, ms: (CFAbsoluteTimeGetCurrent() - began) * 1000, renderer: "plush")
        }
        .aspectRatio(1, contentMode: .fit)
    }
}

/// A single still frame of `expression` at `time` seconds into it (for previews, snapshots, wrist-down and tests).
public struct BearFaceFrame: View {
    public var badge: BearForeheadBadge? = nil
    @Environment(\.bearForeheadBadge) private var environmentBadge
    @Environment(\.floatingFace) private var floating
    @Environment(\.bearVoicePose) private var voicePose
    public var expression: String
    public var time: Double
    public var intensity: Double = 1
    public var mouthLevel: Double? = nil
    public var library: BearLibrary = .shared
    public var renderer: BearRenderer = .plush
    /// Accepted for caller compatibility, matching the undecorated live face.
    public var scene: BearScene? = nil
    public var sceneLOD: BearSceneLOD = .full
    /// Spawn/pop timing for the still (tests and previews); empty = settled bubbles, no pops.
    public var sceneAges: [String: BearTaskAge] = [:]

    public init(expression: String, time: Double, mouthLevel: Double? = nil, library: BearLibrary = .shared,
                renderer: BearRenderer = .plush, scene: BearScene? = nil, sceneLOD: BearSceneLOD = .full,
                sceneAges: [String: BearTaskAge] = [:], intensity: Double = 1, badge: BearForeheadBadge? = nil) {
        self.badge = badge
        self.intensity = intensity
        self.sceneAges = sceneAges
        self.expression = expression; self.time = time; self.mouthLevel = mouthLevel; self.library = library
        self.renderer = renderer; self.scene = scene; self.sceneLOD = sceneLOD
    }

    public var body: some View {
        let frame = BearFacePresentation.strength(BearFaceRig.pose(library.resolve(expression), time, mouthLevel),
                                                   intensity: intensity, library: library, time: time, mouthLevel: mouthLevel)
        let pose: BearPose = {
            var pose = FloatingBearStyle.pose(BearFacePresentation.pose(frame), mode: floating)
            pose = voicePose.apply(to: pose)
            pose.badge = badge ?? environmentBadge
            return pose
        }()
        GeometryReader { geo in
            let side = min(geo.size.width, geo.size.height)
            Group {
                switch renderer.resolved() {
                #if canImport(Metal) && canImport(MetalKit) && !os(watchOS)
                case .clay: ClayBearStill(pose: pose, pixels: Int((side * ClayRenderer.maxScale).rounded()), backdrop: floating == nil)
                #endif
                default:
                    Canvas { g, size in
                        let s = Double(min(size.width, size.height))
                        var c = g
                        c.translateBy(x: (size.width - s) / 2, y: (size.height - s) / 2)
                        BearFaceRig.draw(c, pose, size: s, backdrop: floating == nil)
                    }
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
        .aspectRatio(1, contentMode: .fit)
    }
}

public enum BearFaceData {
    private static let cached: [String: Any] = {
        guard let url = Bundle.module.url(forResource: "expressions", withExtension: "json"),
              let data = try? Data(contentsOf: url) else { return [:] }
        return parse(data)
    }()

    /// expressions.json from Bundle.module, parsed once.
    public static func load() -> [String: Any] { cached }

    public static func parse(_ data: Data) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }
}

/// Clay's GPU budget ladder: render at 2x, and while the median frame cost is over budget step down to 1.5x, then
/// 1x (the layer upscales; the bear is soft), and only then give up on Clay for Plush. Each verdict is a median of
/// 60 frames after a warm-up (30 frames at launch, 10 after a step). A step is only proposed (`pending`); the face
/// applies it at its next state change outside a reply (`BearFaceView`), so the bear never changes look mid-sentence.
public struct ClayBudget: Equatable {
    public static let ladder: [Double] = [2, 1.5, 1]
    public enum Step: Equatable { case scale(Double), plush }

    public var budgetMs: Double
    public private(set) var level = 0
    public private(set) var plush = false
    public private(set) var settled = false
    public private(set) var pending: Step?
    public private(set) var median: Double?
    private var warmup: Int, seen = 0, window: [Double] = []

    public init(budgetMs: Double, warmup: Int = 30) { self.budgetMs = budgetMs; self.warmup = warmup }

    /// The render scale cap Clay uses now.
    public var scale: Double { ClayBudget.ladder[level] }

    /// One Clay frame's GPU time. Ignored once settled, given up, or while a step waits to be applied.
    public mutating func record(_ ms: Double) {
        guard !plush, !settled, pending == nil else { return }
        seen += 1
        guard seen > warmup else { return }
        window.append(ms)
        guard window.count >= 60 else { return }
        let m = window.sorted()[window.count / 2]
        median = m; window = []
        if m <= budgetMs { settled = true; return }
        pending = level + 1 < ClayBudget.ladder.count ? .scale(ClayBudget.ladder[level + 1]) : .plush
    }

    /// Applies the pending step (true if one was applied) and starts a fresh measurement window for it.
    @discardableResult public mutating func apply() -> Bool {
        guard let p = pending else { return false }
        switch p {
        case .scale: level += 1
        case .plush: plush = true
        }
        pending = nil; seen = 0; warmup = 10; window = []
        return true
    }
}

/// How the live face is drawing (system.status `face`), so a blank watch screen can be told apart from a face that
/// is never drawn, drawn at size zero, or too slow. `ms` is CPU time of a Plush draw; `gpuMs` is a Clay frame's GPU
/// time. Clay over budget walks the `ClayBudget` ladder (`clayScale` 2 → 1.5 → 1); still over at 1x flips
/// `clayOverBudget` and the face uses Plush.
public final class FaceStats {
    public static let shared = FaceStats()
    public init() {}
    private let lock = NSLock()
    private var draws = 0, width = 0.0, height = 0.0, totalMs = 0.0, maxMs = 0.0, last = Date.distantPast
    private var renderer = "plush"
    private var gpuDraws = 0, gpuTotal = 0.0, gpuMax = 0.0
    private var budget = ClayBudget(budgetMs: FaceStats.defaultBudgetMs)

    static var defaultBudgetMs: Double {
        #if canImport(Metal) && canImport(MetalKit) && !os(watchOS)
        return ClayRenderer.budgetMs
        #else
        return 2
        #endif
    }

    public func record(size: CGSize, ms: Double, renderer: String = "plush") {
        lock.lock(); defer { lock.unlock() }
        draws += 1; width = Double(size.width); height = Double(size.height)
        totalMs += ms; maxMs = max(maxMs, ms); windowMax = max(windowMax, ms); last = Date(); self.renderer = renderer
    }

    private var windowMax = 0.0
    /// CPU draws so far and their summed time (callers take deltas for a window, e.g. one watch conversation).
    public var cpuDraws: Int { lock.lock(); defer { lock.unlock() }; return draws }
    public var cpuTotalMs: Double { lock.lock(); defer { lock.unlock() }; return totalMs }
    /// Slowest CPU draw since the last `resetWindowMax`.
    public var windowMaxMs: Double { lock.lock(); defer { lock.unlock() }; return windowMax }
    public func resetWindowMax() { lock.lock(); windowMax = 0; lock.unlock() }

    public func recordGPU(ms: Double, budget limit: Double? = nil) {
        lock.lock(); defer { lock.unlock() }
        gpuDraws += 1; gpuTotal += ms; gpuMax = max(gpuMax, ms); last = Date(); renderer = "clay"
        if let limit { budget.budgetMs = limit }
        budget.record(ms)
    }

    /// Applies a pending budget step (call only between replies). True when the scale or renderer changed.
    @discardableResult public func applyPendingClay() -> Bool {
        lock.lock(); defer { lock.unlock() }
        return budget.apply()
    }

    /// The render scale cap for Clay now (2, 1.5 or 1).
    public var clayScale: Double { lock.lock(); defer { lock.unlock() }; return budget.scale }
    public var clayBudget: ClayBudget { lock.lock(); defer { lock.unlock() }; return budget }

    public var clayOverBudget: Bool { lock.lock(); defer { lock.unlock() }; return budget.plush }

    public var snapshot: [String: Any] {
        lock.lock(); defer { lock.unlock() }
        func r(_ v: Double) -> Double { (v * 100).rounded() / 100 }
        var out: [String: Any] = ["draws": draws, "width": width, "height": height, "renderer": renderer,
                                  "avgMs": draws > 0 ? r(totalMs / Double(draws)) : 0, "maxMs": r(maxMs),
                                  "lastDrawAgoS": draws + gpuDraws > 0 ? (Date().timeIntervalSince(last) * 10).rounded() / 10 : -1]
        if gpuDraws > 0 {
            out["gpuDraws"] = gpuDraws; out["avgGpuMs"] = r(gpuTotal / Double(gpuDraws)); out["maxGpuMs"] = r(gpuMax)
            out["clayScale"] = budget.scale
            if let m = budget.median { out["gpuMedianMs"] = r(m); out["clayOverBudget"] = budget.plush }
            if budget.pending != nil { out["clayStepPending"] = true }
        }
        return out
    }
}
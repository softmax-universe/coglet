import CoreGraphics
import Foundation
import SwiftUI

// feature: face.scene
// Bear body language (docs/plans/2026-10-22-bear-body-language-{design,contract}.md): the hub's per-person Scene
// (form, focus, background tasks, vitals) and how a bear shows it. The wire model is null- and
// unknown-value-tolerant (unknown act -> other, unknown form -> bear). Layers: Paws (focus prop), Orbit (tokens),
// Flag (things waiting on you), Posture (vitals -> pose channels), Form (costume + tint). Reference drawing:
// assets/2026-10-22-bear-body-language/{props,forms,dirs,scene}.js.

public enum BearAct: String, CaseIterable, Sendable {
    case research, camera, message, note, device, code, timer, mail, shopping, fitness, places, weather, approval
    case reading, watch, tidy, music, result, other

    public init(wire: String?) { self = wire.flatMap(BearAct.init(rawValue:)) ?? .other }

    public enum Action: Sendable { case dig, peer, tap, write, turn, type, hold, lift, offer, worn }

    public struct Info: Sendable {
        public let prop: BearPropKind, action: Action
        public let grip: (x: Double, y: Double), gaze: (x: Double, y: Double)
    }

    /// The paw prop, how it is used, where it is gripped in head space and where the eyes look. `other` has no prop.
    public var info: Info? {
        func i(_ p: BearPropKind, _ a: Action, _ g: (Double, Double), _ z: (Double, Double)) -> Info {
            Info(prop: p, action: a, grip: (g.0, g.1), gaze: (z.0, z.1))
        }
        switch self {
        case .research: return i(.pickaxe, .dig, (122, 62), (0.6, 0.5))
        case .camera: return i(.magnifier, .peer, (124, 58), (0.5, 0))
        case .message: return i(.phone, .tap, (122, 72), (0.4, 0.6))
        case .note: return i(.notebook, .write, (122, 76), (0.4, 0.7))
        case .device: return i(.wrench, .turn, (124, 70), (0.5, 0.4))
        case .code: return i(.laptop, .type, (14, 170), (0.2, 0.8))
        case .timer: return i(.hourglass, .hold, (124, 74), (0.4, 0.3))
        case .mail: return i(.envelope, .hold, (122, 74), (0.4, 0.5))
        case .shopping: return i(.basket, .hold, (124, 78), (0.4, 0.5))
        case .fitness: return i(.dumbbell, .lift, (118, 80), (0.3, 0.3))
        case .places: return i(.map, .hold, (118, 80), (0.3, 0.6))
        case .weather: return i(.umbrella, .hold, (124, 70), (0.3, -0.4))
        case .approval: return i(.clipboard, .offer, (0, 176), (0, 0))
        case .reading: return i(.book, .hold, (118, 84), (0.3, 0.7))
        case .watch: return i(.telescope, .hold, (124, 70), (0.7, -0.4))
        case .tidy: return i(.broom, .hold, (124, 76), (0.4, 0.6))
        case .music: return i(.headphones, .worn, (0, 0), (0, 0))
        case .result: return i(.gem, .offer, (0, 170), (0, 0))
        case .other: return nil
        }
    }

    /// The prop a satellite token shows: the act's prop, a gem for `other`.
    var tokenProp: BearPropKind { info?.prop ?? .gem }
}

public enum BearTaskState: String, Sendable {
    case running, waiting, failed, done, queued
    init(wire: String?) { self = wire.flatMap(BearTaskState.init(rawValue:)) ?? .queued }

    var ringColor: String {
        switch self {
        case .running: return "#b388ff"
        case .waiting: return "#ffd166"
        case .failed: return "#ff9f43"
        case .done: return "#7cf2c8"
        case .queued: return "#6d6480"
        }
    }
}

public struct BearScene: Equatable, Sendable, Codable {
    public struct FormState: Equatable, Sendable, Codable {
        public var id: BearForm = .bear
        public var since: Double?
        public init(id: BearForm = .bear, since: Double? = nil) { self.id = id; self.since = since }
        enum CodingKeys: String, CodingKey { case id, since }
        public init(from decoder: Decoder) throws {
            let c = try? decoder.container(keyedBy: CodingKeys.self)
            id = BearForm(wire: (try? c?.decodeIfPresent(String.self, forKey: .id)) ?? nil)
            since = (try? c?.decodeIfPresent(Double.self, forKey: .since)) ?? nil
        }
        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(id.rawValue, forKey: .id); try c.encodeIfPresent(since, forKey: .since)
        }
    }

    public struct Focus: Equatable, Sendable, Codable {
        public enum Phase: String, Sendable { case work, present, rest }
        public var task: String?
        public var act: BearAct = .other
        public var phase: Phase = .work
        public var reason: String?
        public init(task: String? = nil, act: BearAct, phase: Phase = .work, reason: String? = nil) {
            self.task = task; self.act = act; self.phase = phase; self.reason = reason
        }
        enum CodingKeys: String, CodingKey { case task, act, phase, reason }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            task = (try? c.decodeIfPresent(String.self, forKey: .task)) ?? nil
            act = BearAct(wire: (try? c.decodeIfPresent(String.self, forKey: .act)) ?? nil)
            phase = ((try? c.decodeIfPresent(String.self, forKey: .phase)) ?? nil).flatMap(Phase.init(rawValue:)) ?? .work
            reason = (try? c.decodeIfPresent(String.self, forKey: .reason)) ?? nil
        }
        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encodeIfPresent(task, forKey: .task); try c.encode(act.rawValue, forKey: .act)
            try c.encode(phase.rawValue, forKey: .phase); try c.encodeIfPresent(reason, forKey: .reason)
        }
    }

    public struct Task: Equatable, Sendable, Codable {
        public var id: String
        public var act: BearAct
        public var state: BearTaskState
        public var progress: Double?
        public var etaS: Int?
        public var label: String?
        public var started: Double?
        public init(id: String, act: BearAct, state: BearTaskState, progress: Double? = nil, etaS: Int? = nil,
                    label: String? = nil, started: Double? = nil) {
            self.id = id; self.act = act; self.state = state; self.progress = progress; self.etaS = etaS
            self.label = label; self.started = started
        }
        enum CodingKeys: String, CodingKey { case id, act, state, progress, etaS = "eta_s", label, started }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = ((try? c.decodeIfPresent(String.self, forKey: .id)) ?? nil) ?? UUID().uuidString
            act = BearAct(wire: (try? c.decodeIfPresent(String.self, forKey: .act)) ?? nil)
            state = BearTaskState(wire: (try? c.decodeIfPresent(String.self, forKey: .state)) ?? nil)
            progress = ((try? c.decodeIfPresent(Double.self, forKey: .progress)) ?? nil).flatMap { $0.isFinite ? min(1, max(0, $0)) : nil }
            etaS = (try? c.decodeIfPresent(Int.self, forKey: .etaS)) ?? nil
            label = (try? c.decodeIfPresent(String.self, forKey: .label)) ?? nil
            started = (try? c.decodeIfPresent(Double.self, forKey: .started)) ?? nil
        }
        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(id, forKey: .id); try c.encode(act.rawValue, forKey: .act); try c.encode(state.rawValue, forKey: .state)
            try c.encodeIfPresent(progress, forKey: .progress); try c.encodeIfPresent(etaS, forKey: .etaS)
            try c.encodeIfPresent(label, forKey: .label); try c.encodeIfPresent(started, forKey: .started)
        }
    }

    public struct Vitals: Equatable, Sendable, Codable {
        public var energy: Double?, strain: Double?, confidence: Double?
        public var load = 0, waiting = 0
        public init(energy: Double? = 1, strain: Double? = 0, confidence: Double? = nil, load: Int = 0, waiting: Int = 0) {
            self.energy = energy; self.strain = strain; self.confidence = confidence; self.load = load; self.waiting = waiting
        }
        enum CodingKeys: String, CodingKey { case energy, strain, confidence, load, waiting }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            func unit(_ k: CodingKeys) -> Double? {
                ((try? c.decodeIfPresent(Double.self, forKey: k)) ?? nil).flatMap { $0.isFinite ? min(1, max(0, $0)) : nil }
            }
            energy = unit(.energy); strain = unit(.strain); confidence = unit(.confidence)
            load = max(0, ((try? c.decodeIfPresent(Int.self, forKey: .load)) ?? nil) ?? 0)
            waiting = max(0, ((try? c.decodeIfPresent(Int.self, forKey: .waiting)) ?? nil) ?? 0)
        }
    }

    public struct Env: Equatable, Sendable, Codable {
        public var hour: Int?
        public var room: String?
        public init(hour: Int? = nil, room: String? = nil) { self.hour = hour; self.room = room }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            hour = (try? c.decodeIfPresent(Int.self, forKey: .hour)) ?? nil
            room = (try? c.decodeIfPresent(String.self, forKey: .room)) ?? nil
        }
        enum CodingKeys: String, CodingKey { case hour, room }
    }

    public var v = 1
    public var seq = 0
    public var at = 0.0
    public var person = "household"
    public var form = FormState()
    public var focus: Focus?
    public var tasks: [Task] = []
    public var more = 0
    public var vitals = Vitals()
    public var env = Env()

    public init(seq: Int = 0, person: String = "household", form: BearForm = .bear, focus: Focus? = nil,
                tasks: [Task] = [], more: Int = 0, vitals: Vitals = Vitals(), env: Env = Env()) {
        self.seq = seq; self.person = person; self.form = FormState(id: form); self.focus = focus
        self.tasks = tasks; self.more = more; self.vitals = vitals; self.env = env
    }

    enum CodingKeys: String, CodingKey { case v, seq, at, person, form, focus, tasks, more, vitals, env }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        v = ((try? c.decodeIfPresent(Int.self, forKey: .v)) ?? nil) ?? 1
        seq = ((try? c.decodeIfPresent(Int.self, forKey: .seq)) ?? nil) ?? 0
        at = ((try? c.decodeIfPresent(Double.self, forKey: .at)) ?? nil) ?? 0
        person = ((try? c.decodeIfPresent(String.self, forKey: .person)) ?? nil) ?? "household"
        form = ((try? c.decodeIfPresent(FormState.self, forKey: .form)) ?? nil) ?? FormState()
        focus = (try? c.decodeIfPresent(Focus.self, forKey: .focus)) ?? nil
        tasks = Self.lossy(c, .tasks)
        more = max(0, ((try? c.decodeIfPresent(Int.self, forKey: .more)) ?? nil) ?? 0)
        vitals = ((try? c.decodeIfPresent(Vitals.self, forKey: .vitals)) ?? nil) ?? Vitals()
        env = ((try? c.decodeIfPresent(Env.self, forKey: .env)) ?? nil) ?? Env()
    }

    /// A malformed task is skipped; the rest still draw.
    private static func lossy(_ c: KeyedDecodingContainer<CodingKeys>, _ key: CodingKeys) -> [Task] {
        guard var list = try? c.nestedUnkeyedContainer(forKey: key) else { return [] }
        var out: [Task] = []
        while !list.isAtEnd {
            if let t = try? list.decode(Task.self) { out.append(t) } else { _ = try? list.decode(AnyJSON.self) }
        }
        return out
    }
    private struct AnyJSON: Decodable { init(from decoder: Decoder) throws {} }

    public static func decode(_ data: Data) throws -> BearScene { try JSONDecoder().decode(BearScene.self, from: data) }

    /// Nothing shown is live: the hub has been unreachable for 15 s (design: Statue).
    public static let statue = BearScene(seq: -1, form: .statue, vitals: Vitals(energy: nil, strain: nil, confidence: nil))
}

// MARK: - surfaces and phases

/// How much of the scene a surface can show (contract): 5 / 3 / 2 orbit tokens.
public enum BearSceneLOD: Sendable {
    case full, mid, tiny
    public var maxTokens: Int { self == .tiny ? 2 : self == .mid ? 3 : 5 }
    var flagScale: Double { self == .tiny ? 1.5 : self == .mid ? 1.25 : 1 }
}

public enum BearPawPhase: Sendable { case none, work, rest, present }

extension BearScene {
    public var hasTasksOrFocus: Bool { !tasks.isEmpty || focus != nil }

    /// Paw phase: the hub's `phase`, overridden to `rest` while the local face listens/thinks/asks.
    public func pawPhase(localRest: Bool) -> BearPawPhase {
        guard let f = focus else { return .none }
        if localRest { return .rest }
        return f.phase == .present ? .present : .work
    }

    public static let restFaces: Set<String> = ["listening", "thinking", "question"]
}

// MARK: - layers

public enum BearOrbit {
    /// Ring speed in rad/s: 0.16 + 0.04 · min(load, 8).
    public static func speed(load: Int) -> Double { 0.16 + 0.04 * Double(min(max(load, 0), 8)) }

    /// 3D bubble satellites (Ring): up to `lod.maxTokens`, `back` = behind the bear (60% opacity) or in front.
    /// `angle` is the orbit phase in radians (the clock integrates `speed(load:)`; 0 under Reduce Motion); `now`
    /// drives wobble/swell; `ages` carries spawn and pop timing per task id.
    public static func draw(_ c: BearCtx, scene s: BearScene, angle: Double, lod: BearSceneLOD, back: Bool, now: Double,
                            ages: [String: BearTaskAge] = [:]) {
        BearBubble.orbit(c, scene: s, angle: angle, lod: lod, back: back, now: now, ages: ages)
    }
}

public enum BearFlag {
    /// Things waiting on you: a flag top-left with the count.
    public static func draw(_ c: BearCtx, count n: Int, now: Double, lod: BearSceneLOD) {
        c.save(); c.translate(40, 58); c.scale(lod.flagScale, lod.flagScale)
        BearPropKit.line(c, 3, "#e9e2f5", [(0, -24), (0, 22)])
        c.fillStyle = "#ffd166"; c.beginPath(); c.moveTo(0, -24)
        c.quadTo(14, -20 + 3 * sin(now * 5), 30, -17); c.lineTo(0, -6); c.fill()
        c.fillStyle = "#14101c"; c.fillText(String(n), 7, -12, size: 12, weight: .heavy)
        c.restore()
    }
}

public enum BearPaw {
    static func hash(_ n: Double) -> Double { let s = sin(n * 127.1) * 43758.5453; return s - floor(s) }
    static func ease(_ t: Double) -> Double { t < 0 ? 0 : t > 1 ? 1 : t * t * (3 - 2 * t) }

    /// The rock a pickaxe digs: cracks with progress, a gem at the end (head space).
    public static func rock(_ c: BearCtx, progress prog: Double, t: Double) {
        c.save(); c.translate(196, 118); c.fillStyle = "#6d6480"
        c.beginPath(); c.moveTo(-34, 22); c.lineTo(-26, -12); c.lineTo(-4, -26); c.lineTo(24, -18); c.lineTo(36, 16); c.closePath(); c.fill()
        c.strokeStyle = "#2b2238"; c.lineWidth = 2.5
        let n = Int(floor(prog * 6))
        for i in 0..<max(0, n) {
            let a = hash(Double(i)) * BearPropKit.TAU
            BearPropKit.line(c, 2.5, "#2b2238", [(0, -4), (cos(a) * 22, sin(a) * 14 - 4)])
        }
        if prog > 0.8 {
            c.fillStyle = "#8fe3ff"; c.beginPath(); c.moveTo(-6, -8); c.lineTo(0, -16); c.lineTo(6, -8); c.lineTo(0, 0); c.fill()
        }
        let k = t.truncatingRemainder(dividingBy: 1.1) / 1.1
        if k > 0.95 || k < 0.05 {
            c.fillStyle = "#ffd166"
            for i in 0..<5 {
                let a = -Double.pi / 2 + Double(i - 2) * 0.5
                c.beginPath(); c.arc(cos(a) * 24, -18 + sin(a) * 16, 3, 0, BearPropKit.TAU); c.fill()
            }
        }
        c.restore()
    }

    /// The prop set down beside the bear while it listens to you (stage space).
    public static func resting(_ c: BearCtx, prop: BearPropKind, progress: Double?) {
        c.save(); c.translate(326, 300); c.rotate(0.42); c.scale(0.72, 0.72); c.globalAlpha = 0.92
        BearPropKit.draw(prop, c, t: 0, progress: progress ?? 0.5)
        c.restore()
    }

    /// The prop in the paw (head space, grip at `act.grip`), animated per action; a pickaxe also draws its rock.
    public static func held(_ c: BearCtx, act: BearAct.Info, focusProgress: Double?, phase: BearPawPhase, t: Double) {
        let work = phase == .work, grip = act.grip
        c.save(); c.translate(grip.x, grip.y)
        var r = 0.0, dy = 0.0
        if work && act.action == .dig {
            let k = t.truncatingRemainder(dividingBy: 1.1) / 1.1
            r = k < 0.7 ? BearPropKit.lerp(0.2, -0.45, ease(k / 0.7)) : BearPropKit.lerp(-0.45, 2.0, ease((k - 0.7) / 0.3))
        }
        if work && act.action == .tap { dy = sin(t * 8) * 1.5 }
        if phase == .present { dy = -8 }
        if act.action == .offer { c.scale(0.85, 0.85) }
        c.translate(0, dy); c.rotate(r)
        BearPropKit.draw(act.prop, c, t: t, progress: focusProgress ?? 0.5)
        c.restore()
        if act.action == .dig { rock(c, progress: focusProgress ?? 0.5, t: t) }
    }
}

// MARK: - one frame's plan

/// Everything one frame of a scene needs, computed once: pose modifiers (posture, paw, form) and the recorded draw
/// ops for each layer. The Plush rig draws them in-rig; the Clay overlay draws the same ops over the Metal bear.
public struct BearScenePlan {
    public let scene: BearScene
    public let lod: BearSceneLOD
    public let now: Double
    public let angle: Double
    public let reduceMotion: Bool
    /// Spawn/pop timing per task id (from `BearOrbitClock.observe`); empty = every bubble settled, no pops.
    public let ages: [String: BearTaskAge]
    public let phase: BearPawPhase
    let info: BearAct.Info?

    /// The bear is drawn smaller to leave room for the orbit; its head centre lands on the orbit's centre.
    public static let bearScale = 0.84
    public static let orbitCenterY = 196.0

    public init(scene: BearScene, lod: BearSceneLOD = .full, now: Double, angle: Double = 0, reduceMotion: Bool = false,
                localRest: Bool = false, ages: [String: BearTaskAge] = [:]) {
        self.ages = ages
        self.scene = scene; self.lod = lod; self.now = now; self.angle = reduceMotion ? 0 : angle
        self.reduceMotion = reduceMotion
        phase = scene.pawPhase(localRest: localRest)
        info = scene.focus?.act.info
    }

    var animT: Double { reduceMotion ? 0 : now }
    public var form: BearForm { scene.form.id }

    /// Cache key for the scene part of a frame: scene identity plus the time when anything moves.
    public var key: Int {
        var h = Hasher()
        h.combine(scene.seq); h.combine(form); h.combine(scene.tasks.count); h.combine(scene.more)
        h.combine(ages.count); h.combine(scene.vitals.waiting); h.combine(scene.vitals.load); h.combine(scene.focus?.act); h.combine(phase)
        h.combine(lod == .full ? 0 : lod == .mid ? 1 : 2)
        let moving = !reduceMotion && (scene.hasTasksOrFocus || form != .bear)
        // Hash the Doubles: Int is 32-bit on arm64_32 watches, where Int(now * 30) traps (BB-1137).
        if moving { h.combine((now * 30).rounded(.down)) }
        else if scene.hasTasksOrFocus { h.combine((angle * 100).rounded()) }
        return h.finalize()
    }

    var heldAct: BearAct.Info? {
        guard let a = info, a.action != .worn, phase == .work || phase == .present else { return nil }
        return a
    }

    /// Posture (vitals), paw/gaze (focus) and form (life, ring, fx) applied to the local face's pose.
    public func apply(to p: inout BearPose) {
        let v = scene.vitals
        if let en = v.energy {
            p.hy += (1 - en) * 8
            let k = BearPropKit.lerp(0.62, 1, en)
            p.openL *= k; p.openR *= k
        }
        if let st = v.strain {
            p.earDrop = max(p.earDrop, st * 0.6)
            if st > 0.4 && !p.fx.contains("sweat") { p.fx.append("sweat") }
        }
        if let cf = v.confidence { p.sparkle *= BearPropKit.lerp(0.7, 1.5, cf) }
        let form = self.form
        if form.life == 0 {
            p.openL = 1; p.openR = 1; p.sq = 0; p.hy = 0; p.rot = 0; p.fx = []
        }
        if let ring = form.ring { p.ring = BearPalette.parse(ring); p.ringHex = ring }
        if let fx = form.fx, p.fx.isEmpty { p.fx.append(fx) }
        if let a = heldAct {
            let work = phase == .work
            p.paw = 1; p.pawX = a.grip.x; p.pawY = a.grip.y - 82
            if work {
                p.gx = BearPropKit.lerp(p.gx, a.gaze.x * 6, 0.85); p.gy = BearPropKit.lerp(p.gy, a.gaze.y * 6, 0.85)
                p.browOp = max(p.browOp, 0.5); p.browAng = 0.2 * 0.5 * 180 / .pi
            }
            if a.action == .offer || phase == .present {
                p.gx *= 0.2; p.gy *= 0.2; p.browOp = 0.6; p.browAng = -0.3 * 0.5 * 180 / .pi; p.mc = max(p.mc, 0.7)
            }
        }
    }

    // MARK: recorded layers

    /// Behind the ears (head space): the guardian's shield.
    public func backOps() -> [BearOp] {
        guard form.wear.contains(.shield) else { return [] }
        let c = BearCtx(); BearPropKit.costume(.shield, c, t: animT); return c.ops
    }

    /// Over the features (head space): worn props, the form's costume, then the held prop.
    public func frontOps() -> [BearOp] {
        let c = BearCtx()
        if let a = info, a.action == .worn, phase != .none { BearPropKit.costume(.headphones, c, t: animT) }
        for w in form.wear where w != .shield { BearPropKit.costume(w, c, t: animT) }
        if let a = heldAct { BearPaw.held(c, act: a, focusProgress: focusProgress, phase: phase, t: animT) }
        return c.ops
    }

    /// The set-down prop (bear stage space).
    public func restingOps() -> [BearOp] {
        guard let a = info, a.action != .worn, phase == .rest else { return [] }
        let c = BearCtx(); BearPaw.resting(c, prop: a.prop, progress: focusProgress); return c.ops
    }

    var focusProgress: Double? { scene.focus.flatMap { f in scene.tasks.first { $0.id == f.task }?.progress } }

    public func orbitOps(back: Bool) -> [BearOp] {
        let c = BearCtx()
        BearOrbit.draw(c, scene: scene, angle: angle, lod: lod, back: back, now: animT, ages: ages)
        return c.ops
    }

    public func flagOps() -> [BearOp] {
        guard scene.vitals.waiting > 0 else { return [] }
        let c = BearCtx(); BearFlag.draw(c, count: scene.vitals.waiting, now: animT, lod: lod); return c.ops
    }

    /// The bear's stage transform: smaller, centred on the orbit.
    public static var bearTransform: CGAffineTransform {
        let k = bearScale
        return CGAffineTransform(translationX: -180, y: -192).concatenating(CGAffineTransform(scaleX: k, y: k))
            .concatenating(CGAffineTransform(translationX: 180, y: orbitCenterY))
    }
}

// MARK: - orbit clock

/// Integrates the orbit's angular speed over real time so a change of load never jumps the tokens.
public final class BearOrbitClock {
    public private(set) var angle = 0.0
    private var last: Double?
    private var born: [String: Double] = [:], doneAt: [String: Double] = [:]
    private var seeded = false
    public init() {}

    /// Spawn and pop timing for this scene's tasks. The first scene seen is "already here" (no spawn, no pop); later
    /// new ids are blown from the mouth, and a task turning done pops once.
    public func observe(_ scene: BearScene, now: Double) -> [String: BearTaskAge] {
        let ids = Set(scene.tasks.map(\.id))
        born = born.filter { ids.contains($0.key) }; doneAt = doneAt.filter { ids.contains($0.key) }
        var out: [String: BearTaskAge] = [:]
        for t in scene.tasks {
            if born[t.id] == nil { born[t.id] = seeded ? now : now - 99 }
            if t.state == .done, doneAt[t.id] == nil { doneAt[t.id] = seeded ? now : now - 99 }
            out[t.id] = BearTaskAge(age: now - born[t.id]!, popAge: t.state == .done ? now - doneAt[t.id]! : nil)
        }
        seeded = true
        return out
    }

    @discardableResult
    public func advance(now: Double, load: Int, reduceMotion: Bool) -> Double {
        defer { last = now }
        guard let l = last, !reduceMotion else { return angle }
        let dt = min(max(now - l, 0), 0.5)
        angle = (angle + dt * BearOrbit.speed(load: load)).truncatingRemainder(dividingBy: BearPropKit.TAU)
        return angle
    }
}
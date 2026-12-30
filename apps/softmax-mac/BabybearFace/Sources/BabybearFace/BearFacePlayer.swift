import CoreGraphics
import Foundation
import SwiftUI

/// The face state machine (bearface.js Machine): a continuous state, one-shot beats that return to it after their
/// `_beats` duration, and a 0.22 s cross-fade on every switch (eye shapes flip halfway).
public final class BearFacePlayer {
    public static let blendSeconds = 0.22
    public let library: BearLibrary
    public private(set) var base = "idle"
    private var cur: BearExpression?
    private var prev: BearExpression?
    private var start = 0.0, prevStart = 0.0, switchAt = -1.0
    private var beatEnd: Double?
    private var requested: String?
    private var animationSequence = 0

    // feature: face.idle-antics
    /// While on, holding `idle` with no beat playing plays one of `library.idleAntics` every `anticGap` seconds
    /// (a fresh draw each time), never the same one twice in a row. Off by default: stills and the parity golden
    /// see the plain machine; BearFaceView turns it on while the face is visible and Reduce Motion is off.
    public var antics = false {
        didSet { if !antics { nextAntic = nil } }
    }
    public static let anticGap: ClosedRange<Double> = 15...35
    /// 0..<1 draws for the gap and the pick; tests inject a fixed sequence.
    public var random: () -> Double = { Double.random(in: 0..<1) }
    public private(set) var lastAntic: String?
    private var nextAntic: Double?
    /// The beat playing now is an idle antic (a state change cuts it).
    public private(set) var inAntic = false

    public init(library: BearLibrary = .shared) { self.library = library }

    /// When the next idle antic is due (nil: not idle, off, or a beat is playing).
    public var nextAnticAt: Double? { nextAntic }

    private func gap() -> Double {
        let g = Self.anticGap
        return g.lowerBound + (g.upperBound - g.lowerBound) * min(max(random(), 0), 0.999_999)
    }

    private func pickAntic() -> String? {
        let choices = library.idleAntics.filter { $0 != lastAntic }
        let pool = choices.isEmpty ? library.idleAntics : choices
        guard !pool.isEmpty else { return nil }
        return pool[min(pool.count - 1, Int(min(max(random(), 0), 0.999_999) * Double(pool.count)))]
    }

    /// Schedules and fires idle antics; called at the top of every frame. Leaving idle, a beat (an antic or any
    /// other) or turning antics off clears the schedule, so the next gap counts from when the bear settles again.
    private func tickAntics(_ now: Double) {
        guard antics, base == "idle", beatEnd == nil, !library.idleAntics.isEmpty else { nextAntic = nil; return }
        guard let due = nextAntic else { nextAntic = now + gap(); return }
        guard now >= due, let name = pickAntic() else { return }
        lastAntic = name
        nextAntic = nil
        beat(name, now: now)
        inAntic = true
    }

    /// The face on screen now (after aliases and fallbacks).
    public var showing: String? { cur?.name }
    public var inBeat: Bool { beatEnd != nil }

    private func go(_ name: String, _ now: Double) {
        let e = library.resolve(name)
        if let c = cur { prev = c; prevStart = start; switchAt = now }
        cur = e; start = now
    }

    /// Hold a continuous state. During a beat the new state starts when the beat ends; an idle antic is cut short
    /// instead, so the bear never finishes a yawn while someone is talking to it.
    public func set(state: String, now: Double) {
        if inAntic && state != base { beatEnd = nil; inAntic = false }
        if state == base && cur != nil && beatEnd == nil { return }
        base = state
        if beatEnd == nil { go(state, now) }
    }

    /// Play a one-shot (perk, yes, time, lights, oops, question, poke, ...), then return to the state.
    public func beat(_ name: String, now: Double) {
        let e = library.resolve(name)
        let dur = library.beats[name] ?? library.beats[e.name] ?? (e.dur > 0 ? e.dur : 1)
        go(name, now)
        beatEnd = now + dur
        inAntic = false
    }

    public func frame(now: Double, level: Double?) -> BearPose {
        if let end = beatEnd, now >= end { beatEnd = nil; inAntic = false; go(base, now) }
        tickAntics(now)
        if cur == nil { go(base, now) }
        var p = BearFaceRig.pose(cur!, now - start, level, clock: now)
        if let pr = prev, now - switchAt < Self.blendSeconds {
            p = BearFaceRig.blend(BearFaceRig.pose(pr, now - prevStart, level, clock: now), p, (now - switchAt) / Self.blendSeconds)
        }
        return p
    }

    /// v1 API (BearFaceView): `name` is the state to hold; a change switches to it. `settled` skips the cross-fade,
    /// for a still frame that nothing will redraw.
    public func frame(_ name: String, now: Double, level: Double?, settled: Bool = false, animationSequence: Int = 0) -> BearPose {
        // The driver owns gesture lifetime; its event identity restarts even an
        // identical requested expression without creating a second beat timer.
        if animationSequence != self.animationSequence {
            self.animationSequence = animationSequence
            beatEnd = nil; inAntic = false
            base = name; requested = name
            go(name, now)
        }
        if name != requested { requested = name; set(state: name, now: now) }
        if settled { prev = nil }
        return frame(now: now, level: level)
    }
}

import CoreGraphics
import Foundation
import SwiftUI

public enum BearEase: String {
    case lin, io, out, `in`, back, step
    public func callAsFunction(_ t: Double) -> Double {
        switch self {
        case .lin: return t
        case .io: return 0.5 - 0.5 * cos(.pi * t)
        case .out: return 1 - (1 - t) * (1 - t)
        case .in: return t * t
        case .back:
            let s = 1.70158, u = t - 1
            return u * u * ((s + 1) * u + s) + 1
        case .step: return t < 1 ? 0 : 1
        }
    }
}

public struct BearTrack {
    public var key: String
    public var times: [Double]
    public var values: [Double]
    public var eases: [BearEase]
    public var strings: [String]?

    init?(key: String, raw: Any) {
        guard let rows = raw as? [[Any]], !rows.isEmpty else { return nil }
        self.key = key
        times = []; values = []; eases = []
        let isString = rows[0].count > 1 && rows[0][1] is String
        var strs: [String] = []
        for r in rows {
            guard r.count >= 2, let t = (r[0] as? NSNumber)?.doubleValue else { return nil }
            times.append(t)
            if isString {
                strs.append(r[1] as? String ?? "")
                values.append(0)
            } else {
                values.append((r[1] as? NSNumber)?.doubleValue ?? 0)
            }
            eases.append(r.count > 2 ? BearEase(rawValue: r[2] as? String ?? "") ?? .io : .io)
        }
        strings = isString ? strs : nil
    }

    public func sampleString(_ t: Double) -> String {
        guard let s = strings else { return "" }
        var v = s[0]
        for i in times.indices where t >= times[i] { v = s[i] }
        return v
    }

    public func sample(_ t: Double) -> Double {
        if t <= times[0] { return values[0] }
        for i in 1..<times.count {
            let t1 = times[i]
            if t <= t1 {
                let t0 = times[i - 1], v0 = values[i - 1], v1 = values[i]
                let u = t1 == t0 ? 1 : (t - t0) / (t1 - t0)
                return v0 + (v1 - v0) * eases[i](u)
            }
        }
        return values[values.count - 1]
    }

    public func apply(_ p: inout BearPose, _ t: Double) {
        if strings != nil { p.set(key, sampleString(t)) }
        else if let k = BearPose.numeric[key] { p[keyPath: k] = sample(t) }
    }
}

/// One `waves` term: a * fn(w * time + phase) * exp(-decay * time), added on top of pose/tracks.
public struct BearWave {
    public var key: String
    public var fn: String
    public var a = 0.0, w = 0.0, phase = 0.0, decay = 0.0

    init?(key: String, raw: Any) {
        guard let r = raw as? [Any], let fn = r.first as? String else { return nil }
        let n = r.dropFirst().map { ($0 as? NSNumber)?.doubleValue ?? 0 }
        self.key = key; self.fn = fn
        if n.count > 0 { a = n[0] }
        if n.count > 1 { w = n[1] }
        if n.count > 2 { phase = n[2] }
        if n.count > 3 { decay = n[3] }
    }

    public func value(_ time: Double, level: Double) -> Double {
        let x = w * time + phase
        let v: Double
        switch fn {
        case "sin": v = sin(x)
        case "cos": v = cos(x)
        case "abs": v = abs(sin(x))
        case "pos": v = max(0, sin(x))
        case "noise": v = BearFaceRig.noise(x) * 2 - 1
        case "level": v = level
        default: v = 1
        }
        return a * v * (decay != 0 ? exp(-decay * time) : 1)
    }
}

public struct BearExpression {
    public var name: String
    public var dur: Double
    public var base: BearPose
    public var tracks: [BearTrack]
    public var waves: [BearWave]
    public var fx: [String]

    /// `raw` is one expressions.json entry; its `v2` block (if any) replaces the v1 dur/pose/tracks/waves/fx.
    public init(name: String, raw entry: [String: Any]) {
        var raw = entry
        if let v2 = entry["v2"] as? [String: Any] { for (k, v) in v2 { raw[k] = v } }
        self.name = name
        dur = (raw["dur"] as? NSNumber)?.doubleValue ?? 0
        var b = BearPose()
        if let pose = raw["pose"] as? [String: Any] { for (k, v) in pose { b.set(k, v) } }
        base = b
        tracks = ((raw["tracks"] as? [String: Any]) ?? [:]).sorted { $0.key < $1.key }
            .compactMap { BearTrack(key: $0.key, raw: $0.value) }
        waves = ((raw["waves"] as? [String: Any]) ?? [:]).sorted { $0.key < $1.key }
            .flatMap { kv in ((kv.value as? [Any]) ?? []).compactMap { BearWave(key: kv.key, raw: $0) } }
        fx = raw["fx"] as? [String] ?? []
    }
}

public struct BearLibrary {
    public var expressions: [String: BearExpression] = [:]
    public var fallbacks: [String: [String]] = [:]
    /// One-shot durations (`_beats`): a beat plays once, then the player returns to its state.
    public var beats: [String: Double] = [:]
    /// Contract names that map to another key (`_aliases`, e.g. sleep -> sleeping).
    public var aliases: [String: String] = [:]
    // feature: face.idle-antics
    /// Beats the player may play on its own while it holds idle (`_idle_antics`), in file order.
    public var idleAntics: [String] = []

    public init(json: [String: Any]) {
        for (k, v) in json where !k.hasPrefix("_") {
            if let d = v as? [String: Any] { expressions[k] = BearExpression(name: k, raw: d) }
        }
        fallbacks = json["_fallbacks"] as? [String: [String]] ?? [:]
        beats = ((json["_beats"] as? [String: Any]) ?? [:]).compactMapValues { ($0 as? NSNumber)?.doubleValue }
        aliases = json["_aliases"] as? [String: String] ?? [:]
        idleAntics = (json["_idle_antics"] as? [String] ?? []).filter { expressions[$0] != nil }
    }

    public static let shared = BearLibrary(json: BearFaceData.load())
    public static let blank = BearExpression(name: "idle", raw: [:])

    /// The expression itself, else its first available `_fallbacks` alternative, else idle.
    public func resolve(_ name: String) -> BearExpression {
        let name = aliases[name] ?? name
        if let e = expressions[name] { return e }
        for alt in fallbacks[name] ?? [] { if let e = expressions[alt] { return e } }
        return expressions["idle"] ?? BearLibrary.blank
    }
}

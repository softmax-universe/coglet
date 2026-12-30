import Foundation

/// behaviors.json, decoded. See README.md for the format.
public final class BearBehaviors {
    struct Channel: Decodable { let name: String; let rest, hz, damp, antic: Double }
    struct Pair: Decodable { let t, v: Double; init(from d: Decoder) throws { var c = try d.unkeyedContainer(); t = try c.decode(Double.self); v = try c.decode(Double.self) } }
    struct ArmKey: Decodable {
        let t: Double, point: String, d, palm: SIMD3<Double>
        init(from dec: Decoder) throws {
            var c = try dec.unkeyedContainer(); func n() throws -> Double { try c.decode(Double.self) }
            t = try n(); point = try c.decode(String.self); d = SIMD3(try n(), try n(), try n()); palm = SIMD3(try n(), try n(), try n())
        }
    }
    struct Wave: Decodable {
        let channel: String, amp, hz: Double, t0, t1: Double?, phase: Double
        init(from dec: Decoder) throws {
            var c = try dec.unkeyedContainer(); channel = try c.decode(String.self); amp = try c.decode(Double.self); hz = try c.decode(Double.self)
            t0 = try c.decode(Double?.self); t1 = try c.decode(Double?.self); phase = try c.decode(Double.self)
        }
    }
    struct PropUse: Decodable {
        let name: String, from: Double, to: Double?
        init(from dec: Decoder) throws { var c = try dec.unkeyedContainer(); name = try c.decode(String.self); from = try c.decode(Double.self); to = try c.decode(Double?.self) }
    }
    struct Step: Decodable { let name: String, seconds: Double; init(from d: Decoder) throws { var c = try d.unkeyedContainer(); name = try c.decode(String.self); seconds = try c.decode(Double.self) } }
    public struct Behavior: Decodable {
        public let name, group, about: String, length: Double, loop: Bool, intensity: Double, next: String?
        let keys: [String: [Pair]]?, arms: [String: [ArmKey]]?, waves: [Wave]?, blinks: [Double]?, props: [PropUse]?, speech: Bool?, steps: [Step]?
    }
    struct Osc: Decodable { let g: String, a, hz, ph: Double; init(from d: Decoder) throws { var c = try d.unkeyedContainer(); g = try c.decode(String.self); a = try c.decode(Double.self); hz = try c.decode(Double.self); ph = try c.decode(Double.self) } }
    struct Chan: Decodable {
        let g, channel: String, gain: Double?   // nil = the eye spacing of this bear
        init(from d: Decoder) throws { var c = try d.unkeyedContainer(); g = try c.decode(String.self); channel = try c.decode(String.self); if let v = try? c.decode(Double.self) { gain = v } else { gain = nil } }
    }
    struct Flow: Decodable { let per, ph: Double, to, sway, grow: [Double], arc: Double? }
    struct Scales: Decodable { let per: Double, s: [[Double]], ph: Double?, axis: String? }
    struct Node: Decodable {
        let mesh, pt: String, at: [Double], rot: [Double]?, scl: Double?, up: Int?, osc: [Osc]?, chan: [Chan]?, spin, orbit: [Double]?, flow: Flow?, keys: Scales?, pop, len: Double?
        let centre, tick: Int?
    }
    struct Prop: Decodable { let nodes: [Node] }
    struct Sound: Decodable { let mouth: String, amount: Double; init(from d: Decoder) throws { var c = try d.unkeyedContainer(); mouth = try c.decode(String.self); amount = try c.decode(Double.self) } }
    struct Speech: Decodable { let slot: Double, track: [Sound] }
    struct File: Decodable { let channels: [Channel], breath: Double, speech: Speech, signatures: [String: [String: String]], aliases: [String: String], behaviors: [Behavior], props: [String: Prop] }

    let f: File
    let index: [String: Int]            // channel name -> number
    private let byName: [String: Behavior]
    public var channelNames: [String] { f.channels.map(\.name) }
    public var all: [Behavior] { f.behaviors }
    public init(url: URL) throws {
        f = try JSONDecoder().decode(File.self, from: Data(contentsOf: url))
        index = Dictionary(uniqueKeysWithValues: f.channels.enumerated().map { ($1.name, $0) })
        byName = Dictionary(uniqueKeysWithValues: f.behaviors.map { ($0.name, $0) })
    }
    /// Follows aliases ("typing" -> "working") and a bear's own version of a behaviour ("thinking" -> its thinking idea). Unknown names give idle.
    public func find(_ name: String, bear: Int) -> Behavior {
        var n = f.aliases[name] ?? name
        n = f.signatures[n]?[String(bear)] ?? n
        return byName[n] ?? byName["idle"]!
    }
    public func has(_ name: String) -> Bool { byName[f.aliases[name] ?? name] != nil }
}

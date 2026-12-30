// Runs BearKit's own Player and Rig and prints what they give, for bears-3d.test.mjs.
import Foundation
struct Case: Codable { let bear: Int, name: String, play: Bool, seconds: Double, level: Double?, gaze: [Double]? }
let cases = [
    Case(bear: 1, name: "idle", play: false, seconds: 3.6, level: nil, gaze: nil),
    Case(bear: 5, name: "hello", play: true, seconds: 1.2, level: nil, gaze: nil),
    Case(bear: 10, name: "sleepy", play: false, seconds: 5.5, level: nil, gaze: nil),
    Case(bear: 7, name: "speaking", play: false, seconds: 2.3, level: 0.7, gaze: [0.6, -0.4]),
    Case(bear: 3, name: "thinking", play: false, seconds: 4.0, level: nil, gaze: nil),
    Case(bear: 2, name: "dance", play: false, seconds: 2.7, level: nil, gaze: nil),
    Case(bear: 9, name: "long-wait", play: false, seconds: 14.0, level: nil, gaze: nil),
]
let args = CommandLine.arguments
let library = try BearBehaviors(url: URL(fileURLWithPath: args[1]))
func round5(_ x: Double) -> Double { (x * 1e5).rounded() / 1e5 }
func m16(_ m: M4) -> [Double] { let (a, b, c, d) = m.columns; return [a, b, c, d].flatMap { [$0.x, $0.y, $0.z, $0.w] }.map(round5) }
func v3(_ v: V3) -> [Double] { [v.x, v.y, v.z].map(round5) }
var out: [[String: Any]] = []
for c in cases {
    let h = try JSONDecoder().decode(BearHeader.self, from: Data(contentsOf: URL(fileURLWithPath: "\(args[2])/\(c.bear).json")))
    let p = BearPlayer(library, points: h.points, num: c.bear, skip: Set(h.skipProps))
    p.level = c.level; p.gaze = c.gaze.map { SIMD2($0[0], $0[1]) }
    if c.play { p.play(c.name) } else { p.setBase(c.name) }
    for _ in 0..<Int(c.seconds * 240) { p.stepOnce() }
    let P = Rig(h, library).pose(p.values, props: p.props)
    var row = try JSONSerialization.jsonObject(with: JSONEncoder().encode(c)) as! [String: Any]
    row["values"] = p.values.map(round5)
    row["nodes"] = P.nodes.map(m16)
    row["arms"] = P.arms.map { ["elbow": v3($0.elbow), "stretch": round5($0.stretch), "upper": [$0.upper.vector.x, $0.upper.vector.y, $0.upper.vector.z, $0.upper.vector.w].map(round5), "lower": [$0.lower.vector.x, $0.lower.vector.y, $0.lower.vector.z, $0.lower.vector.w].map(round5)] as [String: Any] }
    row["morph"] = P.morph.map { round5(Double($0)) }
    row["balls"] = P.balls.map { [$0.x, $0.y, $0.z, $0.w].map(round5) }
    row["props"] = P.props.map { ["mesh": $0.mesh, "m": m16($0.m)] as [String: Any] }
    out.append(row)
}
print(String(data: try JSONSerialization.data(withJSONObject: out, options: [.sortedKeys]), encoding: .utf8)!)

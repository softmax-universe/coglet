import CoreGraphics
import Foundation
import SwiftUI

// `BearShot` converts a BearPose (v1 units: degrees, gaze in px) once per frame to the v2 board's units.

/// One frame in the units of the v2 board (pose.js): radians, gaze -1...1, brow offsets in px.
public struct BearShot: Equatable {
    public var hx = 0.0, hy = 0.0, rot = 0.0, yaw = 0.0, scaleX = 1.0, scaleY = 1.0
    /// Ear rotation in radians as drawn on screen (left ear negative = outward), plus the 0...1 droop.
    public var earL = 0.0, earR = 0.0, earDrop = 0.0
    public var eyeL = "open", eyeR = "open", openL = 1.0, openR = 1.0, eyeSize = 1.0
    public var gx = 0.0, gy = 0.0, sparkle = 1.0, lid = 0.0, lidAng = 0.0
    /// Brow opacity, rotation (radians, mirrored per side) and vertical offsets in px.
    public var browOp = 0.0, browRot = 0.0, browL = 0.0, browR = 0.0
    public var mouth = "shape", mx = 0.0, mOpen = 0.0, mSmile = 0.6, mWide = 1.0, tongue = 0.0
    public var blush = 0.35, glow = 0.0, paw = 0.0, pawX = 62.0, pawY = 0.0
    public var time = 0.0, t = 0.0, dur = 1.0, fx: [String] = []

    public var badge: BearForeheadBadge? = nil

    public init() {}

    public init(_ p: BearPose) {
        hx = p.hx; hy = p.hy; rot = p.rotRadians; yaw = max(-0.4, min(0.4, p.yaw))
        scaleX = p.scaleX; scaleY = p.scaleY
        earL = p.earL * .pi / 180; earR = p.earR * .pi / 180; earDrop = max(0, min(1, p.earDrop))
        eyeL = p.eyeL; eyeR = p.eyeR; openL = p.openL; openR = p.openR; eyeSize = p.eyeSize
        gx = p.gx / 6; gy = p.gy / 6; sparkle = p.sparkle; lid = p.lid; lidAng = p.lidAng
        browOp = p.browOp; browRot = p.browAng * .pi / 180; browL = p.browY + p.browLY; browR = p.browY + p.browRY
        mouth = p.mouth; mx = p.mx; mOpen = max(0, p.mOpen); mSmile = p.mSmile; mWide = max(0.2, p.mWide); tongue = p.tongue
        blush = p.blush; glow = max(0, min(1, p.glow)); paw = max(0, min(1, p.paw)); pawX = p.pawX; pawY = p.pawY
        time = p.time; t = p.t; dur = p.dur; fx = p.fx; badge = p.badge
    }

    /// Feature x after yaw: features slide toward the turned side and the far side compresses.
    public func fxx(_ x: Double) -> Double { x + yaw * 34 + (x * yaw > 0 ? -abs(x) * abs(yaw) * 0.25 : 0) }

    private static func q(_ h: inout Hasher, _ vals: [Double], _ step: Double = 1000) {
        // Doubles, not Int: `time` * 60 overflows a 32-bit Int on arm64_32 watches and traps (BB-1137).
        for v in vals { h.combine(v.isFinite ? (v * step).rounded() : 0) }
    }
    /// Shapes and fx that move with time alone.
    var timeDriven: Bool {
        !fx.isEmpty || ["heart", "star", "spiral"].contains(eyeL) || ["heart", "star", "spiral"].contains(eyeR) || mouth == "wavy"
    }

    /// Everything the Plush frame draws, quantized: an unchanged key means an identical picture (frame policy:
    /// skip the draw).
    public func frameKey(_ p: BearPose) -> Int {
        var h = Hasher()
        BearShot.q(&h, [hx, hy, rot, yaw, scaleX, scaleY, earL, earR, earDrop, openL, openR, eyeSize, gx, gy, sparkle, lid,
                        lidAng, browOp, browRot, browL, browR, mx, mOpen, mSmile, mWide, tongue, blush, glow, paw, pawX, pawY, p.ringOp])
        h.combine(eyeL); h.combine(eyeR); h.combine(mouth); h.combine(p.ringHex); h.combine(fx); h.combine(badge)
        if timeDriven { BearShot.q(&h, [time], 60) }
        return h.finalize()
    }

    /// The Clay backdrop (ring + contact shadow).
    public func backdropKey(_ p: BearPose) -> Int {
        var h = Hasher()
        BearShot.q(&h, [hx, hy, p.ringOp], 100); h.combine(p.ringHex)
        return h.finalize()
    }

    /// The Clay fx overlay.
    public var overlayKey: Int {
        var h = Hasher()
        h.combine(fx); h.combine(badge)
        if !fx.isEmpty || badge != nil {
            BearShot.q(&h, [time], 60)
            BearShot.q(&h, [hx, hy, rot, yaw, scaleX, scaleY, paw, pawX, pawY, glow, gx, mx, t], 100)
        }
        return h.finalize()
    }

    /// The v2 eye vocabulary. v1 names map to the nearest v2 shape; the rest keep their v1 drawing.
    public static func shape(_ s: String) -> String {
        switch s {
        case "squint": return "laugh"
        case "wide": return "open"
        default: return s
        }
    }
}

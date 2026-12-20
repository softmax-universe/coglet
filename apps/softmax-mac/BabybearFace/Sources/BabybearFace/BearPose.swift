import CoreGraphics
import Foundation
import SwiftUI

/// One frame's parameters (BearFace.DEFAULTS plus the pose()-computed t/time/dur). Pose v2 (design §1) adds the
/// sq/yaw/earDrop/glow/paw channels; shared channels keep the v1 units (rot and ears in degrees, gaze in px).
public struct BearForeheadBadge: Equatable, Hashable, Sendable {
    public var symbol: String
    public var label: String
    public init(symbol: String, label: String = "") { self.symbol = symbol; self.label = label }
    public static let minecraft = BearForeheadBadge(symbol: "M", label: "Minecraft")
}

public struct BearPose {
    public var badge: BearForeheadBadge? = nil
    public init() {}
    public var hx = 0.0, hy = 0.0, rot = 0.0, sx = 1.0, sy = 1.0, earL = 0.0, earR = 0.0
    public var eyeL = "open", eyeR = "open"
    public var openL = 1.0, openR = 1.0, eyeSize = 1.0, gx = 0.0, gy = 0.0, sparkle = 1.0
    public var lid = 0.0, lidAng = 0.0, browOp = 0.0, browY = 0.0, browAng = 0.0, browLY = 0.0, browRY = 0.0
    public var mouth = "shape", mx = 0.0, mw = 24.0, mo = 0.0, mc = 0.6, tongue = 0.0, talk = 0.0
    public var blush = 0.35, ring = BearPalette.hex(0xff3d9a), ringOp = 0.18, fx: [String] = []
    public var blink = 1.0, breathe = 1.0, spin = 0.0
    public var sq = 0.0, yaw = 0.0, earDrop = 0.0, glow = 0.0, paw = 0.0, pawX = 62.0, pawY = 0.0, life = 1.0
    public var ringHex = "#ff3d9a"
    public var t = 0.0, time = 0.0, dur = 1.0

    /// Head scale after squash (sx*(1-0.6sq), sy*(1+sq)).
    public var scaleX: Double { sx * (1 - 0.6 * sq) }
    public var scaleY: Double { sy * (1 + sq) }
    /// Contract names (design §1) for the v1 mouth channels: mOpen = mo, mSmile = mc, mWide = mw / 24.
    public var mOpen: Double { mo }
    public var mSmile: Double { mc }
    public var mWide: Double { mw / 24 }
    public var rotRadians: Double { rot * .pi / 180 }

    public static let numeric: [String: WritableKeyPath<BearPose, Double>] = [
        "hx": \.hx, "hy": \.hy, "rot": \.rot, "sx": \.sx, "sy": \.sy, "earL": \.earL, "earR": \.earR,
        "openL": \.openL, "openR": \.openR, "eyeSize": \.eyeSize, "gx": \.gx, "gy": \.gy, "sparkle": \.sparkle,
        "lid": \.lid, "lidAng": \.lidAng, "browOp": \.browOp, "browY": \.browY, "browAng": \.browAng,
        "browLY": \.browLY, "browRY": \.browRY, "mx": \.mx, "mw": \.mw, "mo": \.mo, "mc": \.mc,
        "tongue": \.tongue, "talk": \.talk, "blush": \.blush, "ringOp": \.ringOp, "blink": \.blink,
        "breathe": \.breathe, "spin": \.spin,
        "sq": \.sq, "yaw": \.yaw, "earDrop": \.earDrop, "glow": \.glow, "paw": \.paw, "pawX": \.pawX, "pawY": \.pawY,
        "life": \.life,
    ]
    /// Blended numerics (JS blend: every numeric key except t/time; dur included).
    public static let blended: [WritableKeyPath<BearPose, Double>] = Array(numeric.values) + [\.dur]

    public var isFinite: Bool {
        BearPose.blended.allSatisfy { self[keyPath: $0].isFinite } && t.isFinite && time.isFinite
    }

    public mutating func set(_ key: String, _ value: Any) {
        if let k = BearPose.numeric[key], let n = value as? NSNumber { self[keyPath: k] = n.doubleValue; return }
        guard let s = value as? String else { return }
        switch key {
        case "eyeL": eyeL = s
        case "eyeR": eyeR = s
        case "mouth": mouth = s
        case "ring": ring = BearPalette.parse(s); ringHex = s.lowercased()
        default: break
        }
    }
}

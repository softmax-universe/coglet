import CoreGraphics
import Foundation
import SwiftUI

public enum BearPalette {
    public static func hex(_ v: UInt32, _ a: Double = 1) -> Color {
        Color(.sRGB, red: Double((v >> 16) & 0xff) / 255, green: Double((v >> 8) & 0xff) / 255,
              blue: Double(v & 0xff) / 255, opacity: a)
    }
    /// Parses "#rrggbb" (the only form expressions.json uses); anything else is the default ring pink.
    public static func parse(_ s: String) -> Color {
        var t = s.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("#") { t.removeFirst() }
        if t.count == 3 { t = t.map { "\($0)\($0)" }.joined() }
        guard t.count == 6, let v = UInt32(t, radix: 16) else { return hex(0xff3d9a) }
        return hex(v)
    }

    public static let bg0: UInt32 = 0x241a2e, bg1: UInt32 = 0x0c0911
    public static let fur: UInt32 = 0xb27a4c, furHi: UInt32 = 0xc9935f
    public static let furLo = hex(0x8f5d37), ear = hex(0xf2b8a8), muzzle = hex(0xf3d9b5), nose = hex(0x3b2418)
    public static let ink = hex(0x2b1a12), brow = hex(0x6b4428), blush = hex(0xff7aa8), mouth = hex(0x7a2e2a)
    public static let tongue = hex(0xff8a9a), white = hex(0xffffff), heart = hex(0xff4f8b), star = hex(0xffd166)
    public static let tear = hex(0x7cc8ff), vein = hex(0xff4d4d), fx = hex(0xfff3e0), antenna = hex(0xd9cfc5)
    public static let cover = hex(0x3f6fb5), coverLo = hex(0x2c4f86), page = hex(0xfbf3e0), pageLine = hex(0xc9b99a)
    public static let starEdge = hex(0xe09a20), blushLine = hex(0xff4f8b), tongueLine = hex(0xe0607a)
    public static let bubbleFill = Color(.sRGB, red: 170 / 255, green: 220 / 255, blue: 1, opacity: 0.35)
    public static let bubbleEdge = hex(0xcfeaff), sweatHi = hex(0xe6f5ff)
    public static let gleam80 = Color(.sRGB, red: 1, green: 1, blue: 1, opacity: 0.8)
    public static let gleam55 = Color(.sRGB, red: 1, green: 1, blue: 1, opacity: 0.55)

    // Native SwiftUI gradients: a Canvas that calls withCGContext (CoreGraphics) drew a black screen on a real
    // Apple Watch (Series 6) while the simulator and the app-switcher snapshot showed the bear.
    public static let bgGradient = Gradient(colors: [hex(bg0), hex(bg1)])
    public static let headGradient = Gradient(colors: [hex(furHi), hex(fur)])
}

import AppKit
import SwiftUI

/// The app's theme for overlay cards: what `SoftmaxWindowRoot` gives a window, read once per shown
/// card. The card sets its own view appearance, because `preferredColorScheme` would restyle the
/// overlay panel that every card on the display shares.
extension OverlayCardStyle {
    static func softmax(defaults: UserDefaults = .standard) -> OverlayCardStyle {
        let appearance: NSAppearance.Name? = switch defaults.string(forKey: "appearance") {
        case "Dark": .darkAqua
        case "Light": .aqua
        default: nil
        }
        typealias Light = SoftmaxDesignTokens.Light
        typealias Dark = SoftmaxDesignTokens.Dark
        return OverlayCardStyle(
            textScale: defaults.object(forKey: "textScale") == nil ? 1 : defaults.double(forKey: "textScale"),
            appearance: appearance,
            light: OverlayCardPalette(background: Light.background, ink: Light.ink, accent: Light.accent,
                                      accentInk: Light.accentInk, border: Light.border),
            dark: OverlayCardPalette(background: Dark.background, ink: Dark.ink, accent: Dark.accent,
                                     accentInk: Dark.accentInk, border: Dark.border))
    }
}

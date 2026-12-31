import AppKit
import SoftmaxCore

/// Artwork only: never changes which places may appear in the row.
@MainActor
enum CompanionIconArtwork {
    enum Tile { case minecraft, mindustry, computer, letter }

    static func tile(for icon: CompanionAppIcon) -> Tile {
        if icon.id == CompanionApps.computerID { return .computer }
        // A website never inherits a local game's artwork.
        guard icon.place == nil || icon.place?.id == "app:\(icon.id)" else { return .letter }
        switch icon.id {
        case CompanionApps.minecraftDomain: return .minecraft
        case CompanionApps.mindustryDomain: return .mindustry
        default: return .letter
        }
    }

    static func nativeApp(for icon: CompanionAppIcon, context: CompanionAppContext) -> RunningCompanionApp? {
        guard icon.id != CompanionApps.computerID, let app = icon.app,
              !app.bundleID.hasPrefix("java:") else { return nil }
        if let place = icon.place {
            guard (place.isRuntimeApp || place.id == "app:\(icon.id)"),
                  context.running.contains(app) || context.foreground == app,
                  (place.isRuntimeApp ? place.id == "app:runtime:\(app.bundleID)" :
                   (context.domainByBundleID[app.bundleID] ?? CompanionApps.domain(bundleID: app.bundleID)) == icon.id)
            else { return nil }
        }
        return app
    }

    static func image(for icon: CompanionAppIcon, context: CompanionAppContext,
                      native: (RunningCompanionApp) -> NSImage?) -> NSImage? {
        if let bytes = icon.place?.icon, let image = NSImage(data: bytes), image.isValid { return image }
        guard let app = nativeApp(for: icon, context: context) else { return nil }
        return native(app)
    }
}

import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class CompanionIconArtworkTests: XCTestCase {
    private let babybear = RunningCompanionApp(bundleID: "com.example.babybear", name: "Babybear", pid: 42)

    private func context(_ app: RunningCompanionApp, domain: String, front: Bool, bytes: Data?) -> CompanionAppContext {
        var context = CompanionAppContext(foreground: app, running: [app])
        context.routerReported(places: [.init(id: "app:\(domain)", name: domain, icon: bytes, inFront: true)])
        if !front {
            context.updateApps(from: .init(foreground: nil, running: [app]))
            context.routerReported(places: [.init(id: "app:\(domain)", name: domain, icon: bytes, inFront: false)])
        }
        return context
    }

    func testAppPlacesUseNativeArtworkForMissingAndUndecodableIcons() throws {
        let native = NSImage(size: NSSize(width: 32, height: 32))
        for front in [true, false] {
            for bytes in [nil, Data("not an image".utf8)] {
                let context = context(babybear, domain: "babybear", front: front, bytes: bytes)
                let icon = try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
                var lookedUp: [RunningCompanionApp] = []
                let image = CompanionIconArtwork.image(for: icon, context: context) { app in
                    lookedUp.append(app)
                    return native
                }
                XCTAssertTrue(image === native)
                XCTAssertEqual(lookedUp, [babybear])
            }
        }
    }

    func testGamePlacesUseTilesInFrontAndBehindWhenNoUsableImageExists() throws {
        for (domain, tile) in [("minecraft", CompanionIconArtwork.Tile.minecraft), ("mindustry", .mindustry)] {
            let game = RunningCompanionApp(bundleID: "java:\(domain)-client", name: domain, pid: 43)
            for front in [true, false] {
                for bytes in [nil, Data("invalid".utf8)] {
                    let context = context(game, domain: domain, front: front, bytes: bytes)
                    let icon = try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
                    XCTAssertNil(CompanionIconArtwork.image(for: icon, context: context) { _ in
                        XCTFail("Java's generic icon must not displace the game tile"); return nil
                    })
                    XCTAssertEqual(CompanionIconArtwork.tile(for: icon), tile)
                }
            }
        }
    }

    func testWebsiteAndUnownedAppCannotBorrowNativeArtwork() {
        let context = CompanionAppContext(foreground: babybear, running: [babybear])
        for id in ["https://example.com", "app:other"] {
            let icon = CompanionAppIcon(id: id == "app:other" ? "other" : id, label: "Example", symbol: "E",
                                        app: babybear, pending: nil, isForeground: true,
                                        place: .init(id: id, name: "Example", icon: nil, inFront: true))
            XCTAssertNil(CompanionIconArtwork.image(for: icon, context: context) { _ in
                XCTFail("place does not own this app"); return nil
            })
            XCTAssertEqual(CompanionIconArtwork.tile(for: icon), .letter)
        }
        let computer = CompanionAppIcon(id: CompanionApps.computerID, label: "Computer", symbol: "",
                                        app: babybear, pending: nil, isForeground: true)
        XCTAssertNil(CompanionIconArtwork.nativeApp(for: computer, context: context))
        XCTAssertEqual(CompanionIconArtwork.tile(for: computer), .computer)
    }

    /// CI attachment uses the app-host's native bear icon as representative local-app artwork.
    /// This is a fixture snapshot, not a capture of an installed companion app.
    func testCompanionRowSnapshotWithoutLetterTiles() throws {
        let native = try XCTUnwrap(NSRunningApplication.current.icon)
        let game = RunningCompanionApp(bundleID: "java:minecraft-client", name: "Minecraft", pid: 43)
        var context = context(babybear, domain: "babybear", front: true, bytes: nil)
        context.updateApps(from: .init(foreground: babybear, running: [babybear, game]))
        context.routerReported(places: [
            .init(id: "app:babybear", name: "Babybear", icon: nil, inFront: true),
            .init(id: "app:minecraft", name: "Minecraft", icon: nil, inFront: false)
        ])
        // The known Minecraft mapping admits the background game without altering row policy.
        let state = DomainUpdateBubblesState()
        state.icons = CompanionApps.icons(context: context, pending: [])
        XCTAssertEqual(state.icons.map(\.id), ["babybear", "minecraft"])
        for icon in state.icons {
            state.images[icon.id] = CompanionIconArtwork.image(for: icon, context: context) { _ in native }
        }
        XCTAssertNotNil(state.images["babybear"])
        XCTAssertNil(state.images["minecraft"])
        XCTAssertEqual(CompanionIconArtwork.tile(for: state.icons[1]), .minecraft)
        let view = NSHostingView(rootView: DomainUpdateBubblesView(state: state, onSelectIcon: { _ in }, actions: .init())
            .frame(width: 160, height: CompanionIconLayout.rowHeight))
        view.frame = CGRect(x: 0, y: 0, width: 160, height: CompanionIconLayout.rowHeight)
        view.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let image = NSImage(size: view.bounds.size)
        image.addRepresentation(bitmap)
        let attachment = XCTAttachment(image: image)
        attachment.name = "companion-row-native-bear-and-minecraft-fixture"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testValidSuppliedImageWinsOverNativeAndGameTile() throws {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 16, pixelsHigh: 16,
                                                   bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                                   isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        for (app, domain) in [(babybear, "babybear"),
                              (RunningCompanionApp(bundleID: "java:minecraft-client", name: "Minecraft", pid: 43), "minecraft")] {
            let context = context(app, domain: domain, front: true, bytes: png)
            let icon = try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
            XCTAssertNotNil(CompanionIconArtwork.image(for: icon, context: context) { _ in
                XCTFail("valid supplied image wins"); return nil
            })
        }
    }
}

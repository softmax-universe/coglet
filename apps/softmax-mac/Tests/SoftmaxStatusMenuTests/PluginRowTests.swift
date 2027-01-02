import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// The one-line plugin rows at the 760 pt window's 579 pt detail width. Rendering only.
@MainActor
final class PluginRowTests: XCTestCase {
    /// Less than the detail width, as a grouped Form insets its rows.
    private let width: CGFloat = 519

    func testRowsKeepTheirHeightFitAndGrowWithTextSize() {
        let descriptors = AccountService.allCases.map(\.descriptor) + [
            MusicControlCore.descriptor, SystemVolumeCore.descriptor, AppleScriptTools.descriptor,
            ScreenSharingCore.descriptor, FileFindCore.descriptor, WindowArrangeCore.descriptor, ImageGenerationCore.descriptor
        ]
        for descriptor in descriptors {
            let text = PluginPresentation(descriptor)
            var heights: [CGFloat] = []
            for scale in [1.0, 1.6] {
                let row = PluginRow(symbol: text.symbol, title: text.title, summary: text.line,
                                    notes: [PluginNote(text: AccountRow.googlePermission)]) {
                    Button("Open sign-in again") {}
                }
                let size = NSHostingController(rootView: row.environment(\.softmaxTextScale, scale))
                    .sizeThatFits(in: CGSize(width: width, height: 2000))
                XCTAssertLessThanOrEqual(size.width, width + 0.5, descriptor.id)
                XCTAssertGreaterThanOrEqual(size.height, 54, descriptor.id)
                heights.append(size.height)
            }
            XCTAssertGreaterThan(heights[1], heights[0], descriptor.id)
        }
    }

    func testAccountRowsFitAndSayWhichSignInEnded() {
        let account = LinkedAccount(id: "ca_1", address: "a.rather.long.example.address@example.com", expired: true)
        XCTAssertEqual(LinkedAccountRows.notes(account), [PluginNote(text: "Sign-in expired", isError: true)])
        XCTAssertEqual(LinkedAccountRows.name(LinkedAccount(id: "ca_2", address: ""), number: 2), "Account 2")
        XCTAssertFalse(AccountRow.hasButton(.connected, listed: true))
        XCTAssertTrue(AccountRow.hasButton(.signingIn, listed: true))
        XCTAssertTrue(AccountRow.hasButton(.connected, listed: false))
        for scale in [1.0, 1.6] {
            let row = PluginRow(symbol: "", title: account.address, summary: "",
                                notes: LinkedAccountRows.notes(account), initial: "A") {
                HStack(spacing: 8) { Button("Sign in again") {}; Button("Disconnect") {} }
            }
            let size = NSHostingController(rootView: row.environment(\.softmaxTextScale, scale))
                .sizeThatFits(in: CGSize(width: width, height: 2000))
            XCTAssertLessThanOrEqual(size.width, width + 0.5)
            XCTAssertGreaterThanOrEqual(size.height, 54)
        }
    }

    /// Without a title, the text column holds only the muted or the error line.
    func testDescriptionAndErrorInkHaveContrastAt1x() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.6] {
                for (summary, notes) in [("Search your messages.", [PluginNote]()),
                                         ("", [PluginNote(text: "Couldn't check Slack.", isError: true)])] {
                    let row = PluginRow(symbol: "number", title: "", summary: summary, notes: notes) { EmptyView() }
                    XCTAssertGreaterThanOrEqual(try contrast(row, scheme: scheme, scale: scale), 4.5,
                                                "\(scheme) \(scale) \(summary)")
                }
            }
        }
    }

    func testEveryStateSaysWhatItMustWithoutBeingOpened() {
        for state: ConnectedAccounts.State in [.notConnected, .signingIn, .asking, .forgotten] {
            XCTAssertTrue(AccountRow.notes(.gmail, state).contains { $0.text == AccountRow.googlePermission }, "\(state)")
        }
        for state: ConnectedAccounts.State in [.noKey, .failed, .forgotten] {
            XCTAssertTrue(AccountRow.notes(.slack, state).contains { $0.isError }, "\(state)")
        }
        for product in AccountService.products {
            XCTAssertTrue(AccountRow.notes(product, .notConnected).contains { $0.text == product.permission })
            let undecided = LinkedAccountRows.addNotes(product, state: .connected,
                                                       linked: [LinkedAccount(id: "ca_1", address: "")])
            XCTAssertTrue(undecided.contains { $0.isError })
        }
        for service in AccountService.allCases {
            XCTAssertEqual(AccountRow.notes(service, .connected), [PluginNote(text: AccountRow.disconnectReach)])
        }
        XCTAssertEqual(AccountRow.shown(.connected, enabled: false), .notConnected)
        XCTAssertEqual(AccountRow.shown(.forgotten, enabled: false), .forgotten)
        XCTAssertEqual(AccountRow.shown(.connected, enabled: true), .connected)
    }

    /// The best contrast against the surface in the text column.
    private func contrast<Content: View>(_ content: Content, scheme: ColorScheme, scale: Double) throws -> Double {
        let size = NSSize(width: width, height: 120)
        let surface = scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface
        let host = NSHostingView(rootView: content.frame(width: size.width, height: size.height, alignment: .topLeading)
            .background(surface)
            .environment(\.softmaxTextScale, scale)
            .environment(\.colorScheme, scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = NSRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let background = try luminance(bitmap, x: bitmap.pixelsWide - 4, y: bitmap.pixelsHigh - 4)
        var best = 1.0
        // Right of the 30 pt icon tile and its 12 pt gap.
        for y in 0..<bitmap.pixelsHigh {
            for x in 42..<bitmap.pixelsWide {
                let ink = try luminance(bitmap, x: x, y: y)
                best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
            }
        }
        return best
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }
}

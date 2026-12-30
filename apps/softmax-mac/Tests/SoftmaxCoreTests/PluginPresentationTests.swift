import XCTest
@testable import SoftmaxCore

final class PluginPresentationTests: XCTestCase {
    func testBuiltInPluginsHaveAShortLineAndUnknownOnesKeepTheirOwnWords() {
        let builtIn = [MusicControlCore.descriptor, RemindersCore.descriptor, CalendarCore.descriptor,
                       AppLauncherCore.descriptor, SystemVolumeCore.descriptor, ScreenSharingCore.descriptor,
<<<<<<< 54cf2e4492306a82bcb938c9ceccf68fa2b728ab
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, WindowArrangeCore.descriptor,
                       MediaGenerationCore.descriptor]
=======
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, FileFindCore.descriptor, WindowArrangeCore.descriptor]
>>>>>>> dbee3ad9add0aea0328bfd9c9267f184af9a7e0d
            + AccountService.allCases.map(\.descriptor)
        for descriptor in builtIn {
            let text = PluginPresentation(descriptor)
            XCTAssertNotEqual(text.line, descriptor.summary, descriptor.id)
            XCTAssertLessThanOrEqual(text.line.count, 45, descriptor.id)
        }
        let other = PluginDescriptor(id: "other", name: "Other", summary: "Its own words.", kinds: [.adapter])
        XCTAssertEqual(PluginPresentation(other).title, "Other")
        XCTAssertEqual(PluginPresentation(other).line, "Its own words.")
        XCTAssertGreaterThan(PluginPresentation.order("other"), PluginPresentation.order(ClipboardCore.pluginID))
    }
}

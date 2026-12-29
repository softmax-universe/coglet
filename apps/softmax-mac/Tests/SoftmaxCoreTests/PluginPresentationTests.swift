import XCTest
@testable import SoftmaxCore

final class PluginPresentationTests: XCTestCase {
    func testBuiltInPluginsHaveAShortLineAndUnknownOnesKeepTheirOwnWords() {
        let builtIn = [MusicControlCore.descriptor, RemindersCore.descriptor, CalendarCore.descriptor,
                       AppLauncherCore.descriptor, SystemVolumeCore.descriptor, ScreenSharingCore.descriptor,
<<<<<<< 5e4fd8ef464daa044974a4b3223f0005860e6411
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, FileFindCore.descriptor]
=======
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, WindowArrangeCore.descriptor]
>>>>>>> 64dd4af94536931b02e90bc4210c1d2a308de697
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

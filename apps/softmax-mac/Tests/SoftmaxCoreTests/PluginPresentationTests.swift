import XCTest
@testable import SoftmaxCore

final class PluginPresentationTests: XCTestCase {
    func testBuiltInPluginsHaveAShortLineAndUnknownOnesKeepTheirOwnWords() {
        let builtIn = [MusicControlCore.descriptor, RemindersCore.descriptor, CalendarCore.descriptor,
                       AppLauncherCore.descriptor, SystemVolumeCore.descriptor, ScreenSharingCore.descriptor,
<<<<<<< 697f30c965f1ed44bc82fe1ddc91662d59846512
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, FileFindCore.descriptor, WindowArrangeCore.descriptor,
                       MediaGenerationCore.descriptor]
            + AccountService.allCases.map(\.descriptor)
=======
                       AppleScriptTools.descriptor, ClipboardCore.descriptor, FileFindCore.descriptor, WindowArrangeCore.descriptor]
             + [ImageGenerationCore.descriptor] + AccountService.allCases.map(\.descriptor)
>>>>>>> 8832366449217a4ba63dc78db85e34c21b5837e9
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

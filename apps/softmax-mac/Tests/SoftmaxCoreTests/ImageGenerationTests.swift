import XCTest
@testable import SoftmaxCore

@MainActor final class ImageGenerationTests: XCTestCase {
    func testToolCatalogFollowsEnablementAndSwiftNeverCallsProvider() async throws {
        let defaults = UserDefaults(suiteName: "ImageGenerationTests.\(UUID().uuidString)")!
        let registry = PluginRegistry(defaults: defaults)
        registry.register(ImageGenerationCore.descriptor)
        XCTAssertTrue(registry.isEnabled(ImageGenerationCore.pluginID))
        let tools = ImageGenerationCore.toolSet
        XCTAssertEqual(tools.tools.map(\.name), ImageGenerationCore.toolNames)
        for tool in tools.tools {
            XCTAssertTrue(AgentToolName.handles(tool.name))
            let result = try await tool.perform(["prompt": "an original landscape"])
            XCTAssertEqual(result["error"] as? String, "Unavailable")
        }
        registry.setEnabled(false, id: ImageGenerationCore.pluginID)
        XCTAssertFalse(registry.isEnabled(ImageGenerationCore.pluginID))
        XCTAssertEqual(PluginPresentation(ImageGenerationCore.descriptor).symbol, "photo.badge.plus")
    }

    func testReturnedMediaDirectoryIsAdmitted() throws {
        let home = URL(fileURLWithPath: "/tmp/softmax-image-test")
        let surfaces = DisplayURLPolicy.defaultSurfacesFolder(home: home)
        let generated = surfaces.appendingPathComponent("generated/image.png")
        XCTAssertNoThrow(try DisplayURLPolicy(allowedFolders: [surfaces]).validate(generated).get())
        XCTAssertThrowsError(try DisplayURLPolicy(allowedFolders: [surfaces]).validate(home.appendingPathComponent("other.png")).get())
        XCTAssertTrue(surfaces.appendingPathComponent("generated/image.png").path.hasSuffix(
            "Library/Application Support/Softmax/surfaces/generated/image.png"))
    }
}

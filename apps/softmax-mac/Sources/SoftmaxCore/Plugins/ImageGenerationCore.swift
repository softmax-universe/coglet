import Foundation

/// The router executes these tools with host-only Gemini credentials, like account reads.
/// A direct Swift dispatch must never attempt a second credential or HTTP path.
public enum ImageGenerationCore {
    public static let pluginID = "image-generation"
    public static let toolNames = ["media.generate_image", "media.edit_image"]
    public static let descriptor = PluginDescriptor(
        id: pluginID, name: "Image generation and editing",
        summary: "Create and edit pictures with Gemini. Prompts and source pictures are sent to Google; requires a Gemini credential on this Mac. Keeps at most 32 pictures; removes pictures older than a day when generating another. Save pictures elsewhere to keep them.",
        kinds: [.surface])

    @MainActor public static var toolSet: PluginToolSet {
        let prompt: [String: Any] = ["type": "string", "maxLength": 8000,
                                     "description": "Describe the original picture, or the requested edit."]
        let ratios = ["1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9"]
        let common: [String: Any] = [
            "prompt": prompt,
            "aspect_ratio": ["type": "string", "enum": ratios],
            "size": ["type": "string", "enum": ["1K"]]
        ]
        var edit = common
        edit["path"] = ["type": "string", "description": "Absolute path of a PNG under Softmax's surfaces folder. No remote URL."]
        return PluginToolSet(pluginID: pluginID, tools: [
            PluginTool(name: toolNames[0],
                description: "Generate an original image with Gemini Nano Banana. Returns url, path, width and height. Show the returned URL with display.show kind image. Rate and size limited; do not retry automatically.",
                properties: common, required: ["prompt"], perform: { _ in ["error": "Unavailable"] }),
            PluginTool(name: toolNames[1],
                description: "Edit an admitted local PNG with Gemini Nano Banana. Returns a new url, path, width and height; never overwrites the source. Show the returned URL with display.show kind image.",
                properties: edit, required: ["prompt", "path"], perform: { _ in ["error": "Unavailable"] })
        ])
    }
}

import SoftmaxCore

/// Settings advertises the plugin; the router filters its tools when no Gemini credential is available.
enum ImageGenerationPlugin {
    static let descriptor = ImageGenerationCore.descriptor
}

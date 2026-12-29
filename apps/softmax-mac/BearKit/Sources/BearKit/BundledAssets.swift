import Foundation

/// The bundled Bramble, props, behaviors and color schemes. Loading does not require a GPU.
public enum BearKitResources {
    public static var folder: URL { Bundle.module.resourceURL!.appendingPathComponent("Assets") }
}

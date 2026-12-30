import Foundation

/// The ten bundled models, props, behaviors and independent color schemes. Loading does not require a GPU.
public enum BearKitResources {
    public static var folder: URL { Bundle.module.resourceURL!.appendingPathComponent("Assets") }
}

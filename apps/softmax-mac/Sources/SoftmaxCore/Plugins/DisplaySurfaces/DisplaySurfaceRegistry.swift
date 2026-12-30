import Foundation
#if canImport(SwiftUI)
import SwiftUI
#endif

/// Data only across domains.sock. Native code must register the kind locally first.
/// URLs are separate from opaque, bounded text so the shared admission policy always sees them.
public struct DisplayPresentation: Equatable, Sendable {
    public let kind: String
    public let text: String
    public let url: URL?
    public init(kind: String, text: String = "", url: URL? = nil) {
        self.kind = kind; self.text = text; self.url = url
    }
}

@MainActor public protocol DisplayPresentationSession: AnyObject {
    #if canImport(SwiftUI)
    var view: AnyView { get }
    #endif
    /// Return false without changing the presentation when an update cannot be applied.
    func update(_ presentation: DisplayPresentation) -> Bool
    func close()
}

/// Trusted, in-process contribution. No socket message can install code or a view factory.
@MainActor public struct DisplaySurfaceKind {
    public let kind: String
    public let summary: String
    public let validate: (DisplayPresentation) throws -> Void
    public let makeSession: (DisplayPresentation) -> any DisplayPresentationSession

    public init(kind: String, summary: String,
                validate: @escaping (DisplayPresentation) throws -> Void,
                makeSession: @escaping (DisplayPresentation) -> any DisplayPresentationSession) {
        self.kind = kind; self.summary = summary; self.validate = validate; self.makeSession = makeSession
    }

    /// Closed schema used by display.present and display.update_presentation.
    public var toolSchema: [String: Any] {
        ["type": "object", "properties": ["kind": ["const": kind],
         "text": ["type": "string", "maxLength": DisplayTextPolicy.maxBytes],
         "url": ["type": "string", "maxLength": DisplayURLPolicy.maxURLBytes]],
         "required": ["kind"], "additionalProperties": false]
    }
}

public enum DisplaySurfaceRegistrationError: Error, Equatable {
    case duplicateKind(String)
    case invalidKind(String)
    case unknownKind(String)
}

/// Optional plugin role. PluginRegistry installs its contributions and owns enablement/cleanup.
@MainActor public protocol DisplaySurfacePlugin: SoftmaxPlugin {
    var surfaceKinds: [DisplaySurfaceKind] { get }
}

@MainActor public final class DisplaySurfaceRegistry {
    public static let builtInKinds: Set<String> = ["image", "movie", "web", "text", "table", "shelf",
                                                    "widget", "map", "audio", "code", "diff", "log"]
    private struct Entry {
        let owner: String
        let definition: DisplaySurfaceKind
        let enabled: () -> Bool
    }
    private var entries: [String: Entry] = [:]
    public init() {}

    /// Atomic registration, including collision checks against every built-in kind.
    public func register(_ kinds: [DisplaySurfaceKind], owner: String, enabled: @escaping () -> Bool) throws {
        var names = Self.builtInKinds.union(entries.keys)
        for definition in kinds {
            let kind = definition.kind
            guard !kind.isEmpty, kind.utf8.count <= 64,
                  kind.utf8.allSatisfy({ (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 46 }) else {
                throw DisplaySurfaceRegistrationError.invalidKind(kind)
            }
            guard names.insert(kind).inserted else { throw DisplaySurfaceRegistrationError.duplicateKind(kind) }
        }
        for definition in kinds { entries[definition.kind] = Entry(owner: owner, definition: definition, enabled: enabled) }
    }

    public var kinds: [String] { (Array(Self.builtInKinds) + entries.filter { $0.value.enabled() }.keys).sorted() }
    public func owner(of kind: String) -> String? { entries[kind]?.owner }
    public func definition(for kind: String) throws -> DisplaySurfaceKind {
        guard let entry = entries[kind] else { throw DisplaySurfaceRegistrationError.unknownKind(kind) }
        guard entry.enabled() else { throw DisplaySurfaceError.pluginDisabled }
        return entry.definition
    }
    func remove(owner: String) { entries = entries.filter { $0.value.owner != owner } }
}

extension DisplaySurfaceManager {
    /// Validates before asking the native session to mutate; id and kind must both match.
    public func updatePresentation(_ id: SurfaceID, presentation: DisplayPresentation) throws -> Bool {
        let content = DisplayContent.presentation(presentation)
        try validate(content)
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              surfaces[index].content.kindName == presentation.kind,
              windows[id]?.updatePresentation(presentation) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: content)
        return true
    }

    func closePresentations(owner: String) {
        for surface in surfaces where surfaceRegistry.owner(of: surface.content.kindName) == owner { close(surface.id) }
    }
}

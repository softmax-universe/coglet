import Foundation

/// One tool a plugin offers to a planner: its name, its closed schema and what it does.
/// Nothing here knows who calls it, so the hub bridge is only one possible caller.
@MainActor public struct PluginTool {
    /// Checks its arguments before any native effect. Errors are data; a thrown error becomes `Denied`.
    public typealias Perform = @MainActor ([String: Any]) async throws -> [String: Any]
    public let name: String
    public let description: String
    public let properties: [String: Any]
    public let required: [String]
    public let argumentVariants: [[String: Any]]?
    public let perform: Perform

    public init(name: String, description: String, properties: [String: Any] = [:], required: [String] = [],
                argumentVariants: [[String: Any]]? = nil, perform: @escaping Perform) {
        self.name = name; self.description = description; self.properties = properties
        self.required = required; self.argumentVariants = argumentVariants; self.perform = perform
    }

    /// The catalog entry: the arguments are always a closed object.
    public var entry: [String: Any] {
        var parameters: [String: Any] = ["type": "object", "properties": properties,
                                         "required": required, "additionalProperties": false]
        if let argumentVariants { parameters["oneOf"] = argumentVariants }
        return ["name": name, "description": description, "parameters": parameters]
    }

    static func string(_ max: Int) -> [String: Any] { ["type": "string", "maxLength": max] }
}

/// The tools one plugin owns. They are offered and run only while that plugin is enabled.
@MainActor public struct PluginToolSet {
    public let pluginID: String
    public let tools: [PluginTool]

    public init(pluginID: String, tools: [PluginTool]) { self.pluginID = pluginID; self.tools = tools }
}

public enum PluginToolError: Error, Equatable {
    /// Two tools cannot share a name: a call must have one owner.
    case duplicateName(String)
}

import Foundation
import CoreFoundation

extension AgentToolArguments {
    @MainActor static var imageProperties: [String: Any] {
        ["type": "array", "minItems": 1, "maxItems": DisplayImageCollection.maxImages,
         "items": ["type": "object", "additionalProperties": false, "required": ["url"],
                   "properties": ["url": PluginTool.string(maxURLBytes),
                                  "title": PluginTool.string(2048), "caption": PluginTool.string(2048),
                                  "source": PluginTool.string(2048)]]] as [String: Any]
    }

    static func imageCollection(_ args: [String: Any]) throws -> DisplayImageCollection? {
        guard args["images"] != nil else {
            guard args["info"] == nil else { throw Failure.invalid }
            return nil
        }
        guard args["kind"] as? String == "image", args["url"] == nil, args["text"] == nil,
              let rows = args["images"] as? [[String: Any]], (1...DisplayImageCollection.maxImages).contains(rows.count)
        else { throw Failure.invalid }
        var info = false
        if let raw = args["info"] {
            guard let number = raw as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { throw Failure.invalid }
            info = number.boolValue
        }
        let images = try rows.map { row in
            let values = try strings(row, required: ["url": maxURLBytes],
                                     optional: ["title": 2048, "caption": 2048, "source": 2048])
            guard let url = URL(string: values["url"]!) else { throw Failure.invalid }
            return DisplayImageItem(url: url, title: values["title"], caption: values["caption"], source: values["source"])
        }
        return DisplayImageCollection(images: images, showsInfo: info)
    }
}

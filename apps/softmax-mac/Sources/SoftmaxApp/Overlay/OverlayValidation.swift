import Foundation

// MARK: - Strict Wire Validation Helpers

public enum OverlayValidation {
    /// Resource owners are native principals, not overlay wire item/action IDs.
    /// Keep existing short local labels compatible, and admit the full canonical
    /// coglet identity without truncating/hashing it or widening wire ID limits.
    public static func validateOwner(_ value: String) throws {
        if value.hasPrefix("coglet:"), value.utf8.count == 71,
           value.utf8.dropFirst(7).allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) {
            return
        }
        try validateID(value, field: "owner")
    }

    public static func validateID(_ value: String, field: String) throws {
        guard !value.isEmpty, value.count <= OverlayLimits.maxIDLength else {
            throw OverlayError.invalidArgument("\(field) must be 1...64 characters")
        }
    }

    public static func validateLabel(_ value: String, field: String) throws {
        guard !value.isEmpty, value.count <= OverlayLimits.maxLabelLength else {
            throw OverlayError.invalidArgument("\(field) must be 1...128 characters")
        }
    }

    public static func validateStreamID(_ value: String) throws {
        guard value.utf8.count == 32,
              value.utf8.allSatisfy({ (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }) else {
            throw OverlayError.invalidArgument("pace_stream must be 32 lowercase hex characters")
        }
    }

    public static func validateSayIndex(_ value: UInt64) throws {
        guard value <= OverlayLimits.maxSayIndex else {
            throw OverlayError.invalidArgument("say_index \(value) exceeds 65535")
        }
    }

    public static func decodeEmpty(_ value: OverlayWireValue) throws {
        let dict = try requireMap(value, allowedKeys: [])
        _ = dict
    }

    public static func decodeTarget(_ value: OverlayWireValue) throws -> OverlayTargetPayload {
        let dict = try requireMap(value, allowedKeys: ["id"])
        let id = try optionalString(dict, key: "id")
        return try OverlayTargetPayload(id: id)
    }

    public static func decodePoint(_ value: OverlayWireValue) throws -> OverlayPointPayload {
        let dict = try requireMap(
            value,
            allowedKeys: ["id", "display_id", "x_milli", "y_milli", "label", "duration_ms", "pace_stream", "say_index"]
        )
        let id = try requiredString(dict, key: "id")
        let displayID = try requiredUInt64(dict, key: "display_id")
        let xMilli = try requiredInt(dict, key: "x_milli")
        let yMilli = try requiredInt(dict, key: "y_milli")
        let label = try optionalString(dict, key: "label")
        let durationMS = try requiredUInt64(dict, key: "duration_ms")
        let paceStream = try optionalString(dict, key: "pace_stream")
        let sayIndex = try optionalUInt64(dict, key: "say_index")
        return try OverlayPointPayload(
            id: id,
            displayID: displayID,
            xMilli: xMilli,
            yMilli: yMilli,
            label: label,
            durationMS: durationMS,
            paceStream: paceStream,
            sayIndex: sayIndex
        )
    }

    public static func decodeHighlight(_ value: OverlayWireValue) throws -> OverlayHighlightPayload {
        let dict = try requireMap(
            value,
            allowedKeys: ["id", "display_id", "rect_milli", "style", "tone", "label", "anchor_window", "pace_stream", "say_index"]
        )
        let id = try requiredString(dict, key: "id")
        let displayID = try requiredUInt64(dict, key: "display_id")
        guard let rectValue = dict["rect_milli"] else {
            throw OverlayError.invalidArgument("missing required field rect_milli")
        }
        let rect = try decodeRectMilli(rectValue)
        let styleRaw = try requiredString(dict, key: "style")
        guard let style = OverlayHighlightStyle(rawValue: styleRaw) else {
            throw OverlayError.invalidArgument("unsupported highlight style '\(styleRaw)'")
        }
        let toneRaw = try requiredString(dict, key: "tone")
        guard let tone = OverlayToneToken(rawValue: toneRaw) else {
            throw OverlayError.invalidArgument("unsupported highlight tone '\(toneRaw)'")
        }
        let label = try optionalString(dict, key: "label")
        let anchorWindow = try optionalString(dict, key: "anchor_window")
        let paceStream = try optionalString(dict, key: "pace_stream")
        let sayIndex = try optionalUInt64(dict, key: "say_index")
        return try OverlayHighlightPayload(
            id: id,
            displayID: displayID,
            rect: rect,
            style: style,
            tone: tone,
            label: label,
            anchorWindow: anchorWindow,
            paceStream: paceStream,
            sayIndex: sayIndex
        )
    }

    public static func decodeCard(_ value: OverlayWireValue) throws -> OverlayCardPayload {
        let dict = try requireMap(
            value,
            allowedKeys: ["id", "display_id", "x_milli", "y_milli", "title", "markdown", "pinnable", "actions"]
        )
        let id = try requiredString(dict, key: "id")
        let displayID = try requiredUInt64(dict, key: "display_id")
        let xMilli = try requiredInt(dict, key: "x_milli")
        let yMilli = try requiredInt(dict, key: "y_milli")
        let title = try requiredString(dict, key: "title")
        let markdown = try requiredString(dict, key: "markdown")
        let pinnable = try requiredBool(dict, key: "pinnable")

        var actions: [OverlayCardActionButton] = []
        if let rawActions = dict["actions"] {
            guard case .array(let elements) = rawActions else {
                throw OverlayError.invalidArgument("card actions must be an array")
            }
            guard elements.count <= OverlayLimits.maxButtonsPerCard else {
                throw OverlayError.resourceExhausted(
                    "card actions count \(elements.count) exceeds max \(OverlayLimits.maxButtonsPerCard)"
                )
            }
            for element in elements {
                let buttonDict = try requireMap(element, allowedKeys: ["action_id", "label"])
                let actionID = try requiredString(buttonDict, key: "action_id")
                let label = try requiredString(buttonDict, key: "label")
                actions.append(try OverlayCardActionButton(actionID: actionID, label: label))
            }
        }

        return try OverlayCardPayload(
            id: id,
            displayID: displayID,
            xMilli: xMilli,
            yMilli: yMilli,
            title: title,
            markdown: markdown,
            pinnable: pinnable,
            actions: actions
        )
    }

    public static func decodeRectMilli(_ value: OverlayWireValue) throws -> OverlayMilliRect {
        let dict = try requireMap(value, allowedKeys: ["x", "y", "w", "h"])
        let x = try requiredInt(dict, key: "x")
        let y = try requiredInt(dict, key: "y")
        let w = try requiredInt(dict, key: "w")
        let h = try requiredInt(dict, key: "h")
        return try OverlayMilliRect(x: x, y: y, w: w, h: h)
    }

    private static func requireMap(
        _ value: OverlayWireValue,
        allowedKeys: Set<String>
    ) throws -> [String: OverlayWireValue] {
        guard case .map(let dict) = value else {
            throw OverlayError.invalidArgument("expected map payload")
        }
        for key in dict.keys where !allowedKeys.contains(key) {
            throw OverlayError.invalidArgument("unknown field '\(key)'")
        }
        return dict
    }

    private static func requiredString(_ dict: [String: OverlayWireValue], key: String) throws -> String {
        guard let value = dict[key] else {
            throw OverlayError.invalidArgument("missing required field '\(key)'")
        }
        guard case .string(let text) = value else {
            throw OverlayError.invalidArgument("field '\(key)' must be a string")
        }
        return text
    }

    private static func optionalString(_ dict: [String: OverlayWireValue], key: String) throws -> String? {
        guard let value = dict[key] else { return nil }
        guard case .string(let text) = value else {
            throw OverlayError.invalidArgument("field '\(key)' must be a string")
        }
        return text
    }

    private static func requiredBool(_ dict: [String: OverlayWireValue], key: String) throws -> Bool {
        guard let value = dict[key] else {
            throw OverlayError.invalidArgument("missing required field '\(key)'")
        }
        guard case .bool(let flag) = value else {
            throw OverlayError.invalidArgument("field '\(key)' must be a boolean")
        }
        return flag
    }

    private static func requiredInt(_ dict: [String: OverlayWireValue], key: String) throws -> Int {
        guard let value = dict[key] else {
            throw OverlayError.invalidArgument("missing required field '\(key)'")
        }
        switch value {
        case .int(let signed):
            return Int(signed)
        case .uint(let unsigned):
            guard unsigned <= UInt64(Int.max) else {
                throw OverlayError.invalidArgument("field '\(key)' exceeds Int.max")
            }
            return Int(unsigned)
        case .float:
            throw OverlayError.invalidArgument("field '\(key)' must be an integer; floats are forbidden")
        default:
            throw OverlayError.invalidArgument("field '\(key)' must be an integer")
        }
    }

    private static func requiredUInt64(_ dict: [String: OverlayWireValue], key: String) throws -> UInt64 {
        guard let value = dict[key] else {
            throw OverlayError.invalidArgument("missing required field '\(key)'")
        }
        switch value {
        case .uint(let unsigned):
            return unsigned
        case .int(let signed):
            guard signed >= 0 else {
                throw OverlayError.invalidArgument("field '\(key)' must be non-negative")
            }
            return UInt64(signed)
        case .float:
            throw OverlayError.invalidArgument("field '\(key)' must be an unsigned integer; floats are forbidden")
        default:
            throw OverlayError.invalidArgument("field '\(key)' must be an unsigned integer")
        }
    }

    private static func optionalUInt64(_ dict: [String: OverlayWireValue], key: String) throws -> UInt64? {
        guard dict[key] != nil else { return nil }
        return try requiredUInt64(dict, key: key)
    }
}

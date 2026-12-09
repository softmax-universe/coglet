/// Stable machine identifiers are separate from human-readable decision labels.
/// Request IDs remain exact; administrator APIs, not these identifiers, decide.
public enum BrowserWorkControlIDs {
    public static func decision(disclosure: Bool, request: String, allow: Bool) -> String {
        "settings.connectedapps.work.\(disclosure ? "disclosure" : "execution").\(request).\(allow ? "allow" : "deny")"
    }
}

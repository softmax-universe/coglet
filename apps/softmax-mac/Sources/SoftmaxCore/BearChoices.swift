import Foundation

public struct BearChoice: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public init(id: String, name: String) { self.id = id; self.name = name }
}

/// The bears and color schemes this app knows by id. A build offers only those it bundles.
public enum BearCatalog {
    /// Today's Babybear: the default, and what is drawn when another bear can't be.
    public static let classic = BearChoice(id: "classic", name: "Babybear")
    public static let bears: [BearChoice] = [classic] + named([
        "Biscuit", "Mochi", "Purl", "Pebble", "Pop", "Nimbus", "Bramble", "Cocoa", "Fig", "Luna"
    ])
    public static let schemes: [BearChoice] = named([
        "Original", "Tuxedo", "Panda", "Cocoa", "Blossom", "Mint", "Midnight", "Sunshine"
    ])
    public static let defaultScheme = "original"
    private static func named(_ names: [String]) -> [BearChoice] {
        names.map { BearChoice(id: $0.lowercased(), name: $0) }
    }
}

/// The two saved choices, independent of each other. A missing or unknown id reads as the
/// default but stays saved, so a build that bundles it again shows it again.
public struct BearPreferences {
    public static let bearKey = "bearChoice"
    public static let schemeKey = "bearColorScheme"
    private let defaults: UserDefaults
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    public var bear: String? {
        get { defaults.string(forKey: Self.bearKey) }
        nonmutating set { defaults.set(newValue, forKey: Self.bearKey) }
    }
    public var scheme: String? {
        get { defaults.string(forKey: Self.schemeKey) }
        nonmutating set { defaults.set(newValue, forKey: Self.schemeKey) }
    }
    public var appearanceCache: BearAppearanceCache { BearAppearanceCache(defaults: defaults) }
    public var appearanceSync: BearAppearanceSync { BearAppearanceSync(defaults: defaults) }
    public static func resolve(_ saved: String?, offered: [BearChoice], fallback: String) -> String {
        offered.first { $0.id == saved }?.id ?? fallback
    }
}

/// Names of what a bear does. A renderer says which it has; any other name plays a near one.
public enum BearBehaviour {
    public static let resting = "idle"
    /// One-shot lifetime, including aliases whose fallback is a mood on today's bear.
    public static let gestures: [String: Double] = [
        "yes": 1.2, "nod": 1.2, "no": 1.6, "wink": 2.4, "dizzy": 2,
        "perk": 0.9, "time": 2.4, "lights": 2.2, "oops": 2.2, "question": 1.8,
        "poke": 1.1, "wave": 2.8, "hello": 2.8, "clap": 2.4,
        "peek": 2.6, "yawn": 3.2, "wiggle": 2, "sneeze": 2.6,
        "blep": 2.4, "doze": 4, "bop": 3
    ]
    private static let aliases = ["nod": "yes", "wave": "hello", "clap": "happy", "sleep": "sleeping"]
    public static func resolve(_ name: String, available: Set<String>) -> String {
        let name = name.lowercased()
        let near: [String]
        switch name {
        case "sad", "concerned", "disconnected": near = ["concerned", "sad"]
        case "neutral": near = []
        default: near = [FaceExpression.nearest(name).rawValue]
        }
        return ([name, aliases[name] ?? name] + near + [resting, "neutral"]).first(where: available.contains) ?? resting
    }
}

extension FaceExpression {
    private static let nearWords: [FaceExpression: Set<String>] = [
        .happy: ["happy", "joy", "joyful", "glad", "excited", "pleased", "cheerful", "delighted", "proud",
                 "playful", "love", "laugh", "laughing", "smile", "celebrate", "celebrating"],
        .concerned: ["concerned", "sad", "worried", "sorry", "apologetic", "confused", "anxious", "upset",
                     "angry", "frustrated", "error", "disconnected"],
        .thinking: ["thinking", "think", "curious", "pondering", "focused", "wondering", "working"],
        .listening: ["listening", "listen", "attentive"],
        .speaking: ["speaking", "speak", "talking", "talk"]
    ]
    /// The expression closest to any mood name. Neutral when nothing is close.
    public static func nearest(_ name: String) -> FaceExpression {
        let words = name.lowercased().split { !$0.isLetter }.map(String.init)
        for word in words {
            if let match = allCases.first(where: { nearWords[$0]?.contains(word) == true }) { return match }
        }
        return .neutral
    }
}

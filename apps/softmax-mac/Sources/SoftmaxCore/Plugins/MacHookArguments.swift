import Foundation

extension MacHookTools {
    /// Closed arguments: unknown keys, wrong types and out-of-range values are refused.
    public static func parse(_ name: String, _ args: [String: Any]) throws -> MacHookCall {
        typealias Arguments = AgentToolArguments
        let refused = Arguments.Failure.invalid
        func only(_ keys: Set<String>) throws { guard Set(args.keys).isSubset(of: keys) else { throw refused } }
        func integer(_ key: String, _ range: ClosedRange<Int>) throws -> Int? {
            try args[key].map { try Arguments.integer($0, in: range) }
        }
        func flag(_ key: String) throws -> Bool { try args[key].map { try Arguments.boolean($0) } ?? false }
        func text(_ key: String, _ limit: Int) throws -> String? {
            guard let raw = args[key] else { return nil }
            guard let value = raw as? String, value.utf8.count <= limit, !value.contains("\0") else { throw refused }
            return value
        }
        func needed(_ key: String, _ limit: Int) throws -> String {
            guard let value = try text(key, limit),
                  !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw refused }
            return value
        }
        switch name {
        case "screen.watch_start":
            try only(["frames_per_second"])
            return .watchStart(framesPerSecond: try integer("frames_per_second", 2...5) ?? 2)
        case "screen.watch_stop": try only([]); return .watchStop
        case "screen.watch_status": try only([]); return .watchStatus
        case "screen.diff":
            try only(["seconds"])
            return .screenDiff(seconds: try integer("seconds", 1...600) ?? 60)
        case "window.list": try only([]); return .windowList
        case "window.control":
            try only(["id", "title", "action", "x", "y", "width", "height"])
            let id = try needed("id", 32)
            guard let title = try text("title", 512) else { throw refused }
            let x = try integer("x", -20000...20000), y = try integer("y", -20000...20000)
            let width = try integer("width", 100...20000), height = try integer("height", 100...20000)
            let action = try needed("action", 16)
            if action == "move" {
                guard let x, let y, (width == nil) == (height == nil) else { throw refused }
                return .windowControl(id: id, title: title, action: .move(x: x, y: y, width: width, height: height))
            }
            guard x == nil, y == nil, width == nil, height == nil,
                  let plain = ["focus": .focus, "minimize": .minimize,
                               "close": MacHookCall.WindowAction.close][action] else { throw refused }
            return .windowControl(id: id, title: title, action: plain)
        case "macos.menus":
            try only(["path", "press", "status_items"])
            let raw = args["path"] ?? [String]()
            guard let path = raw as? [String], path.count <= 4,
                  path.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 200 }) else { throw refused }
            let press = try flag("press")
            guard !press || !path.isEmpty else { throw refused }
            return .menus(path: path, press: press, statusItems: try flag("status_items"))
        case "macos.shortcuts":
            try only(["action", "name", "input"])
            switch try needed("action", 8) {
            case "list":
                try only(["action"])
                return .shortcutsList
            case "run":
                let shortcut = try needed("name", 256)
                guard !shortcut.hasPrefix("-") else { throw refused }
                return .shortcutRun(name: shortcut, input: try text("input", 8192))
            default: throw refused
            }
        case "clipboard.read": try only([]); return .clipboardRead
        case "apps.list": try only([]); return .appsList
        case "macos.notify":
            try only(["title", "body"])
            return .notify(title: try needed("title", 200), body: try text("body", 1000) ?? "")
        case "macos.spotlight":
            try only(["query"])
            let query = try needed("query", 200)
            guard !query.hasPrefix("-") else { throw refused }
            return .spotlight(query: query)
        default: throw refused
        }
    }
}

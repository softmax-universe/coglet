import Foundation

/// Shared bounded KERN_PROCARGS2 decoder. Only argc argv strings are returned;
/// trailing environment strings are never inspected for game identity.
enum CompanionProcessArguments {
    static func argv(_ data: Data) -> [String]? {
        guard data.count >= 6, data.count <= 1_048_576 else { return nil }
        let bytes = [UInt8](data)
        let argc = data.withUnsafeBytes { $0.loadUnaligned(as: Int32.self) }
        guard argc > 0, argc <= 65536,
              let execEnd = bytes[4...].firstIndex(of: 0) else { return nil }
        var cursor = execEnd + 1
        var padding = 0
        while cursor < bytes.count && bytes[cursor] == 0 && padding < 8 { cursor += 1; padding += 1 }
        guard cursor < bytes.count, bytes[cursor] != 0 else { return nil }
        var arguments: [String] = []
        for _ in 0..<Int(argc) {
            guard cursor < bytes.count, let end = bytes[cursor...].firstIndex(of: 0),
                  let arg = String(bytes: bytes[cursor..<end], encoding: .utf8) else { return nil }
            arguments.append(arg)
            cursor = end + 1
        }
        return arguments
    }
}

public enum MindustryProcessArguments {
    public static func matches(_ data: Data) -> Bool {
        guard let arguments = CompanionProcessArguments.argv(data) else { return false }
        return arguments.contains("mindister.game.desktop.MindisterJoin")
            || (arguments.contains { $0.hasPrefix("-Dmindister.host=") && $0 != "-Dmindister.host=" }
                && arguments.contains { $0.hasPrefix("-Dmindister.port=") && $0 != "-Dmindister.port=" })
    }

    public static func normalizedBundleID(_ bundle: String?, executable: String,
                                          mindustryArguments: Bool) -> String? {
        if bundle == "com.softmax.app" || bundle == "com.softmax.app.proof" { return nil }
        if ["java", "javaw"].contains(executable.lowercased()) && mindustryArguments {
            return "java:mindustry-client"
        }
        return bundle ?? "process:" + executable
    }
}

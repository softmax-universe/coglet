import Foundation

/// Parses only argv, never envp. KERN_PROCARGS2 starts with argc then the
/// executable path and up to eight alignment NULs before argv[0].
public enum MinecraftProcessArguments {
    public static func matches(_ data: Data) -> Bool {
        guard data.count >= 6, data.count <= 1_048_576 else { return false }
        let bytes = [UInt8](data)
        let argc = data.withUnsafeBytes { $0.loadUnaligned(as: Int32.self) }
        guard argc > 0, argc <= 65536,
              let execEnd = bytes[4...].firstIndex(of: 0) else { return false }
        var cursor = execEnd + 1
        var padding = 0
        while cursor < bytes.count && bytes[cursor] == 0 && padding < 8 { cursor += 1; padding += 1 }
        guard cursor < bytes.count, bytes[cursor] != 0 else { return false }
        var found = false
        for _ in 0..<Int(argc) {
            guard cursor < bytes.count, let end = bytes[cursor...].firstIndex(of: 0),
                  let arg = String(bytes: bytes[cursor..<end], encoding: .utf8) else { return false }
            if ["net.minecraft.client.main.Main", "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "KnotClient", "org.prismlauncher.EntryPoint", "org.multimc.EntryPoint"].contains(arg)
                || arg.hasPrefix("-Dminecraft.client.jar=") || arg.hasPrefix("-Dfabric.gameJarPath=") { found = true }
            cursor = end + 1
        }
        return found
    }
    public static func normalizedBundleID(_ bundle: String?, executable: String, minecraftArguments: Bool) -> String? {
        if bundle == "com.softmax.app" || bundle == "com.softmax.app.proof" { return nil }
        if let bundle, bundle.hasPrefix("com.mojang.minecraft"), bundle != "com.mojang.minecraftlauncher" { return "com.mojang.minecraft" }
        if bundle == "pomme-client" { return "pomme-client" }
        if ["java", "javaw", "minecraft"].contains(executable.lowercased()) && minecraftArguments { return "java:minecraft-client" }
        return bundle ?? "process:" + executable
    }
}

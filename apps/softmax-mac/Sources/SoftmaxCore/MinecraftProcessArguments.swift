import Foundation

/// Parses only argv, never envp. KERN_PROCARGS2 starts with argc then the
/// executable path and up to eight alignment NULs before argv[0].
public enum MinecraftProcessArguments {
    public static func matches(_ data: Data) -> Bool {
        guard let arguments = CompanionProcessArguments.argv(data) else { return false }
        return arguments.contains { arg in
            ["net.minecraft.client.main.Main", "net.fabricmc.loader.impl.launch.knot.KnotClient",
             "KnotClient", "org.prismlauncher.EntryPoint", "org.multimc.EntryPoint"].contains(arg)
                || arg.hasPrefix("-Dminecraft.client.jar=") || arg.hasPrefix("-Dfabric.gameJarPath=")
        }
    }
    public static func normalizedBundleID(_ bundle: String?, executable: String, minecraftArguments: Bool) -> String? {
        if bundle == "com.softmax.app" || bundle == "com.softmax.app.proof" { return nil }
        if let bundle, bundle.hasPrefix("com.mojang.minecraft"), bundle != "com.mojang.minecraftlauncher" { return "com.mojang.minecraft" }
        if bundle == "pomme-client" { return "pomme-client" }
        if ["java", "javaw", "minecraft"].contains(executable.lowercased()) && minecraftArguments { return "java:minecraft-client" }
        return bundle ?? "process:" + executable
    }
}

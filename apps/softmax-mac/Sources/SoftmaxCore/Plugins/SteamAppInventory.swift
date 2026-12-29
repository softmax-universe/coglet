import Foundation

/// Reads only Steam metadata and bounded bundle locations, never the whole game asset tree.
/// Paths come from local Steam files, not from the requested application name.
public enum SteamAppInventory {
    public static func scan(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [InstalledApp] {
        let steam = home.appendingPathComponent("Library/Application Support/Steam")
        var libraries = [steam]
        if let text = read(steam.appendingPathComponent("steamapps/libraryfolders.vdf")) {
            let fields = pairs(text)
            for (key, value) in fields where key == "path" || Int(key) != nil {
                guard value.hasPrefix("/"), libraries.count < 32 else { continue }
                let url = URL(fileURLWithPath: value).standardizedFileURL
                if !libraries.contains(url) { libraries.append(url) }
            }
        }
        var result: [InstalledApp] = []
        for library in libraries {
            let steamapps = library.appendingPathComponent("steamapps")
            let manifests = children(in: steamapps, limit: 4096)
            for manifest in manifests
                where manifest.lastPathComponent.hasPrefix("appmanifest_") && manifest.pathExtension == "acf" {
                guard let text = read(manifest) else { continue }
                let fields = pairs(text)
                guard let id = fields.first(where: { $0.0 == "appid" })?.1,
                      !id.isEmpty, id.count <= 10, id.utf8.allSatisfy({ (48...57).contains($0) }),
                      manifest.lastPathComponent == "appmanifest_\(id).acf",
                      let directory = fields.first(where: { $0.0 == "installdir" })?.1,
                      !directory.isEmpty, directory != ".", directory != "..",
                      !directory.contains("/"), !directory.contains("\\") else { continue }
                let game = steamapps.appendingPathComponent("common").appendingPathComponent(directory)
                // Only Mac bundles are offered; manifests for Windows-only games are not apps.
                for url in bundles(in: game) {
                    guard let bundle = Bundle(url: url), let bundleID = bundle.bundleIdentifier,
                          !bundleID.isEmpty, bundleID.utf8.count <= 256,
                          !bundleID.hasPrefix("com.softmax.app") else { continue }
                    let name = fields.first(where: { $0.0 == "name" })?.1
                        ?? url.deletingPathExtension().lastPathComponent
                    result.append(InstalledApp(name: String(name.prefix(128)), bundleID: bundleID,
                                               path: url.path, steamAppID: id))
                    break
                }
            }
        }
        return result
    }

    private static func read(_ url: URL) -> String? {
        guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
              size <= 1_048_576, let data = try? Data(contentsOf: url), data.count <= 1_048_576 else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// VDF's quoted strings, braces, comments and escaped quotes/backslashes. Braces reset
    /// pending keys so numeric library sections cannot be mistaken for old-format paths.
    static func pairs(_ text: String) -> [(String, String)] {
        var tokens: [String?] = [], index = text.startIndex
        while index < text.endIndex {
            let char = text[index]; index = text.index(after: index)
            if char == "/", index < text.endIndex, text[index] == "/" {
                while index < text.endIndex, text[index] != "\n" { index = text.index(after: index) }
            } else if char == "{" || char == "}" { tokens.append(nil) }
            else if char == "\"" {
                var value = ""
                while index < text.endIndex {
                    let next = text[index]; index = text.index(after: index)
                    if next == "\"" { break }
                    if next == "\\", index < text.endIndex {
                        value.append(text[index]); index = text.index(after: index)
                    } else { value.append(next) }
                }
                tokens.append(value)
            }
        }
        var pending: String?, result: [(String, String)] = []
        for token in tokens {
            guard let token else { pending = nil; continue }
            if let key = pending { result.append((key, token)); pending = nil }
            else { pending = token }
        }
        return result
    }

    /// Consume at most `limit` entries, without loading or sorting the remainder.
    /// Nonrecursive enumeration also avoids entering game assets or bundle contents.
    static func children(in root: URL, limit: Int) -> [URL] {
        guard let entries = FileManager.default.enumerator(at: root,
            includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
            options: [.skipsHiddenFiles, .skipsSubdirectoryDescendants]) else { return [] }
        return boundedEntries(limit: limit) { entries.nextObject() as? URL }
    }

    static func boundedEntries(limit: Int, next: () -> URL?) -> [URL] {
        var result: [URL] = []
        while result.count < limit, let url = next() { result.append(url) }
        return result
    }

    private static func bundles(in root: URL) -> [URL] {
        var pending: [(URL, Int)] = [(root, 0)], result: [URL] = [], visited = 0
        while !pending.isEmpty, visited < 256 {
            let (directory, depth) = pending.removeFirst()
            for url in children(in: directory, limit: 256 - visited) {
                visited += 1
                guard let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey]),
                      values.isDirectory == true, values.isSymbolicLink != true else { continue }
                if url.pathExtension.lowercased() == "app" { result.append(url) }
                else if depth < 3 { pending.append((url, depth + 1)) }
            }
        }
        return result
    }
}

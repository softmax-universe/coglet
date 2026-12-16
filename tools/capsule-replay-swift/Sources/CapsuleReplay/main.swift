import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

// Offline composition only: actions and llm.complete residuals are descriptions.
// The SDK alone owns validation, canonical JSON, compilation and replay.
private enum Refusal: Error { case invalidInput }
private let inputLimit = 65_536
private let outputLimit = 5_000_000

private func require(_ condition: Bool) throws {
    guard condition else { throw Refusal.invalidInput }
}

private func read(_ url: URL, limit: Int) throws -> Data {
    // Nonblocking open plus descriptor inspection refuses devices, FIFOs and
    // directories without hanging, and bounds growth after inspection as well.
    let fd = url.path.withCString { open($0, O_RDONLY | O_NONBLOCK | O_CLOEXEC) }
    guard fd >= 0 else { throw Refusal.invalidInput }
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    defer { try? handle.close() }
    var info = stat()
    try require(fstat(fd, &info) == 0 && (info.st_mode & S_IFMT) == S_IFREG)
    try require(info.st_size >= 0 && info.st_size <= limit)
    var data = Data()
    while data.count <= limit {
        let chunk = try handle.read(upToCount: min(8192, limit + 1 - data.count)) ?? Data()
        if chunk.isEmpty { break }
        data.append(chunk)
    }
    try require(data.count <= limit)
    return data
}

private func quote(_ value: String) throws -> Data {
    // Only metadata strings pass through Foundation; never SDK JSON snapshots.
    try JSONEncoder().encode(value)
}

private func hash(_ bytes: Data) throws -> String {
    // Reuse the SDK's dependency-free exact UTF-8 SHA-256 implementation via its
    // public digest-only API. Inputs have already passed SDK JSON validation.
    guard let text = String(data: bytes, encoding: .utf8) else { throw Refusal.invalidInput }
    var digest = PromptPrefixLint(enabled: true)
    _ = digest.commitAcceptedRequest(system: text)
    guard let sha = digest.baselineSHA256 else { throw Refusal.invalidInput }
    return "sha256:" + sha
}

private func render(_ capsule: SkillCapsule, _ result: SkillCapsule.Result,
                    archive: Data, parameters: Data, initialState: Data) throws -> Data {
    var output = Data()
    func append(_ data: Data) throws {
        try require(data.count <= outputLimit - output.count)
        output.append(data)
    }
    func text(_ value: String) throws { try append(Data(value.utf8)) }
    func string(_ value: String) throws { try append(quote(value)) }
    try text("{\"status\":"); try string(result.status)
    try text(",\"traceDigest\":"); try string(capsule.traceDigest)
    try text(",\"stateHash\":"); try string(result.stateHash)
    try text(",\"inputHashes\":{\"archive\":"); try string(hash(archive))
    try text(",\"parameters\":"); try string(hash(parameters))
    try text(",\"initialState\":"); try string(hash(initialState))
    try text("},\"state\":"); try append(result.state)
    try text(",\"actions\":[")
    for (index, action) in result.actions.enumerated() {
        if index != 0 { try text(",") }
        try text("{\"op\":"); try string(action.op)
        try text(",\"args\":"); try append(action.args); try text("}")
    }
    try text("],\"residual\":")
    if let residual = result.residual {
        try text("{\"op\":"); try string(residual.op)
        try text(",\"instructions\":"); try string(residual.instructions)
        try text(",\"sourceSkill\":"); try string(residual.sourceSkill)
        try text(",\"region\":\(residual.region),\"reason\":"); try string(residual.reason)
        try text(",\"params\":"); try append(residual.params)
        try text(",\"state\":"); try append(residual.state); try text("}")
    } else { try text("null") }
    try text("}\n")
    return output
}

private func run(_ args: [String]) throws -> Data {
    let files: [String: URL]
    if args.count == 2 && args[0] == "--trial" {
        let trial = URL(fileURLWithPath: args[1])
        let paths = try JSONDecoder().decode([String: String].self, from: read(trial, limit: 4096))
        try require(Set(paths.keys) == Set(["archive", "parameters", "initialState"]))
        try require(paths.values.allSatisfy { !$0.isEmpty && !$0.utf8.contains(0) })
        files = paths.mapValues { path in
            if path.hasPrefix("/") { return URL(fileURLWithPath: path) }
            return trial.deletingLastPathComponent().appendingPathComponent(path)
        }
    } else {
        try require(args.count == 6)
        var paths: [String: URL] = [:]
        for i in stride(from: 0, to: args.count, by: 2) {
            let key: String
            switch args[i] {
            case "--archive": key = "archive"
            case "--parameters": key = "parameters"
            case "--initial-state": key = "initialState"
            default: throw Refusal.invalidInput
            }
            try require(paths[key] == nil && !args[i + 1].isEmpty && !args[i + 1].utf8.contains(0))
            paths[key] = URL(fileURLWithPath: args[i + 1])
        }
        files = paths
    }
    guard let a = files["archive"], let p = files["parameters"], let s = files["initialState"] else {
        throw Refusal.invalidInput
    }
    let archive = try read(a, limit: inputLimit)
    let params = try read(p, limit: inputLimit)
    let state = try read(s, limit: inputLimit)
    let capsule = try SkillCapsule.compile(recorded: archive)
    let result = try capsule.replay(params: params, initialState: state)
    return try render(capsule, result, archive: archive, parameters: params, initialState: state)
}

do {
    // No stdout is published until every file, compile, replay and render passes.
    let output = try run(Array(CommandLine.arguments.dropFirst()))
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // Never echo paths, payloads, or Foundation error descriptions.
    try? FileHandle.standardError.write(contentsOf: Data("capsule-replay: invalid input or output failure\n".utf8))
    exit(1)
}

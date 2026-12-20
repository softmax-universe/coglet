import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

do {
    let output = try Command.compile(Array(CommandLine.arguments.dropFirst()))
    FileHandle.standardOutput.write(output)
} catch {
    // Deliberately do not stringify errors: SDK failures can contain private IDs.
    FileHandle.standardError.write(Data("coglet-plan: invalid or over-limit input\n".utf8))
    exit(1)
}

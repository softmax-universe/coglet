import Foundation
import Darwin
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

// Bundled native messaging helper: Softmax.app/Contents/Helpers/SoftmaxBrowserHost.
// Chromium spawns this with argv[1] = "chrome-extension://<id>/". It never opens
// a TCP socket; its only IPC is the private 0600 Unix socket in the 0700 run dir.
signal(SIGPIPE, SIG_IGN)
let code = BrowserHostMain.run(
    arguments: CommandLine.arguments,
    parentPID: getppid(),
    trust: BrowserTrust.release,
    verifier: SecurityCodeSigningVerifier(),
    runDirectory: BrowserRunDirectory.defaultDirectory(),
    nativeIn: STDIN_FILENO,
    nativeOut: STDOUT_FILENO,
    log: { FileHandle.standardError.write(Data(("SoftmaxBrowserHost: " + $0 + "\n").utf8)) })
exit(code.rawValue)

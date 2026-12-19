import Foundation
import Darwin
import SoftmaxCore

/// Owns only the bundled loopback hub; invitations and child output never enter logs.
@MainActor final class CogentHubSupervisor {
    let root: URL
    private let helper: URL
    private var process: Process?
    private var reader: Task<Void, Never>?
    private var retry: Task<Void, Never>?
    private var device: String?
    private var attempts = 0
    private var generation: UInt64 = 0
    var pairingChanged: ((HubPairing?) -> Void)?

    init(root: URL, helper: URL = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/coglet-hub")) {
        self.root = root; self.helper = helper
    }
    func start(device: String) {
        guard self.device != device || process == nil else { return }
        stop(); self.device = device; launch()
    }
    func stop() {
        generation &+= 1; device = nil
        retry?.cancel(); retry = nil; reader?.cancel(); reader = nil
        let child = process; process = nil; child?.terminationHandler = nil
        if child?.isRunning == true { child?.terminate() }
        pairingChanged?(nil)
    }
    private func launch() {
        guard let device, process == nil else { return }
        generation &+= 1
        let epoch = generation
        do {
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let attrs = try FileManager.default.attributesOfItem(atPath: root.path)
            guard (attrs[.ownerAccountID] as? NSNumber)?.uint32Value == geteuid(),
                  (attrs[.posixPermissions] as? NSNumber)?.intValue == 0o700,
                  root.path.utf8.count + "/domains.sock".utf8.count < 104 else { throw HubError.unavailable }
            let config: [String: Any] = ["bind_loopback": true,
                "peers": [["device": device, "grants": ["conversation"]]],
                "app_presence": ["paired_device": device, "face_coglet": "coglet:" + String(repeating: "c", count: 64),
                                 "openai_scope": "user/openai-bb-phone", "model": "gpt-5.4"]]
            let url = root.appendingPathComponent("config.json")
            try JSONSerialization.data(withJSONObject: config).write(to: url, options: .atomic)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
            let child = Process(), output = Pipe()
            child.executableURL = helper; child.arguments = ["serve", root.path, url.path]
            child.standardOutput = output; child.standardError = FileHandle.nullDevice
            child.terminationHandler = { [weak self] _ in Task { @MainActor in self?.exited(epoch: epoch) } }
            process = child
            try child.run()
            reader = Task { [weak self] in
                do {
                    var line = Data()
                    for try await byte in output.fileHandleForReading.bytes {
                        if byte == 10 { break }
                        guard line.count < 65_536 else { throw HubError.unavailable }
                        line.append(byte)
                    }
                    guard let self, self.generation == epoch,
                          let object = try JSONSerialization.jsonObject(with: line) as? [String: Any],
                          let hub = object["hub"] as? String,
                          let addresses = object["direct_addresses"] as? [String],
                          let invite = (object["invites"] as? [String: String])?[device],
                          !addresses.isEmpty,
                          addresses.allSatisfy({ address in
                              guard address.hasPrefix("127.0.0.1:"), let port = UInt16(address.dropFirst(10)) else { return false }
                              return port > 0
                          }) else { throw HubError.unavailable }
                    let encoded = try JSONSerialization.data(withJSONObject: ["name": "This Mac", "hub": hub,
                        "addresses": addresses, "device": device, "invite": invite])
                    let pairing = try HubPairing.parse(String(decoding: encoded, as: UTF8.self))
                    self.attempts = 0; self.pairingChanged?(pairing)
                } catch {
                    guard let self, self.generation == epoch else { return }
                    if child.isRunning { child.terminate() }
                }
            }
        } catch { process = nil; schedule(epoch: epoch) }
    }
    private func exited(epoch: UInt64) {
        guard generation == epoch else { return }
        process = nil; reader?.cancel(); reader = nil; pairingChanged?(nil)
        schedule(epoch: epoch)
    }
    private func schedule(epoch: UInt64) {
        guard device != nil, generation == epoch else { return }
        let delay = min(30.0, pow(2.0, Double(min(attempts, 5))))
        attempts += 1
        retry = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(delay)) } catch { return }
            guard let self, self.generation == epoch, !Task.isCancelled else { return }
            self.launch()
        }
    }
}

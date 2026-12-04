import SwiftUI
import AppKit
import LocalAuthentication
import SoftmaxCore
import MCPHostCore
import Darwin

/// This owner is not registered with ControlRegistry and has no adapter/remote
/// mutation entry point. Even synthetic native UI presses cannot approve a
/// change without macOS device-owner authentication. No URL/import/argv route.
@MainActor
final class MCPSettingsOwner: ObservableObject {
    @Published private(set) var status = "Off — local MCP is disabled"
    @Published private(set) var enabled = false
    @Published private(set) var servers: [MCPBundledServer] = []
    @Published private(set) var busy = false
    private var process: Process?
    // Sole writer: EOF revokes helper custody even if the app crashes and no
    // shutdown callback runs. Never send credentials or control bytes here.
    private var parentLifeline: FileHandle?
    private var lifecycle: MCPHostLifecycle?
    private var sessionDirectory: URL?
    private var generation = UUID()
    private var authentication: LAContext?
    private var reviewAlert: NSAlert?
    private let installedRuntime = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/Softmax/runtime", isDirectory: true)

    func loadReviewInventory() {
        guard !enabled, !busy else { return }
        do {
            servers = try MCPSignedBundle.verify().inventory
            status = servers.isEmpty ? "No qualified bundled local MCP servers are installed. Arbitrary commands, scripts and package runners are blocked." : "Off — choose a bundled server and review its tool pins"
        } catch {
            servers = []
            status = "Off — MCP requires a valid Apple-signed, administrator-installed immutable app and signed helpers"
        }
    }

    func reviewAndEnable(serverID: String, pinsJSON: String, allowWrites: Bool) {
        guard !busy, !enabled else { return }
        busy = true
        let current = UUID(); generation = current
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { if generation == current { busy = false; authentication = nil } }
            do {
                let verified = try MCPSignedBundle.verify()
                guard let server = verified.inventory.first(where: { $0.id == serverID }), pinsJSON.utf8.count <= 262_144 else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                let pins = try JSONDecoder().decode([MCPToolPin].self, from: Data(pinsJSON.utf8))
                let selection = MCPReviewedSelection(server: server, pins: pins)
                try selection.validate(inventory: verified.inventory)
                let installed = try MCPInstalledContext.load(runtimeDirectory: installedRuntime)
                let operations = try MCPAppOperationSelection(allowWrites: allowWrites)
                let alert = NSAlert()
                alert.messageText = "Review local MCP authority"
                alert.informativeText = "Server: \(server.id)\nExecutable SHA-256: \(server.executableSHA256)\nNo arguments or environment.\n\n" + pins.map {
                    "\($0.tool): \($0.effect.rawValue)\nSchema SHA-256: \($0.schemaSHA256)\n\($0.schemaJSON)"
                }.joined(separator: "\n\n") + "\n\nInstalled coglet: \(installed.coglet)\nMCP surface: \(installed.surface)\nOperations: \(operations.operations.joined(separator: ", "))\nDuration: 5 minutes after helper start.\nWrite tools require separate per-call person consent. Runtime attachment remains unavailable; this does not enable daemon publication."
                alert.addButton(withTitle: "Continue to authentication")
                alert.addButton(withTitle: "Cancel")
                alert.buttons[0].keyEquivalent = ""; alert.buttons[1].keyEquivalent = "\r"
                // A nonmodal sheet keeps Disable/termination/runtime-fault
                // processing live. No nested runModal loop may retain authority.
                guard let window = NSApp.keyWindow, generation == current else { return }
                reviewAlert = alert
                let response: NSApplication.ModalResponse = await withCheckedContinuation { continuation in
                    alert.beginSheetModal(for: window) { response in continuation.resume(returning: response) }
                }
                if reviewAlert === alert { reviewAlert = nil }
                guard response == .alertFirstButtonReturn, generation == current else { return }
                let context = LAContext(); authentication = context
                guard try await context.evaluatePolicy(.deviceOwnerAuthentication,
                    localizedReason: "Approve the displayed installed coglet's finite MCP operations for 5 minutes"),
                    generation == current else { return }
                // Revalidate after user/auth delay, immediately before launch.
                let fresh = try MCPSignedBundle.verify()
                try selection.validate(inventory: fresh.inventory)
                guard try MCPInstalledContext.load(runtimeDirectory: installedRuntime) == installed else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                try start(selection, installed: installed, operations: operations, verified: fresh)
            } catch {
                guard generation == current else { return }
                shutdown()
                status = "Off — provisioning or signature validation failed; no authority installed"
            }
        }
    }

    private func start(_ selection: MCPReviewedSelection, installed: MCPInstalledContext,
                       operations: MCPAppOperationSelection, verified: MCPSignedBundle.Verified) throws {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let root = support.appendingPathComponent("Softmax")
        // Do not repair permissions or follow an existing unsafe directory.
        let store = try MCPPrivateStore(directory: root)
        let run = root.appendingPathComponent("run")
        _ = try MCPPrivateStore(directory: run)
        let session = run.appendingPathComponent("mcp-" + UUID().uuidString.prefix(8))
        // The helper creates this directory atomically itself. Keep UDS path
        // lengths within Darwin's sun_path limit; never truncate identity paths.
        guard (session.path + "/mcp.sock").utf8.count < 104 else { throw MCPProvisioningError.unsafeFilesystem }
        sessionDirectory = session
        let config = MCPAppHostConfiguration(selection: selection, installed: installed, operations: operations,
            executable: verified.serverDirectory.appendingPathComponent(selection.server.executableName),
            runtimeUID: getuid(), teamID: verified.teamID, runtimeSigningIdentifier: "cogletd",
            runDirectory: session)
        let installationRoot = installedRuntime
        let lifecycle = MCPHostLifecycle(store: store, verify: {
            let latest = try MCPSignedBundle.verify()
            try selection.validate(inventory: latest.inventory)
            guard try MCPInstalledContext.load(runtimeDirectory: installationRoot) == installed else {
                throw MCPProvisioningError.unsafeConfiguration
            }
        }, launch: { [weak self] configURL in
            guard let self else { throw MCPProvisioningError.unavailable }
            let child = Process()
            child.executableURL = verified.helper
            child.arguments = [configURL.path, "--parent-lifeline"]
            child.environment = [:]
            let lifeline = Pipe()
            child.standardInput = lifeline
            child.standardOutput = FileHandle.nullDevice
            child.standardError = FileHandle.nullDevice
            let epoch = generation
            child.terminationHandler = { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, generation == epoch, enabled else { return }
                    self.lifecycle?.processExited(); enabled = false
                    status = "Off — MCP helper exited; review and enable again to restart"
                }
            }
            do { try child.run() }
            catch {
                try? lifeline.fileHandleForReading.close()
                try? lifeline.fileHandleForWriting.close()
                throw error
            }
            try? lifeline.fileHandleForReading.close()
            parentLifeline = lifeline.fileHandleForWriting
            process = child
        }, stop: { [weak self] in self?.stopProcess() })
        self.lifecycle = lifecycle
        try lifecycle.enable(configuration: JSONEncoder().encode(config))
        enabled = true
        status = "Helper launched with reviewed 5-minute operations — runtime attachment is not yet qualified"
        let epoch = generation
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(300))
            guard let self, generation == epoch, enabled else { return }
            shutdown()
            status = "Off — finite MCP approval expired; native review is required again"
        }
    }
    private func stopProcess() {
        try? parentLifeline?.close(); parentLifeline = nil
        guard let child = process else { return }
        process = nil
        if child.isRunning {
            child.terminate()
            // A bounded grace period lets the helper kill/reap stdio children.
            let deadline = Date(timeIntervalSinceNow: 2)
            while child.isRunning && Date() < deadline { Thread.sleep(forTimeInterval: 0.01) }
            if child.isRunning { kill(child.processIdentifier, SIGKILL) }
        }
        child.waitUntilExit()
        if let sessionDirectory { try? FileManager.default.removeItem(at: sessionDirectory) }
        sessionDirectory = nil
    }
    func shutdown() {
        generation = UUID(); authentication?.invalidate(); authentication = nil
        if let alert = reviewAlert {
            reviewAlert = nil
            alert.window.sheetParent?.endSheet(alert.window, returnCode: .abort)
            alert.window.orderOut(nil)
        }
        lifecycle?.disable(); lifecycle = nil
        stopProcess(); enabled = false; busy = false
        status = "Off — local MCP is disabled"
    }
}

struct MCPSettings: View {
    @ObservedObject var owner: MCPSettingsOwner
    @State private var serverID = ""
    @State private var pinsJSON = ""
    @State private var allowWrites = false
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Local MCP servers").fontWeight(.semibold)
            Text(owner.status).textSelection(.enabled)
            Text("Default off. Native review and macOS device-owner authentication are required. Managed OAuth connections are not available.")
            if !owner.servers.isEmpty {
                Picker("Bundled server", selection: $serverID) {
                    Text("Choose a server").tag("")
                    ForEach(owner.servers, id: \.id) { Text($0.id).tag($0.id) }
                }.disabled(owner.enabled || owner.busy)
                    .accessibilityIdentifier("settings.coglets.mcp.server")
                Text("Reviewed tool pins (JSON array: server, tool, schemaJSON, schemaSHA256, effect). Never paste credentials.")
                TextEditor(text: $pinsJSON).frame(minHeight: 100).disabled(owner.enabled || owner.busy)
                    .accessibilityLabel("Reviewed tool pins JSON")
                    .accessibilityIdentifier("settings.coglets.mcp.pins")
                Toggle("Request write access for 5 minutes (each write still requires person consent)", isOn: $allowWrites)
                    .disabled(owner.enabled || owner.busy)
                    .accessibilityIdentifier("settings.coglets.mcp.request_writes")
                Button("Review and enable…") { owner.reviewAndEnable(serverID: serverID, pinsJSON: pinsJSON, allowWrites: allowWrites) }
                    .disabled(serverID.isEmpty || pinsJSON.isEmpty || owner.enabled || owner.busy)
                    .accessibilityIdentifier("settings.coglets.mcp.review_enable")
            }
            // AX identifiers are for native accessibility/census only. These
            // controls MUST NOT mount in ControlRegistry (including sensitive
            // registrations, which would still expose remote preparation).
            HStack {
                Button("Check installed servers") { owner.loadReviewInventory() }.disabled(owner.enabled || owner.busy)
                    .accessibilityIdentifier("settings.coglets.mcp.check_installed")
                Button("Disable MCP") { owner.shutdown() }.disabled(!owner.enabled && !owner.busy)
                    .accessibilityIdentifier("settings.coglets.mcp.disable")
            }
        }
    }
}

import SwiftUI
import AppKit
import LocalAuthentication
import SoftmaxCore
import SoftmaxRuntime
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
    private let runtime: RuntimeHost
    private var helper: RuntimeMCPHelper?
    private var attachment: (control: RuntimeMCPControl, attempt: UUID)?
    private var monitor: Task<Void, Never>?
    private var sessionDirectory: URL?
    private var generation = UUID()
    private var authentication: LAContext?
    private var reviewAlert: NSAlert?

    init(runtime: RuntimeHost) { self.runtime = runtime }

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
                guard let control = runtime.mcpControl() else { throw MCPProvisioningError.unavailable }
                let runtimeGeneration = runtime.generation
                let installed = try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: verified.catalogPin)
                let operations = try MCPAppOperationSelection(allowWrites: allowWrites)
                let alert = NSAlert()
                alert.messageText = "Review local MCP authority"
                alert.informativeText = "Server: \(server.id)\nExecutable SHA-256: \(server.executableSHA256)\nNo arguments or environment.\n\n" + pins.map {
                    "\($0.tool): \($0.effect.rawValue)\nSchema SHA-256: \($0.schemaSHA256)\n\($0.schemaJSON)"
                }.joined(separator: "\n\n") + "\n\nInstalled coglet: \(installed.coglet)\nMCP surface: \(installed.surface)\nOperations: \(operations.operations.joined(separator: ", "))\nCatalog SHA-256: \(verified.catalogPin)\nDuration: Up to 5 minutes from authentication.\nWrite tools require separate per-call person consent."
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
                let deadline = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + operations.expires * 1000
                // Revalidate after user/auth delay, immediately before launch.
                let fresh = try MCPSignedBundle.verify()
                try selection.validate(inventory: fresh.inventory)
                guard try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: fresh.catalogPin) == installed,
                      fresh.catalogPin == verified.catalogPin, fresh.teamID == verified.teamID,
                      runtime.generation == runtimeGeneration, runtime.mcpControl() === control,
                      clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                try await start(selection, installed: installed, operations: operations, verified: fresh,
                                control: control, deadline: deadline, epoch: current)
            } catch {
                guard generation == current else { return }
                shutdown()
                status = "Off — MCP provisioning or runtime attachment failed"
            }
        }
    }

    private func start(_ selection: MCPReviewedSelection, installed: MCPInstalledContext,
                       operations: MCPAppOperationSelection, verified: MCPSignedBundle.Verified,
                       control: RuntimeMCPControl, deadline: UInt64, epoch: UUID) async throws {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let root = support.appendingPathComponent("Softmax")
        _ = try MCPPrivateStore(directory: root)
        let run = root.appendingPathComponent("run")
        _ = try MCPPrivateStore(directory: run)
        let session = run.appendingPathComponent("mcp-" + UUID().uuidString.prefix(8))
        let socket = session.path + "/mcp.sock"
        guard socket.utf8.count < 104 else { throw MCPProvisioningError.unsafeFilesystem }
        let config = MCPAppHostConfiguration(selection: selection, installed: installed, operations: operations,
            executable: verified.serverDirectory.appendingPathComponent(selection.server.executableName),
            runtimeUID: getuid(), teamID: verified.teamID, runtimeSigningIdentifier: "cogletd",
            runDirectory: session, approvalDeadlineNS: deadline)
        status = "Starting the reviewed MCP helper…"
        let child = try RuntimeMCPHelper(executable: verified.helper, root: root)
        helper = child
        sessionDirectory = session
        let ready = try await child.ready(configuration: JSONEncoder().encode(config), deadlineNS: deadline)
        // The helper has already acquired the reviewed ledger and may have
        // advanced its durable history. The runtime rechecks the binding itself.
        guard generation == epoch, child.isAlive, runtime.mcpControl() === control,
              ready.catalogPin == verified.catalogPin, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
            throw MCPProvisioningError.unavailable
        }
        let attempt = try control.attach(.init(surface: installed.surface, owner: installed.coglet,
            operations: operations.operations, catalogPin: ready.catalogPin, deadlineNS: deadline,
            socket: socket, token: ready.token))
        attachment = (control, attempt)
        let attachUntil = min(deadline, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 4_000_000_000)
        while generation == epoch, child.isAlive, runtime.mcpControl() === control,
              clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < attachUntil {
            switch try control.poll(attempt) {
            case .pending:
                try await Task.sleep(for: .milliseconds(10))
            case .off:
                throw MCPProvisioningError.unavailable
            case .attached:
                enabled = true
                status = "Enabled for the reviewed operations until approval expires"
                watch(control, attempt: attempt, child: child, deadline: deadline, epoch: epoch)
                return
            }
        }
        throw MCPProvisioningError.unavailable
    }

    private func watch(_ control: RuntimeMCPControl, attempt: UUID, child: RuntimeMCPHelper,
                       deadline: UInt64, epoch: UUID) {
        monitor = Task { @MainActor [weak self] in
            while !Task.isCancelled, let self, generation == epoch {
                let expired = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= deadline
                if expired || !child.isAlive || runtime.mcpControl() !== control ||
                   (try? control.poll(attempt)) != .pending {
                    shutdown()
                    status = expired ? "Off — finite MCP approval expired" : "Off — MCP connection ended"
                    return
                }
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    func shutdown() {
        generation = UUID(); authentication?.invalidate(); authentication = nil
        if let alert = reviewAlert {
            reviewAlert = nil
            alert.window.sheetParent?.endSheet(alert.window, returnCode: .abort)
            alert.window.orderOut(nil)
        }
        monitor?.cancel(); monitor = nil
        if let attachment { attachment.control.revoke(attachment.attempt) }
        attachment = nil
        helper?.stop(); helper = nil
        if let sessionDirectory { try? FileManager.default.removeItem(at: sessionDirectory) }
        sessionDirectory = nil
        enabled = false; busy = false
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

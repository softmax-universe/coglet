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
    @Published private(set) var installationChecked = false
    var canReview: Bool { installationChecked && !enabled && !busy && runtime.state == .running }
    @Published private(set) var busy = false
    fileprivate let runtime: RuntimeHost
    private var helper: RuntimeMCPHelper?
    private var attachment: (control: RuntimeMCPControl, attempt: UUID)?
    private var monitor: Task<Void, Never>?
    private var sessionDirectory: URL?
    private var generation = UUID()
    private var authentication: LAContext?
    private var reviewAlert: NSAlert?

    private var supportRoot: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Softmax")
    }

    init(runtime: RuntimeHost) { self.runtime = runtime }

    func loadReviewInventory() {
        guard !enabled, !busy else { return }
        installationChecked = false
        do {
            let verified = try MCPSignedBundle.verify()
            guard verified.inventory.isEmpty else { throw MCPProvisioningError.unsafeConfiguration }
            _ = try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: verified.catalogPin)
            _ = try MCPPrivateStore.runDirectory(in: supportRoot, createIfMissing: false)
            installationChecked = true
            status = "Off — no MCP servers or accounts configured"
        } catch MCPProvisioningError.unsafeFilesystem {
            status = "Off — the Softmax support directory and any existing run directory must be private"
        } catch {
            status = "Off — a signed app and a pinned MCP runtime installation are required"
        }
    }

    func reviewAndEnable() {
        guard canReview else { return }
        busy = true
        let current = UUID(); generation = current
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { if generation == current { busy = false; authentication = nil } }
            do {
                let verified = try MCPSignedBundle.verify()
                guard verified.inventory.isEmpty else { throw MCPProvisioningError.unsafeConfiguration }
                guard let control = runtime.mcpControl() else { throw MCPProvisioningError.unavailable }
                let runtimeGeneration = runtime.generation
                let installed = try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: verified.catalogPin)
                _ = try MCPPrivateStore.runDirectory(in: supportRoot, createIfMissing: false)
                let operations = MCPAppOperationSelection.unconfigured
                let alert = NSAlert()
                alert.messageText = "Review MCP metadata access"
                alert.informativeText = "No servers or accounts are configured. This approval allows only metadata reads.\n\nInstalled coglet: \(installed.coglet)\nMCP surface: \(installed.surface)\nOperations: \(operations.operations.joined(separator: ", "))\nCatalog SHA-256: \(verified.catalogPin)\nDuration: Up to 5 minutes from authentication."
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
                _ = try MCPPrivateStore.runDirectory(in: supportRoot, createIfMissing: false)
                let context = LAContext(); authentication = context
                guard try await context.evaluatePolicy(.deviceOwnerAuthentication,
                    localizedReason: "Approve the displayed installed coglet's finite MCP operations for 5 minutes"),
                    generation == current else { return }
                let deadline = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + operations.expires * 1000
                // Revalidate after user/auth delay, immediately before launch.
                let fresh = try MCPSignedBundle.verify()
                guard fresh.inventory.isEmpty,
                      try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: fresh.catalogPin) == installed,
                      fresh.catalogPin == verified.catalogPin, fresh.teamID == verified.teamID,
                      runtime.generation == runtimeGeneration, runtime.mcpControl() === control,
                      clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                try await start(installed: installed, verified: fresh,
                                control: control, deadline: deadline, epoch: current)
            } catch MCPProvisioningError.unsafeFilesystem {
                guard generation == current else { return }
                shutdown()
                status = "Off — the Softmax support directory and any existing run directory must be private"
            } catch {
                guard generation == current else { return }
                shutdown()
                status = "Off — MCP provisioning or runtime attachment failed"
            }
        }
    }

    private func start(installed: MCPInstalledContext, verified: MCPSignedBundle.Verified,
                       control: RuntimeMCPControl, deadline: UInt64, epoch: UUID) async throws {
        let root = supportRoot
        let run = try MCPPrivateStore.runDirectory(in: root, createIfMissing: true)
        let session = run.appendingPathComponent("mcp-" + UUID().uuidString.prefix(8))
        let socket = session.path + "/mcp.sock"
        guard socket.utf8.count < 104 else { throw MCPProvisioningError.unsafeFilesystem }
        let config = MCPAppHostConfiguration(unconfigured: installed, runtimeUID: getuid(),
            teamID: verified.teamID, runDirectory: session, approvalDeadlineNS: deadline)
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
            operations: config.grants.operations, catalogPin: ready.catalogPin, deadlineNS: deadline,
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
                status = "Attached — no MCP servers or accounts configured"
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
    @ObservedObject private var runtime: RuntimeHost

    init(owner: MCPSettingsOwner) {
        self.owner = owner
        self.runtime = owner.runtime
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Local MCP servers").fontWeight(.semibold)
            Text(owner.status).textSelection(.enabled)
            Text("Default off. Native review and macOS device-owner authentication are required. Managed OAuth connections are not available.")
            if owner.installationChecked {
                Button("Review metadata access…") { owner.reviewAndEnable() }
                    .disabled(!owner.canReview)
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

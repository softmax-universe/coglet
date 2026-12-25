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
    /// Why the last start or connection failed; nil when MCP is simply off. The Console shows it,
    /// so only fixed texts (at most with a startup stage name) go here, never an error.
    @Published private(set) var failure: String?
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
    @Published private(set) var managedServerIDs: [String] = []
    @Published var selectedManagedIDs: Set<String> = []
    @Published var allowManagedWrites = false
    @Published private(set) var accountStatus: [String] = []
    private var deploymentBytes: Data?

    private var supportRoot: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Softmax")
    }

    init(runtime: RuntimeHost) { self.runtime = runtime }

    func loadReviewInventory() {
        guard !enabled, !busy else { return }
        failure = nil
        installationChecked = false
        managedServerIDs = []; selectedManagedIDs = []; allowManagedWrites = false; deploymentBytes = nil
        do {
            let verified = try MCPSignedBundle.verify()
            guard verified.inventory.isEmpty else { throw MCPProvisioningError.unsafeConfiguration }
            _ = try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: verified.catalogPin)
            _ = try MCPPrivateStore.runDirectory(in: supportRoot, createIfMissing: false)
            deploymentBytes = try MCPSignedBundle.managedDeployment()
            if let deploymentBytes {
                let deployment = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: deploymentBytes)
                managedServerIDs = deployment.managedServers.map { $0.selection.id }
            }
            installationChecked = true
            status = managedServerIDs.isEmpty ? "Off — no MCP servers or accounts configured" : "Off — select signed managed servers for native review"
        } catch MCPProvisioningError.unsafeFilesystem {
            status = "Off — the Softmax support directory and any existing run directory must be private"
        } catch {
            status = "Off — a signed app and a pinned MCP runtime installation are required"
        }
    }

    func reviewAndEnable() {
        guard canReview else { return }
        busy = true
        if failure != nil { failure = nil; status = "Off — local MCP is disabled" }
        let selectedIDs = selectedManagedIDs.sorted()
        let writes = allowManagedWrites
        let reviewedDeployment = deploymentBytes
        let current = UUID(); generation = current
        let runtimeGeneration = runtime.generation
        Task { @MainActor [weak self] in
            guard let self else { return }
            defer { if generation == current { busy = false; authentication = nil } }
            var startup = MCPStartupDiagnostics()
            do {
                let verified = try MCPSignedBundle.verify()
                guard verified.inventory.isEmpty else { throw MCPProvisioningError.unsafeConfiguration }
                guard let control = runtime.mcpControl() else { throw MCPProvisioningError.unavailable }
                let installed = try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: verified.catalogPin)
                _ = try MCPPrivateStore.runDirectory(in: supportRoot, createIfMissing: false)
                guard try MCPSignedBundle.managedDeployment() == reviewedDeployment else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                let managed: MCPManagedReview?
                if !selectedIDs.isEmpty {
                    guard let reviewedDeployment else { throw MCPProvisioningError.unsafeConfiguration }
                    managed = try MCPManagedReview(deployment: JSONDecoder().decode(MCPDeploymentAuthority.self, from: reviewedDeployment),
                                                  serverIDs: selectedIDs, allowWrites: writes)
                } else { managed = nil }
                let operations = managed?.operations ?? MCPAppOperationSelection.unconfigured
                let alert = NSAlert()
                alert.messageText = managed == nil ? "Review MCP metadata access" : "Review managed MCP access"
                alert.informativeText = "No servers or accounts are configured. This approval allows only metadata reads.\n\nInstalled coglet: \(installed.coglet)\nMCP surface: \(installed.surface)\nOperations: \(operations.operations.joined(separator: ", "))\nCatalog SHA-256: \(verified.catalogPin)\nDuration: Up to 5 minutes from authentication."
                if let managed {
                    alert.informativeText = "Installed coglet: \(installed.coglet)\nMCP surface: \(installed.surface)\nOperations: \(operations.operations.joined(separator: ", "))\nCatalog SHA-256: \(verified.catalogPin)\nDuration: Up to 5 minutes from authentication. No automatic renewal. Account selection is explicit on each call.\n\nThe helper obtains bounded hub gateway leases using the installed node credential; no provider API key is entered or stored here."
                    let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 540, height: 240))
                    let text = NSTextView(frame: scroll.bounds)
                    text.isEditable = false; text.isSelectable = true
                    text.string = managed.summary
                    text.textContainer?.widthTracksTextView = true
                    text.isVerticallyResizable = true
                    scroll.documentView = text; scroll.hasVerticalScroller = true
                    alert.accessoryView = scroll
                }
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
                startup.enter(.ownerAuthentication)
                let context = LAContext(); authentication = context
                guard try await context.evaluatePolicy(.deviceOwnerAuthentication,
                    localizedReason: "Approve the displayed installed coglet's finite MCP operations for 5 minutes"),
                    generation == current else { return }
                let deadline = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + operations.expires * 1000
                // Revalidate after user/auth delay, immediately before launch.
                startup.enter(.revalidation)
                let fresh = try MCPSignedBundle.verify()
                guard fresh.inventory.isEmpty,
                      try MCPSignedBundle.managedDeployment() == reviewedDeployment,
                      try MCPInstalledContext.load(runtimeDirectory: runtime.directory, expectedCatalogPin: fresh.catalogPin) == installed,
                      fresh.catalogPin == verified.catalogPin, fresh.teamID == verified.teamID,
                      runtime.generation == runtimeGeneration, runtime.mcpControl() === control,
                      clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
                    throw MCPProvisioningError.unsafeConfiguration
                }
                try await start(installed: installed, verified: fresh,
                                control: control, managed: managed, deadline: deadline, epoch: current, startup: &startup)
                startup.emit(.ready)
            } catch MCPProvisioningError.unsafeFilesystem {
                guard generation == current else { return }
                startup.emit(.failed)
                startEnded(MCPProvisioningError.unsafeFilesystem,
                    reason: "Off — the Softmax support directory and any existing run directory must be private",
                    runtimeTurnedOff: runtimeTurnedOff(since: runtimeGeneration))
            } catch {
                guard generation == current else { return }
                startup.emit(.failed)
                startEnded(error,
                    reason: "Off — MCP startup failed at \(startup.stage.rawValue). Diagnostic category: mcp-startup. No access was retained.",
                    runtimeTurnedOff: runtimeTurnedOff(since: runtimeGeneration))
            }
        }
    }

    private func start(installed: MCPInstalledContext, verified: MCPSignedBundle.Verified,
                       control: RuntimeMCPControl, managed: MCPManagedReview?, deadline: UInt64, epoch: UUID,
                       startup: inout MCPStartupDiagnostics) async throws {
        let root = supportRoot
        let run = try MCPPrivateStore.runDirectory(in: root, createIfMissing: true)
        let session = run.appendingPathComponent("mcp-" + UUID().uuidString.prefix(8))
        let socket = session.path + "/mcp.sock"
        guard socket.utf8.count < 104 else { throw MCPProvisioningError.unsafeFilesystem }
        let config: MCPAppHostConfiguration
        if let managed {
            config = MCPAppHostConfiguration(managed: managed, installed: installed, runtimeUID: getuid(),
                teamID: verified.teamID, runDirectory: session, approvalDeadlineNS: deadline)
        } else {
            config = MCPAppHostConfiguration(unconfigured: installed, runtimeUID: getuid(),
                teamID: verified.teamID, runDirectory: session, approvalDeadlineNS: deadline)
        }
        status = "Starting the reviewed MCP helper…"
        startup.enter(.helperLaunch)
        let child = try RuntimeMCPHelper(executable: verified.helper, root: root)
        helper = child
        sessionDirectory = session
        startup.enter(.helperReadiness)
        let ready = try await child.ready(configuration: JSONEncoder().encode(config), deadlineNS: deadline)
        // The helper has already acquired the reviewed ledger and may have
        // advanced its durable history. The runtime rechecks the binding itself.
        guard generation == epoch, child.isAlive, runtime.mcpControl() === control,
              ready.catalogPin == verified.catalogPin, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
            throw MCPProvisioningError.unavailable
        }
        startup.enter(.runtimeAttachment)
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
                accountStatus = managed == nil ? [] : ["Checking managed account connectivity…"]
                status = managed == nil ? "Attached — no MCP servers or accounts configured" : "Attached — reviewed managed MCP access (5 minutes); account reachability is reported by mcp.accounts"
                watch(control, attempt: attempt, child: child, deadline: deadline, epoch: epoch)
                return
            }
        }
        throw MCPProvisioningError.unavailable
    }

    private func watch(_ control: RuntimeMCPControl, attempt: UUID, child: RuntimeMCPHelper,
                       deadline: UInt64, epoch: UUID) {
        let runtimeGeneration = runtime.generation
        monitor = Task { @MainActor [weak self] in
            while !Task.isCancelled, let self, generation == epoch {
                if clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= deadline || !child.isAlive ||
                   runtime.mcpControl() !== control ||
                   (try? control.poll(attempt)) != .pending {
                    connectionEnded("Off — MCP connection ended", deadline: deadline,
                                    runtimeTurnedOff: runtimeTurnedOff(since: runtimeGeneration))
                    return
                }
                do {
                    for snapshot in try child.pollAccounts() {
                        guard generation == epoch else { return }
                        accountStatus = snapshot.servers.map { server in
                            let accounts = server.accounts.map { "\($0.label) [\($0.id)]" }.joined(separator: ", ")
                            return "\(server.server): \(server.status.rawValue) — \(accounts.isEmpty ? "no accounts" : accounts) (last observed)"
                        }
                    }
                } catch {
                    connectionEnded("Off — MCP account status channel ended", deadline: deadline,
                                    runtimeTurnedOff: runtimeTurnedOff(since: runtimeGeneration))
                    return
                }
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    func fail(_ reason: String) {
        shutdown()
        status = reason
        failure = reason
    }

    /// A start that the person cancelled, or that a Stop or Restart of the runtime cut off, is no failure.
    func startEnded(_ error: any Swift.Error, reason: String, runtimeTurnedOff: Bool) {
        let cancelled: [LAError.Code] = [.userCancel, .appCancel, .systemCancel]
        if runtimeTurnedOff || (error as? LAError).map({ cancelled.contains($0.code) }) == true {
            shutdown()
        } else {
            fail(reason)
        }
    }

    /// The helper and its channels also end when the finite approval runs out or the runtime is
    /// stopped or restarted, which is no failure.
    func connectionEnded(_ reason: String, deadline: UInt64, runtimeTurnedOff: Bool) {
        guard clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < deadline else {
            shutdown()
            status = "Off — finite MCP approval expired"
            return
        }
        if runtimeTurnedOff { shutdown() } else { fail(reason) }
    }

    /// A runtime in `error` has faulted. Otherwise stopping, restarting or a new generation was asked for.
    static func turnedOff(_ state: RuntimeState, transitioning: Bool, generationChanged: Bool) -> Bool {
        state != .error && (state == .stopped || transitioning || generationChanged)
    }

    private func runtimeTurnedOff(since generation: UInt64) -> Bool {
        Self.turnedOff(runtime.state, transitioning: runtime.isTransitioning,
                       generationChanged: runtime.generation != generation)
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
        accountStatus = []
        failure = nil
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
            Text("MCP servers").modifier(SettingsRowText()).fontWeight(.semibold)
            Text(owner.status).modifier(SettingsRowText()).textSelection(.enabled)
            ForEach(Array(owner.accountStatus.enumerated()), id: \.offset) { index, text in
                Text(text).textSelection(.enabled)
                    .accessibilityIdentifier("settings.coglets.mcp.account.\(index)")
            }
            Text("Default off. Native review and macOS device-owner authentication are required. Managed servers use an administrator-installed signed hub deployment and node Keychain credential, never a project API key. Connect accounts through the hub; unknown or changed tools stay blocked.").modifier(SettingsRowText())
            ForEach(owner.managedServerIDs, id: \.self) { id in
                Toggle(id, isOn: Binding(get: { owner.selectedManagedIDs.contains(id) }, set: { selected in
                    if selected { owner.selectedManagedIDs.insert(id) } else { owner.selectedManagedIDs.remove(id) }
                })).disabled(owner.enabled || owner.busy)
            }
            if !owner.selectedManagedIDs.isEmpty {
                Toggle("Allow reviewed write tools (confirmation on every call)", isOn: $owner.allowManagedWrites)
                    .disabled(owner.enabled || owner.busy)
            }
            if owner.installationChecked {
                Button(owner.selectedManagedIDs.isEmpty ? "Review metadata access…" : "Review managed access…") { owner.reviewAndEnable() }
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

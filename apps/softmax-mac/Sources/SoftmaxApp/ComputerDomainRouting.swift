import Foundation
import AppKit
import CogletTypes
import SoftmaxCore
import SoftmaxRuntime
import CoreFoundation
import ApplicationServices

extension ShellModel {
    func startLocalHubIfReady() {
        guard !testing, !runtime.isTerminating, let connection = hubConnection,
              connection.isLocalManaged, let device = connection.deviceID else { return }
        localHubSupervisor?.start(
            device: device,
            face: HubPairing.configuredFaceCogletID(in: runtime.directory)
        )
    }

    /// Serialize ownership transitions: no local runtime and computer overlays coexist.
    func reconcileHubRuntime(force: Bool = false) {
        guard !testing, !runtime.isTerminating else { return }
        let destination = hubConnection?.conversationDestination ?? .unknown
        guard force || reconciledDestination != destination else { return }
        applyHubRoute(destination)
    }

    /// Settings > Restart runtime. A router that takes the conversation needs the local
    /// runtime stopped, so it is not booted: the computer tools are registered again instead.
    /// A shell without any router connection restarts it, as before.
    func restartRuntime() async {
        guard !runtime.isTerminating else { return }
        if let destination = hubConnection?.conversationDestination, destination != .local {
            computerBridge?.refreshCatalog()
            applyHubRoute(destination)
        } else {
            // In line with the route transitions, so a router that connects meanwhile stops it.
            let previous = runtimeRouteTask
            runtimeRouteTask = Task { [weak self] in
                await previous?.value
                guard let self, self.hubConnection == nil
                    || self.hubConnection?.conversationDestination == .local else { return }
                await self.runtime.restart()
            }
        }
        await runtimeRouteTask?.value
        faceHost.updateFromShell()
    }

    /// The transition behind `reconcileHubRuntime`, without its guard for testing shells.
    private func applyHubRoute(_ destination: HubDestination) {
        stopHandsFree()
        reconciledDestination = destination
        let previous = runtimeRouteTask
        runtimeRouteTask = Task { [weak self] in
            await previous?.value
            guard let self, !self.runtime.isTerminating,
                  self.hubConnection?.conversationDestination == destination else { return }
            @MainActor func stopComputerRoute() {
                self.computerBridge?.stop()
                self.setComputerBridgeRegistered(false)
                try? self.overlayAdapter.releaseExclusiveResource(owner: self.computerOverlayOwnerID, reason: .kill)
            }
            if destination == .local {
                stopComputerRoute()
                await self.runtime.start()
            } else {
                await self.runtime.stop()
                guard self.hubConnection?.isLocalManaged == true,
                      self.hubConnection?.state == .connected,
                      let root = self.localHubSupervisor?.root,
                      let device = self.hubConnection?.deviceID else { stopComputerRoute(); return }
                do {
                    let owner = OverlaySurfaceOwner { [weak self] in self?.overlayAdapter ?? OverlayAdapter() }
                    try await owner.acquireResource(owner: self.computerOverlayOwnerID)
                    self.computerBridge?.start(root: root, device: device)
                } catch { return }
            }
        }
    }

    func performComputerCall(_ call: [String: Any]) async -> [String: Any] {
        guard hubConnection?.isLocalManaged == true, hubConnection?.state == .connected,
              runtime.state == .stopped, let name = call["capability"] as? String,
              let args = call["arguments"] as? [String: Any] else { return ["error": "Unavailable"] }
        if name == Self.screenContextCapability { return await screenContextFacts() }
        // Plugin tools are not in the frozen CBOR surface contract: they are validated by
        // `AgentToolArguments` (closed objects, types, byte limits) inside the dispatcher.
        if AgentToolName.handles(name) {
            let launchObserver = realtimeVoice?.routerLaunchObserver()
            let result = await AppLaunchDispatch.$observer.withValue(launchObserver) { await agentTools.perform(name, args) }
            if !testing, name == WindowArrangeCore.arrangeTool, result["error"] as? String == "NoAccessibility",
               let turn = call["turn_id"] as? String, turn == faceHost.hubConversation.turn, !Task.isCancelled {
                permissionRecovery.show(.noAccessibility, turn: turn,
                    request: browserTurnTools.recoveryRequest(for: turn),
                    eligible: { [weak self] in
                        guard let self else { return false }
                        return PermissionRecoveryEligibility.allows(refusedTurn: turn,
                            currentTurn: self.faceHost.hubConversation.turn)
                            && self.hubConnection?.state == .connected
                            && self.hubConnection?.isLocalManaged == true
                            && self.runtime.state == .stopped
                    }, openPermission: { [weak self] in self?.openPrivacy("Privacy_Accessibility") },
                    isGranted: { AXIsProcessTrusted() },
                    continueRequest: { [weak self] in self?.continueAfterPermissionGrant($0) })
            }
            return result
        }
        // Browser calls answer with the adapter's own error codes, which the planner explains.
        if BrowserTurnTools.operations[name] != nil {
            return await browserTurnTools.perform(name, args, turn: call["turn_id"] as? String)
        }
        if name == BrowserTurnTools.lookCapability {
            return await browserTurnTools.look(args, turn: call["turn_id"] as? String)
        }
        do {
            let wire = try Self.computerWire(args)
            // Validate the frozen surface contract before any native effect.
            let rules = ["screen.active_window": "screen-empty", "overlay.card": "overlay-card",
                         "overlay.clear": "overlay-target", "overlay.image": "overlay-image", "macos.open_file": "macos-open-file"]
            guard let rule = rules[name] else { return ["error": "Unsupported"] }
            _ = try CBORCodec.encode(rule: rule, value: wire)
            switch name {
            case "screen.active_window":
                let snapshot = try await computerScreenOwner.captureReadSnapshot(owner: computerOverlayOwnerID)
                guard let value = snapshot[name] else { return ["error": "Unavailable"] }
                return try Self.computerJSON(value) as? [String: Any] ?? ["error": "Unavailable"]
            case "overlay.card":
                let owner = OverlaySurfaceOwner { [weak self] in self?.overlayAdapter ?? OverlayAdapter() }
                let result = try await owner.performAction(operation: name, args: wire, owner: computerOverlayOwnerID, actionID: call["id"] as? String ?? "")
                return try Self.computerJSON(result) as? [String: Any] ?? [:]
            case "overlay.clear":
                _ = try overlayAdapter.clear(try OverlayTargetPayload(id: args["id"] as? String), owner: computerOverlayOwnerID)
                return [:]
            case "overlay.image":
                guard let id = args["id"] as? String, let title = args["title"] as? String,
                      let path = args["path"] as? String,
                      let anchor = args["anchor"] as? [String: Any],
                      let display = (args["display_id"] ?? anchor["display_id"]) as? UInt64,
                      let x = anchor["x_milli"] as? Int, let y = anchor["y_milli"] as? Int else { throw HubError.unavailable }
                let caption = args["caption"] as? String ?? ""
                let file = try SafeWorkspaceFileOpener.validate(path: path, image: true)
                let decoded = try await Task.detached { try OverlayImageDecoder.decode(file) }.value
                guard hubConnection?.isLocalManaged == true, hubConnection?.state == .connected,
                      runtime.state == .stopped, !Task.isCancelled else { throw HubError.unavailable }
                let card: CBORValue = .map([
                    .init("id", .text(id)), .init("display_id", .unsigned(display)),
                    .init("x_milli", .unsigned(UInt64(x))), .init("y_milli", .unsigned(UInt64(y))),
                    .init("title", .text(title)), .init("markdown", .text(caption.isEmpty ? file.displayPath : caption)),
                    .init("pinnable", .boolean(args["pinnable"] as? Bool ?? true))
                ])
                _ = try CBORCodec.encode(rule: "overlay-card", value: card)
                let payload = try OverlayCardPayload(id: id, displayID: display, xMilli: x, yMilli: y,
                                                     title: title, markdown: caption.isEmpty ? file.displayPath : caption,
                                                     pinnable: args["pinnable"] as? Bool ?? true)
                _ = try overlayAdapter.card(payload, owner: computerOverlayOwnerID)
                let panel = try overlayAdapter.windowManager.ensurePanel(for: display)
                overlayAdapter.cardStore.setImage(decoded.image, id: id, canvas: panel.canvasView)
                return ["id": id, "path": file.displayPath]
            case "macos.open_file":
                guard let path = args["path"] as? String else { throw HubError.unavailable }
                let file = try SafeWorkspaceFileOpener.validate(path: path)
                try SafeWorkspaceFileOpener.open(file, reveal: args["reveal_in_finder"] as? Bool ?? false)
                return ["opened": true, "display_path": file.displayPath]
            default: return ["error": "Unsupported"]
            }
        } catch { return ["error": "Denied"] }
    }
    private static func computerWire(_ object: Any) throws -> CBORValue {
        switch object {
        case let value as String: return .text(value)
        case let value as NSNumber:
            if CFGetTypeID(value) == CFBooleanGetTypeID() { return .boolean(value.boolValue) }
            guard value.doubleValue.isFinite, value.doubleValue.rounded() == value.doubleValue,
                  value.doubleValue >= 0, value.doubleValue < Double(UInt64.max) else { throw HubError.unavailable }
            return .unsigned(value.uint64Value)
        case let value as [String: Any]: return .map(try value.map { .init($0.key, try computerWire($0.value)) })
        case let value as [Any]: return .array(try value.map(computerWire))
        case is NSNull: return .null
        default: throw HubError.unavailable
        }
    }
    private static func computerJSON(_ value: CBORValue) throws -> Any {
        switch value {
        case .text(let value): return value
        case .unsigned(let value): return value
        case .negative(let value): return value
        case .boolean(let value): return value
        case .null: return NSNull()
        case .array(let values): return try values.map(computerJSON)
        case .map(let entries): return try Dictionary(uniqueKeysWithValues: entries.map { ($0.key, try computerJSON($0.value)) })
        }
    }
}

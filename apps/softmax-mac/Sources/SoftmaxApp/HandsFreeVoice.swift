import AppKit
import Foundation
import SoftmaxCore
import CogletSurface
import FaceMac

@MainActor extension AppRealtimeVoice {
    /// Stop hardware synchronously. Never wait for WebSocket or SDK cleanup to mute.
    func stopHandsFree() {
        guard let shell else { return }
        shell.captureModePlayback.duplex.onFrame = nil
        let wasLive = shell.handsFreeLive
        showHandsFreeLive(false)
        // Stop/sample the renderer and truncate at the heard position while the
        // duplex graph still owns its clock. stopCapture releases that graph and
        // switches CaptureModePlayback to the unrelated PTT clock. All of this is
        // synchronous: no new mic frames or asynchronous cleanup can delay mute.
        if wasLive { session.interrupt() }
        stopHandsFreeCapture()
        handsInput.reset(); handsTurnOpen = false
    }
    /// The one owner of the live-microphone indicators (menu bar and orb).
    func showHandsFreeLive(_ live: Bool) {
        shell?.handsFreeLive = live; shell?.faceHost.liveMicrophone = live
    }
    /// One echo-cancelled microphone frame from the duplex graph.
    func handsFreeFrame(_ frame: PCMFrame) {
        guard let shell, shell.handsFreeLive else { return }
        guard (shell.ptt.permissionProvider?() ?? shell.permissions).canUseGlobalPushToTalk else { shell.handsFree = false; return }
        let result = handsInput.accept(frame, operation: handsOperation)
        if result.started {
            handsOperation &+= 1
            handsTurnOpen = true
            // Barges in on a reply without tearing the socket down, and leaves a
            // still-connecting session alone so the newer utterance replaces its input.
            session.replaceTurn(operation: handsOperation)
        }
        if handsTurnOpen { session.liveFrame(frame, operation: handsOperation) }
        if let utterance = result.utterance {
            session.submit(Utterance(operationID: handsOperation, frames: utterance.frames,
                startedAt: utterance.startedAt, endedAt: utterance.endedAt))
            handsTurnOpen = false
        }
    }
    func captureModeChanged() {
        guard let shell else { return }
        stopHandsFree()
        shell.ptt.cancel(); shell.faceHost.stopRealtime()
        shell.cancelHubConversation(); shell.runtime.cancelOutput()
        warm.close(); session.cancelTurn(); session.close()
        let selection = UUID(); captureSelection = selection
        if shell.testing { return }
        let previous = captureSwitch
        let observations = shell.realtimeEventDelivery
        let requested = shell.handsFree
        captureSwitch = Task { [weak self, weak shell] in
            await previous?.value; await observations?.value
            guard let self, let shell, self.captureSelection == selection else { return }
            // Closing the old SDK session drains its work, advances the durable
            // grant/work epochs, then advertises the new marker before new capture.
            let ready = await shell.runtime.selectCaptureMode(requested ? .handsFree : .pushToTalk)
            guard self.captureSelection == selection else { return }
            guard requested else { self.activity(); return }
            guard ready, !shell.testing, !self.sleeping, !NSApp.isHidden, !shell.faceHost.elsewhere.value, !self.browserWork.selected, shell.permissions.microphone == .granted,
                  shell.permissions.canUseGlobalPushToTalk,
                  shell.hasWorkingRouter, !self.session.transcriptionOnly,
                  shell.preferredVoiceRoute == .openaiRealtime || shell.preferredVoiceRoute == .geminiLive else {
                shell.handsFree = false
                shell.voiceRouteReason = "hands_free_unavailable"
                return
            }
            let duplex = shell.captureModePlayback.duplex
            duplex.onFailure = { [weak shell] in shell?.handsFree = false }
            duplex.onFrame = { [weak self] frame in self?.handsFreeFrame(frame) }
            do {
                try duplex.startCapture()
                self.showHandsFreeLive(true)
                shell.onTalkWillStart?()
                self.warm.turnBegan(); self.session.warm()
            } catch {
                self.stopHandsFree(); shell.handsFree = false
                shell.voiceRouteReason = "hands_free_aec_unavailable"
            }
        }
    }
}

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
        shell.handsFreeLive = false; shell.faceHost.liveMicrophone = false
        // Stop/sample the renderer and truncate at the heard position while the
        // duplex graph still owns its clock. stopCapture releases that graph and
        // switches CaptureModePlayback to the unrelated PTT clock. All of this is
        // synchronous: no new mic frames or asynchronous cleanup can delay mute.
        if wasLive { session.interrupt() }
        stopHandsFreeCapture()
        handsInput.reset(); handsTurnOpen = false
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
            guard ready, !shell.testing, !self.sleeping, !NSApp.isHidden, !self.browserWork.selected, shell.permissions.microphone == .granted,
                  shell.permissions.canUseGlobalPushToTalk,
                  shell.hasWorkingRouter, !self.session.transcriptionOnly,
                  shell.preferredVoiceRoute == .openaiRealtime || shell.preferredVoiceRoute == .geminiLive else {
                shell.handsFree = false
                shell.voiceRouteReason = "hands_free_unavailable"
                return
            }
            let duplex = shell.captureModePlayback.duplex
            duplex.onFailure = { [weak shell] in shell?.handsFree = false }
            duplex.onFrame = { [weak self, weak shell] frame in
                guard let self, let shell, shell.handsFreeLive else { return }
                guard (shell.ptt.permissionProvider?() ?? shell.permissions).canUseGlobalPushToTalk else { shell.handsFree = false; return }
                let result = self.handsInput.accept(frame, operation: self.handsOperation)
                if result.started {
                    // Same non-destructive cancellation/drain path as PTT barge-in.
                    self.session.interrupt()
                    self.handsOperation &+= 1
                    self.handsTurnOpen = true
                    self.session.begin(operation: self.handsOperation)
                }
                if self.handsTurnOpen { self.session.liveFrame(frame, operation: self.handsOperation) }
                if let utterance = result.utterance {
                    self.session.submit(Utterance(operationID: self.handsOperation, frames: utterance.frames,
                        startedAt: utterance.startedAt, endedAt: utterance.endedAt))
                    self.handsTurnOpen = false
                }
            }
            do {
                try duplex.startCapture()
                shell.handsFreeLive = true; shell.faceHost.liveMicrophone = true
                shell.onTalkWillStart?()
                self.warm.turnBegan(); self.session.warm()
            } catch {
                self.stopHandsFree(); shell.handsFree = false
                shell.voiceRouteReason = "hands_free_aec_unavailable"
            }
        }
    }
}

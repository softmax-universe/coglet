import AppKit
import SwiftUI
import SoftmaxCore
import BabybearFace

/// A presentation projection only. Playback receipts and expression expiry stay
/// with FaceHost/FaceDriver; no procedural level is used for a quiet speaker.
struct BabybearPresentation {
    let expression: String
    let mode: FloatingBearMode
    let level: Double
    let mouth: Double
    let intensity: Double

    @MainActor init(driver: any FaceDriver) {
        let parameters = driver.parameters(reduceMotion: true)
        var expression = driver.state.label.lowercased()
        switch driver.expression {
        case .neutral: break
        case .concerned: expression = "sad"
        default: expression = driver.expression.rawValue
        }
        self.expression = expression
        switch driver.state {
        case .idle: mode = .quiet; level = 0; mouth = 0
        case .thinking: mode = .think; level = 0; mouth = 0
        case .listening(let input): mode = .mic; level = FloatingBearStyle.level(input); mouth = 0
        case .speaking(let output):
            mode = .reply; level = FloatingBearStyle.level(output); mouth = FloatingBearStyle.level(output)
        }
        // Preserve the existing contract's continuous happy/concerned intensity.
        switch driver.expression {
        case .happy: intensity = parameters.happy
        case .concerned: intensity = parameters.concerned
        default: intensity = 1
        }
    }
}

/// Drawing-only host: the native button retains mouse, drag and AX ownership.
final class BabybearCanvas<Content: View>: NSHostingView<Content> {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

struct BabybearPresence: View {
    @ObservedObject var host: FaceHost
    @Environment(\.softmaxFreezeMotion) private var freezeMotion
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var visible: Bool

    var body: some View {
        let state = BabybearPresentation(driver: host.driver)
        var bear = FloatingBear(expression: state.expression, mouth: state.mouth,
            mode: state.mode, level: state.level, renderer: freezeMotion ? .plush : .automatic,
            still: freezeMotion || reduceMotion ? 0.5 : nil, bars: 5)
        bear.intensity = state.intensity
        return bear
            .environment(\.faceSceneVisible, visible)
            .environment(\.bearForeheadBadge, host.presenceBadge.map { BearForeheadBadge(symbol: $0.symbol, label: $0.label) })
            .overlay(alignment: .bottom) {
                if let status = host.voiceStatus {
                    Text(status).font(.caption2).multilineTextAlignment(.center)
                        .padding(4).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 6))
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Babybear, \(host.presenceBadge.map { "present in \($0.label), " } ?? "")\(host.voiceStatus ?? host.driver.state.label)")
    }
}

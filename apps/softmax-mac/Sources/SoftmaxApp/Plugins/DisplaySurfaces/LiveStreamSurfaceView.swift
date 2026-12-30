import AppKit
import SoftmaxCore
import SwiftUI

/// The entire window becomes a floating mini-player, not just the video: the privacy strip and
/// End Drop-In remain visible. Fullscreen likewise keeps all local privacy controls in the window.
struct LiveStreamSurfaceView: View {
    @ObservedObject var session: LiveStreamSession
    var end: () -> Void
    var pictureInPicture: () -> Void
    var fullscreen: () -> Void
    var onFrame: ((String, CGRect) -> Void)?
    @State private var held = false

    var body: some View {
        VStack(spacing: 8) {
            Text(session.ended ? "Drop-In ended · Mic off" :
                session.micActive ? "LIVE · Microphone active" : "LIVE · Microphone off")
                .fontWeight(.semibold)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity)
                .padding(8)
                .foregroundStyle(.white).background(.black)
                .accessibilityIdentifier("live.privacy")
                .background { report("privacy") }
            ZStack {
                Color.black
                if let image = session.image {
                    Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
                } else {
                    Text(session.ended ? "Drop-In ended" : "Connecting…").foregroundStyle(.white)
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .bottom) {
                if !session.failures.isEmpty {
                    GeometryReader { geometry in
                        VStack {
                            Spacer(minLength: 0)
                            ScrollView {
                                LiveStreamFailureView(failures: session.failures)
                            }
                            .frame(height: min(96, geometry.size.height))
                            .background(.black)
                            .accessibilityIdentifier("live.failures")
                            .background { report("failures") }
                        }
                    }
                }
            }
            .clipped()
            ScrollView(.horizontal) {
                HStack(spacing: 12) {
                    Button(session.muted ? "Unmute room" : "Mute room") { session.setMuted(!session.muted) }
                    Button("Picture in Picture", action: pictureInPicture)
                    Button("Fullscreen", action: fullscreen)
                    if session.canTalk {
                        Button(session.micActive ? "Stop talking" : "Two-way audio") {
                            session.setTalking(!session.micActive && !session.requestingMic)
                        }
                        Text("Hold to talk")
                            .padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
                            .accessibilityAddTraits(.isButton)
                            .accessibilityAction { session.setTalking(!session.micActive) }
                            .gesture(DragGesture(minimumDistance: 0).onChanged { _ in
                                if !held { held = true; session.setTalking(true) }
                            }.onEnded { _ in held = false; session.setTalking(false) })
                    }
                    ForEach(session.source.controls) { control in
                        Button(control.label) { session.control(control.id) }
                    }
                }.padding(8)
            }
            .fixedSize(horizontal: false, vertical: true)
            .disabled(session.ended)
            Button("End Drop-In", action: end)
                .keyboardShortcut(.cancelAction)
                .padding(.bottom, 8)
                .accessibilityIdentifier("live.end")
                .background { report("end") }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .onAppear { session.start() }
        .onDisappear { held = false; session.setTalking(false) }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in
            held = false; session.setTalking(false)
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification)) { _ in
            held = false; session.setTalking(false)
        }
    }

    @ViewBuilder private func report(_ id: String) -> some View {
        if let onFrame {
            Color.clear.onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { onFrame(id, $0) }
        }
    }
}

/// Explicit opaque colors keep actionable errors readable over any video in either appearance.
/// The containing viewport scrolls, rather than taking space from the privacy strip or End action.
struct LiveStreamFailureView: View {
    let failures: [String]
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(failures, id: \.self) { failure in
                Text(failure)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .padding(8)
        .foregroundStyle(.white)
        .background(.black)
    }
}

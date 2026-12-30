import SoftmaxCore
import SwiftUI

/// Parts of the player, reported for native layout tests.
enum AudioSurfaceElement: Hashable { case waveform, back, play, forward, speed(Float), transcript }

/// Waveform and transport above, transcript below. The upper part takes its own height and scrolls
/// only when the window is too short for it. Host inside `SoftmaxWindowRoot`.
struct AudioSurfaceView: View {
    @ObservedObject var session: AudioSurfaceSession
    var onFrame: ((AudioSurfaceElement, CGRect) -> Void)? = nil
    @Environment(\.softmaxTextScale) private var textScale
    @Environment(\.colorScheme) private var scheme
    @State private var showTranscript = true
    @State private var playerHeight: CGFloat = 0

    /// The least the transcript keeps when the player above it has to scroll.
    private static let transcriptHeight: CGFloat = 96

    private var accent: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.accent : SoftmaxDesignTokens.Light.accent }
    private var muted: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.muted : SoftmaxDesignTokens.Light.muted }

    var body: some View {
        let transcriptShown = showTranscript && !session.audio.transcript.isEmpty
        GeometryReader { viewport in
            VStack(spacing: 0) {
                ScrollView {
                    player.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { playerHeight = $0 }
                }
                .frame(height: transcriptShown
                    ? min(playerHeight, max(0, viewport.size.height - Self.transcriptHeight))
                    : viewport.size.height)
                if transcriptShown {
                    Divider()
                    transcript
                }
            }
        }
    }

    private var player: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[2]) {
            switch session.phase {
            case .loading:
                HStack { ProgressView().controlSize(.small); Text("Loading audio…") }
            case .failed:
                Text("Unable to play this audio.").modifier(SoftmaxErrorText())
                    .fixedSize(horizontal: false, vertical: true)
                Button("Try again") { session.retry() }
            case .ready:
                waveform
                Text("\(Self.clock(session.time)) / \(Self.clock(session.duration))")
                    .monospacedDigit()
                transport
                speeds
            }
            if !session.audio.transcript.isEmpty {
                Toggle("Show transcript", isOn: $showTranscript)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(SoftmaxDesignTokens.spacing[2])
    }

    private var waveform: some View {
        GeometryReader { area in
            Canvas { context, size in
                let played = session.duration > 0 ? size.width * session.time / session.duration : 0
                let peaks = session.peaks.isEmpty ? [0] : session.peaks
                let step = size.width / CGFloat(peaks.count)
                for (index, peak) in peaks.enumerated() {
                    let height = max(2, size.height * CGFloat(peak))
                    let bar = CGRect(x: CGFloat(index) * step, y: (size.height - height) / 2,
                                     width: max(1, step * 0.7), height: height)
                    context.fill(Path(bar), with: .color(bar.midX <= played ? accent : muted))
                }
                context.fill(Path(CGRect(x: min(max(0, played - 1), size.width - 2), y: 0,
                                         width: 2, height: size.height)), with: .color(.primary))
            }
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0).onChanged { drag in
                guard area.size.width > 0 else { return }
                session.seek(to: session.duration * drag.location.x / area.size.width)
            })
        }
        .frame(height: 72)
        .accessibilityElement()
        .accessibilityLabel("Playback position")
        .accessibilityValue("\(Self.clock(session.time)) of \(Self.clock(session.duration))")
        .accessibilityAdjustableAction { direction in
            session.skip(direction == .increment ? AudioSurfaceSession.skipSeconds : -AudioSurfaceSession.skipSeconds)
        }
        .background { reporter(.waveform) }
    }

    private func columns(minimum: CGFloat) -> [GridItem] {
        [GridItem(.adaptive(minimum: minimum * textScale), spacing: SoftmaxDesignTokens.spacing[1], alignment: .leading)]
    }

    private var transport: some View {
        LazyVGrid(columns: columns(minimum: 80), alignment: .leading, spacing: SoftmaxDesignTokens.spacing[1]) {
            Button("−10 s") { session.skip(-AudioSurfaceSession.skipSeconds) }
                .keyboardShortcut(.leftArrow, modifiers: [])
                .accessibilityLabel("Back 10 seconds")
                .background { reporter(.back) }
            Button(session.playing ? "Pause" : "Play") { session.togglePlay() }
                .keyboardShortcut(.space, modifiers: [])
                .background { reporter(.play) }
            Button("+10 s") { session.skip(AudioSurfaceSession.skipSeconds) }
                .keyboardShortcut(.rightArrow, modifiers: [])
                .accessibilityLabel("Forward 10 seconds")
                .background { reporter(.forward) }
        }
    }

    /// Buttons rather than a pop-up menu, whose title does not follow Text size.
    private var speeds: some View {
        LazyVGrid(columns: columns(minimum: 64), alignment: .leading, spacing: SoftmaxDesignTokens.spacing[1]) {
            ForEach(AudioSurfaceSession.rates, id: \.self) { rate in
                let selected = session.rate == rate
                Button(String(format: "%@%g×", selected ? "✓ " : "", rate)) { session.setRate(rate) }
                    .accessibilityLabel(String(format: "Speed %g times", rate))
                    .accessibilityAddTraits(selected ? .isSelected : [])
                    .background { reporter(.speed(rate)) }
            }
        }
    }

    private var transcript: some View {
        let active = session.activeSpan
        return ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[0]) {
                    ForEach(session.audio.transcript.indices, id: \.self) { index in
                        row(index, active: index == active).id(index)
                    }
                }
                .padding(SoftmaxDesignTokens.spacing[2])
            }
            .onAppear { if let active { scroll.scrollTo(active, anchor: .center) } }
            .onChange(of: active) { _, changed in
                if let changed { scroll.scrollTo(changed, anchor: .center) }
            }
        }
        .background { reporter(.transcript) }
    }

    private func row(_ index: Int, active: Bool) -> some View {
        let span = session.audio.transcript[index]
        return Button { session.seek(to: span.start) } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.clock(span.start)).softmaxFont(SoftmaxDesignTokens.fontCaption).monospacedDigit()
                Text(verbatim: span.text).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(SoftmaxDesignTokens.spacing[1])
            .background(active ? accent.opacity(0.16) : Color.clear,
                        in: RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusControl))
            .overlay(alignment: .leading) { if active { Rectangle().fill(accent).frame(width: 3) } }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    @ViewBuilder private func reporter(_ element: AudioSurfaceElement) -> some View {
        if let onFrame {
            Color.clear.onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { onFrame(element, $0) }
        }
    }

    static func clock(_ seconds: Double) -> String {
        let total = Int(max(0, seconds.isFinite ? seconds : 0))
        let tail = String(format: "%02d", total % 60)
        return total < 3600 ? "\(total / 60):\(tail)"
            : "\(total / 3600):\(String(format: "%02d", total / 60 % 60)):\(tail)"
    }
}

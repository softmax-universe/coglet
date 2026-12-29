import AVFoundation
import AVKit
import SwiftUI

/// Seam over the playback object so tests can observe release on close without AVFoundation.
@MainActor protocol MoviePlayerHandle: AnyObject {
    func stopAndRelease()
}

/// Residual risk (documented in docs/design/softmax-mac-plugins.md): only the initial URL is checked
/// against `DisplayURLPolicy`; `AVPlayer` exposes no redirect hook, so redirects/HLS segments it follows
/// are not re-validated. Images and web surfaces do re-validate every redirect/navigation.
///
/// Owns the `AVPlayer` of one movie surface. `stopAndRelease` pauses, drops the item and the player.
@MainActor final class MoviePlayerSession: ObservableObject, MoviePlayerHandle {
    @Published private(set) var player: AVPlayer?
    @Published private(set) var failure: String?
    private(set) var released = false
    private let url: URL
    private var statusObservation: NSKeyValueObservation?

    init(url: URL) {
        self.url = url
        player = AVPlayer()
        install(AVPlayerItem(url: url))
    }

    /// Observe the actual item; callbacks queued before retry/close cannot affect its replacement.
    func install(_ item: AVPlayerItem) {
        guard !released else { return }
        statusObservation?.invalidate()
        failure = nil
        player?.replaceCurrentItem(with: item)
        statusObservation = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            Task { @MainActor [weak self, weak item] in
                guard let self, let item, !self.released,
                      self.player?.currentItem === item else { return }
                self.itemStatusChanged(item.status)
            }
        }
    }

    func itemStatusChanged(_ status: AVPlayerItem.Status) {
        guard !released else { return }
        failure = status == .failed ? "Unable to load video from \(displaySourceName(url))" : nil
    }

    func retry() {
        guard !released else { return }
        install(AVPlayerItem(url: url))
        play()
    }

    func play() { player?.play() }

    func stopAndRelease() {
        guard !released else { return }
        released = true
        statusObservation?.invalidate()
        statusObservation = nil
        failure = nil
        player?.pause()
        player?.replaceCurrentItem(with: nil)
        player = nil
    }
}

/// Parts of the failure column, reported for native layout tests.
enum MovieRecoveryElement: Hashable { case content, message, retry }

/// Mounted without `SoftmaxWindowRoot`, so it reads Text size itself. The canvas and the failure
/// treatment stay black with white content in every Appearance.
struct MovieSurfaceView: View {
    @ObservedObject var session: MoviePlayerSession
    @AppStorage private var textScale: Double
    private let onRecoveryFrame: ((MovieRecoveryElement, CGRect) -> Void)?

    init(session: MoviePlayerSession, defaults: UserDefaults = .standard,
         onRecoveryFrame: ((MovieRecoveryElement, CGRect) -> Void)? = nil) {
        self.session = session
        _textScale = AppStorage(wrappedValue: 1.0, "textScale", store: defaults)
        self.onRecoveryFrame = onRecoveryFrame
    }

    var body: some View {
        Group {
            if let player = session.player {
                PlayerView(player: player).onAppear { session.play() }
            } else {
                Color.black
            }
        }
        .background(Color.black)
        .overlay {
            if let failure = session.failure {
                recovery(failure)
            }
        }
    }

    /// Centred while it fits; a long source name at a large Text size scrolls instead of clipping.
    private func recovery(_ failure: String) -> some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(spacing: SoftmaxDesignTokens.spacing[2]) {
                    Text(verbatim: failure)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .background { frameReporter(.message) }
                    Button("Try again") { session.retry() }
                        .buttonStyle(MovieRetryButtonStyle())
                        .background { frameReporter(.retry) }
                }
                .padding(SoftmaxDesignTokens.spacing[3])
                .frame(maxWidth: .infinity, minHeight: viewport.size.height)
                .background { frameReporter(.content) }
            }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .environment(\.softmaxTextScale, textScale)
        .foregroundStyle(.white)
        .background(Color.black)
        .environment(\.colorScheme, .dark) // Dark scroller styling on the black canvas.
    }

    @ViewBuilder private func frameReporter(_ element: MovieRecoveryElement) -> some View {
        if let onRecoveryFrame {
            Color.clear.onGeometryChange(for: CGRect.self) { proxy in
                proxy.frame(in: .global)
            } action: { onRecoveryFrame(element, $0) }
        }
    }
}

/// Black on white whatever the Appearance or window focus; a native bordered button follows
/// both and can put white text on a light bezel over the black canvas.
private struct MovieRetryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(.black)
            .padding(.horizontal, SoftmaxDesignTokens.spacing[2])
            .padding(.vertical, SoftmaxDesignTokens.spacing[1])
            .background(configuration.isPressed ? Color(white: 0.75) : Color.white,
                        in: RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusControl))
    }
}

/// `AVPlayerView` wrapped directly instead of SwiftUI's `VideoPlayer`. `VideoPlayer` lives in the
/// `_AVKit_SwiftUI` overlay, and a build that referenced only that overlay did not link AVKit, so the
/// app aborted resolving the `AVPlayerView` superclass. Naming the class here makes the app link AVKit.
private struct PlayerView: NSViewRepresentable {
    let player: AVPlayer

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.player = player
        return view
    }

    func updateNSView(_ view: AVPlayerView, context: Context) {
        if view.player !== player { view.player = player }
    }

    static func dismantleNSView(_ view: AVPlayerView, coordinator: ()) {
        view.player = nil
    }
}

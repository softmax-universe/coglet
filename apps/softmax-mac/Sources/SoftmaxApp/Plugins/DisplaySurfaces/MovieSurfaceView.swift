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

struct MovieSurfaceView: View {
    @ObservedObject var session: MoviePlayerSession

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
                VStack(spacing: 12) {
                    Text(verbatim: failure)
                    Button("Try again") { session.retry() }
                }
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.black)
            }
        }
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

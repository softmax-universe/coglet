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
    private(set) var released = false

    init(url: URL) { player = AVPlayer(url: url) }

    func play() { player?.play() }

    func stopAndRelease() {
        guard !released else { return }
        released = true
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

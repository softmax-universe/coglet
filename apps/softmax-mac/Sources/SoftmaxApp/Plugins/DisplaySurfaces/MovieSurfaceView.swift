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
                VideoPlayer(player: player).onAppear { session.play() }
            } else {
                Color.black
            }
        }
        .background(Color.black)
    }
}

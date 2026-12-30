import SoftmaxCore
import SwiftUI

/// Re-read the factory's view after an accepted update, even if its session is not ObservableObject.
@MainActor final class DisplayPresentationViewModel: ObservableObject {
    @Published var view: AnyView
    init(_ view: AnyView) { self.view = view }
}

struct DisplayPresentationView: View {
    @ObservedObject var model: DisplayPresentationViewModel
    var body: some View { model.view }
}

/// Built-in factories and contributed sessions enter the same native window host.
/// Keeping these factories keyed by kind means adding a native presentation need not grow a window switch.
@MainActor enum BuiltInDisplayViews {
    struct Presentation {
        let view: AnyView
        let player: (any MoviePlayerHandle)?
    }
    typealias Factory = (DisplayContent, DisplayURLPolicy) -> Presentation?
    static let factories: [String: Factory] = [
        "image": { content, policy in
            switch content {
            case .image(let url):
                return Presentation(view: AnyView(ImageSurfaceView(url: url, policy: policy)), player: nil)
            case .imageCollection(let collection):
                return Presentation(view: AnyView(ImageSurfaceView(collection: collection, policy: policy)), player: nil)
            default: return nil
            }
        },
        "movie": { content, _ in
            guard case .movie(let url) = content else { return nil }
            let session = MoviePlayerSession(url: url)
            return Presentation(view: AnyView(MovieSurfaceView(session: session)), player: session)
        },
        "web": { content, policy in
            guard case .web(let url) = content else { return nil }
            return Presentation(view: AnyView(WebSurfaceView(url: url, policy: policy)), player: nil)
        },
        "text": { content, _ in
            guard case .text(let text) = content else { return nil }
            return Presentation(view: AnyView(SoftmaxWindowRoot { TextSurfaceView(text: text, isTable: false) }), player: nil)
        },
        "table": { content, _ in
            guard case .table(let text) = content else { return nil }
            return Presentation(view: AnyView(SoftmaxWindowRoot { TextSurfaceView(text: text, isTable: true) }), player: nil)
        }
    ]
}

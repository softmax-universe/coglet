import SwiftUI
import MetalKit
import BearKit
import SoftmaxCore

/// Shares immutable assets, never a controller/player: each visible face owns its pose.
@MainActor final class BundledBearProvider: BearAvatarProvider {
    let bears = Set(BearCatalog.bears.dropFirst().map(\.id))
    let schemes = Set(BearCatalog.schemes.map(\.id))
    let behaviours: Set<String> = ["idle", "happy", "sad", "concerned", "thinking", "listening",
                                   "speaking", "working", "long-wait", "disconnected"]
    private let loadAssets: () throws -> BearAssets
    private lazy var assets: Result<BearAssets, Error> = Result { try loadAssets() }
    init(loadAssets: @escaping () throws -> BearAssets = { try BearAssets(folder: BearKitResources.folder) }) {
        self.loadAssets = loadAssets
    }
    func controller(_ id: String, scheme: String) throws -> BearController {
        // Catalog order is the stable file number, not a display-name or palette lookup.
        guard let number = BearCatalog.bears.firstIndex(where: { $0.id == id }), number > 0 else {
            throw BearError.missing(id)
        }
        return try BearController(assets: assets.get(), bear: number, scheme: scheme)
    }
    func view(_ input: BearAvatarInput, fallback: @escaping () -> AnyView) -> AnyView? {
        guard bears.contains(input.bear), schemes.contains(input.scheme) else { return nil }
        return AnyView(BundledBearFace(provider: self, input: input, fallback: fallback).id(input.bear))
    }
}

@MainActor final class BundledBearSession: ObservableObject {
    @Published var controller: BearController?
    @Published var failed = false
    private var previous: BearAvatarInput?
    private var stateName: String?
    private var thinkingSince: ContinuousClock.Instant?
    private let clock = ContinuousClock()

    func update(_ input: BearAvatarInput, provider: BundledBearProvider) {
        guard !failed else { return }
        do {
            if controller == nil { controller = try provider.controller(input.bear, scheme: input.scheme) }
            guard let controller else { return }
            if previous?.scheme != input.scheme { controller.setScheme(input.scheme) }
            if input.behaviour == "thinking" {
                if thinkingSince == nil { thinkingSince = clock.now }
            } else { thinkingSince = nil }
            applyState(input)
            previous = input
        } catch { fail() }
    }
    func applyState(_ input: BearAvatarInput) {
        guard let controller else { return }
        let longWait = thinkingSince.map { $0.duration(to: clock.now) >= .seconds(12) } ?? false
        let name = input.behaviour == "thinking" && longWait ? "long-wait" : input.behaviour
        // Never restart a thinking sequence for each voice-level or view update.
        let resolved = name == "concerned" ? "sad" : name
        if stateName != resolved || previous?.intensity != input.intensity {
            controller.setState(resolved, intensity: input.intensity)
            stateName = resolved
        }
        // Zero, not nil: BearKit's nil permits a canned speech track.
        let mouth = input.mouth.isFinite ? min(1, max(0, input.mouth)) : 0
        controller.voiceLevel = { mouth }
        controller.isStill = input.still
        controller.isVisible = input.visible
    }
    func fail() { controller = nil; failed = true }
}

private struct BundledBearFace: View {
    let provider: BundledBearProvider
    let input: BearAvatarInput
    let fallback: () -> AnyView
    @StateObject private var session = BundledBearSession()
    var body: some View {
        Group {
            if let controller = session.controller, !session.failed {
                BundledBearHost(controller: controller, input: input, session: session)
            } else { fallback() }
        }
        .onAppear { session.update(input, provider: provider) }
        .onChange(of: input) { _, value in session.update(value, provider: provider) }
        .task(id: input.behaviour) {
            guard input.behaviour == "thinking" else { return }
            do { try await Task.sleep(for: .seconds(12)) } catch { return }
            session.applyState(input)
        }
    }
}

/// Avoid BearView's independent Reduce Motion writer: the app combines capture freeze,
/// system Reduce Motion and visibility before handing the state to this host.
private struct BundledBearHost: NSViewRepresentable {
    let controller: BearController
    let input: BearAvatarInput
    let session: BundledBearSession
    func makeNSView(context: Context) -> BearMetalView {
        let view = BearMetalView(controller, framesPerSecond: 30)
        view.onFailure = { Task { @MainActor in session.fail() } }
        view.isPaused = input.still || !input.visible
        return view
    }
    func updateNSView(_ view: BearMetalView, context: Context) {
        view.isPaused = input.still || !input.visible
    }
    static func dismantleNSView(_ view: BearMetalView, coordinator: ()) { view.isPaused = true }
}

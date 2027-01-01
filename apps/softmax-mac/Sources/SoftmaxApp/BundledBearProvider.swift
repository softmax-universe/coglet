import SwiftUI
import MetalKit
import BearKit
import SoftmaxCore
import FaceMac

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
    func thumbnail(bear: String, scheme: String) -> CGImage? {
        try? controller(bear, scheme: scheme).renderer.thumbnail()
    }
    func swatches(scheme: String) -> [Color] {
        guard let colors = try? assets.get().schemes[scheme]?.colors else { return [] }
        return ["main", "light", "outfit"].compactMap { role in
            guard let hex = colors[role], let value = UInt32(hex.dropFirst(), radix: 16) else { return nil }
            return Color(.sRGB, red: Double(value >> 16 & 255) / 255,
                green: Double(value >> 8 & 255) / 255, blue: Double(value & 255) / 255, opacity: 1)
        }
    }
    func controller(_ id: String, scheme: String) throws -> BearController {
        // Catalog order is the stable file number, not a display-name or palette lookup.
        guard let number = BearCatalog.bears.firstIndex(where: { $0.id == id }), number > 0 else {
            throw BearError.missing(id)
        }
        return try BearController(assets: assets.get(), bear: number, scheme: scheme)
    }
    func localView(_ pack: LocalAvatarPack, input: BearAvatarInput, fallback: @escaping () -> AnyView) -> AnyView {
        AnyView(BundledBearFace(provider: self, input: input, fallback: fallback, pack: pack)
            .id("\(pack.selection.id):\(input.bear)"))
    }
    func view(_ input: BearAvatarInput, fallback: @escaping () -> AnyView) -> AnyView? {
        guard bears.contains(input.bear), schemes.contains(input.scheme) else { return nil }
        return AnyView(BundledBearFace(provider: self, input: input, fallback: fallback).id(input.bear))
    }
}

@MainActor final class BundledBearSession: ObservableObject {
    static let longWaitAfter = Duration.seconds(12)
    @Published var controller: BearController?
    @Published var failed = false
    private(set) var stateName: String?
    private var input: BearAvatarInput?
    private var intensity: Double?
    private var waitedLong = false
    private(set) var resources: LocalAvatarPack.Resources?
    private var preparing = false
    private var generation = UUID()

    func prepare(_ pack: LocalAvatarPack, input: BearAvatarInput, provider: BundledBearProvider) async {
        guard controller == nil, !preparing else { update(input, provider: provider); return }
        preparing = true
        let token = generation
        self.input = input
        let worker = Task.detached(priority: .userInitiated) { try pack.resources(bundled: BearKitResources.folder) }
        do {
            let loaded = try await worker.value
            guard !Task.isCancelled, generation == token else { return }
            if let loaded {
                let binding = loaded.binding
                let assets = try BearAssets(folder: binding.folder)
                controller = try BearController(assets: assets, bear: binding.bear, scheme: binding.scheme)
                resources = loaded
                apply()
            } else { preparing = false; update(self.input ?? input, provider: provider) }
        } catch {
            guard !Task.isCancelled, generation == token else { return }
            // A refused/missing snapshot must preserve the bundled selection.
            preparing = false
            update(self.input ?? input, provider: provider)
        }
        preparing = false
    }

    func stop() {
        generation = UUID()
        controller?.voiceLevel = nil
        controller?.isVisible = false
        controller = nil
        resources = nil
        input = nil
        stateName = nil
        intensity = nil
        waitedLong = false
        preparing = false
        failed = false
    }

    func updateLocal(_ input: BearAvatarInput, provider: BundledBearProvider) {
        if controller == nil { self.input = input }
        else { update(input, provider: provider) }
    }

    func update(_ input: BearAvatarInput, provider: BundledBearProvider) {
        guard !failed else { return }
        if preparing { self.input = input; return }
        do {
            if controller == nil { controller = try provider.controller(input.bear, scheme: input.scheme) }
            else if resources == nil && self.input?.scheme != input.scheme { try controller?.setScheme(input.scheme) }
            self.input = input
            if input.behaviour != "thinking" { waitedLong = false }
            apply()
        } catch { fail() }
    }
    /// The answer is still not here: change from the bear's thinking idea to its long wait.
    func longWait() {
        guard input?.behaviour == "thinking" else { return }
        waitedLong = true
        apply()
    }
    private func apply() {
        guard let controller, let input else { return }
        let ordinary = waitedLong ? "long-wait" : input.behaviour == "concerned" ? "sad" : input.behaviour
        let selected = resources?.binding
        let custom = ordinary == "idle" && !input.still ? selected : nil
        let name = custom?.behavior ?? ordinary
        // Set visibility and stillness first, so a state change draws the right pose.
        controller.isVisible = input.visible
        controller.isStill = input.still
        // One-shots start only on entry, not on intensity updates during or after playback.
        // Looping/base behaviors still respond to intensity changes.
        if stateName != name || (custom?.loops != false && intensity != input.intensity) {
            if stateName?.hasPrefix("pack:") == true { controller.renderer.player.stop() }
            if let custom, !custom.loops {
                controller.setState("idle")
                controller.play(name, intensity: input.intensity)
            } else { controller.setState(name, intensity: input.intensity) }
            stateName = name; intensity = input.intensity
        }
        // A level, even zero, takes over the mouth, so give one only while speaking.
        // While speaking it is never nil: nil would play BearKit's built-in speech track.
        let mouth = input.mouth.isFinite ? min(1, max(0, input.mouth)) : 0
        controller.voiceLevel = input.behaviour == "speaking" ? { mouth } : nil
    }
    func fail() { stop(); failed = true }
}

/// True when a bundled bear, not the fallback, is on screen.
struct BearDrawnKey: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) { value = value || nextValue() }
}

private struct BundledBearFace: View {
    let provider: BundledBearProvider
    let input: BearAvatarInput
    let fallback: () -> AnyView
    var pack: LocalAvatarPack? = nil
    @StateObject private var session = BundledBearSession()
    var body: some View {
        // A ZStack, not a Group: the lifecycle modifiers below belong to one view, whichever face it holds.
        ZStack {
            if let controller = session.controller, !session.failed {
                BundledBearHost(controller: controller, input: input, session: session)
                    .id(ObjectIdentifier(controller))
                    .preference(key: BearDrawnKey.self, value: true)
            } else { fallback() }
        }
        .onAppear { if pack == nil { session.update(input, provider: provider) } }
        .task {
            if let pack { await session.prepare(pack, input: input, provider: provider) }
        }
        .onDisappear { session.stop() }
        .onChange(of: input) { _, value in
            if pack != nil { session.updateLocal(value, provider: provider) }
            else { session.update(value, provider: provider) }
        }
        .task(id: input.behaviour) {
            guard input.behaviour == "thinking" else { return }
            do { try await Task.sleep(for: BundledBearSession.longWaitAfter) } catch { return }
            session.longWait()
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
        let view = BearMetalView(controller, framesPerSecond: frameRate)
        view.onFailure = { [weak session] in session?.fail() }
        return view
    }
    func updateNSView(_ view: BearMetalView, context: Context) {
        view.preferredFramesPerSecond = frameRate
    }
    static func dismantleNSView(_ view: BearMetalView, coordinator: ()) { view.isPaused = true }
    /// Half rate at rest, and less again in Low Power Mode, as today's Babybear does.
    private var frameRate: Int {
        let active = input.behaviour == "speaking" || input.behaviour == "listening"
        if ProcessInfo.processInfo.isLowPowerModeEnabled { return active ? 30 : 10 }
        return active ? 30 : 20
    }
}

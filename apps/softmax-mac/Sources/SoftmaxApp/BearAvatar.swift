import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import BabybearFace
import BearKit
import FaceMac

/// Everything a bundled bear needs to draw one face.
struct BearAvatarInput: Equatable {
    var bear: String
    var scheme: String
    var behaviour: String
    var intensity: Double
    var mouth: Double
    /// Draw one still pose (Reduce Motion, captures).
    var still: Bool
    /// Off screen: don't animate.
    var visible: Bool
}

/// The renderer of the bears other than today's Babybear. Its views follow BabybearFace's
/// visibility, Low Power Mode, Reduce Motion and frame budget rules.
@MainActor protocol BearAvatarProvider {
    var bears: Set<String> { get }
    var schemes: Set<String> { get }
    var behaviours: Set<String> { get }
    /// nil when this bear fails to load; today's Babybear is drawn instead.
    func view(_ input: BearAvatarInput, fallback: @escaping () -> AnyView) -> AnyView?
    /// A one-shot raster, not a mounted live renderer.
    func thumbnail(bear: String, scheme: String) -> CGImage?
    func swatches(scheme: String) -> [Color]
}

extension BearAvatarProvider {
    func thumbnail(bear: String, scheme: String) -> CGImage? { nil }
    func swatches(scheme: String) -> [Color] { [] }
}

/// The chosen bear and color scheme. Every face observes this, so a change shows at once
/// and touches nothing about the turn being spoken.
@MainActor final class BearLooks: ObservableObject {
    @Published var bear: String { didSet {
        guard !receiving else { return }
        appearanceCache.choseLocally()
        preferences.bear = bear
        preferences.appearanceSync.choose(bear: true)
        onLocalChoice?()
    } }
    @Published var scheme: String { didSet {
        guard !receiving else { return }
        appearanceCache.choseLocally()
        preferences.scheme = scheme
        preferences.appearanceSync.choose(bear: false)
        onLocalChoice?()
    } }
    @Published private(set) var localPack: LocalAvatarPack?
    @Published var packMessage: String?
    @Published private(set) var importingPack = false
    private var packGeneration = UUID()
    private let packPreferences = LocalAvatarPackPreferences()
    private var receiving = false
    /// Called after each pick made here, never for a downloaded look.
    var onLocalChoice: (() -> Void)?

    /// The file picker is the explicit local selection; never infer one from maker output.
    func selectLocalPack(_ directory: URL) {
        let generation = UUID()
        packGeneration = generation
        importingPack = true
        packMessage = nil
        Task { @MainActor in
            let worker = Task.detached(priority: .userInitiated) {
                let access = directory.startAccessingSecurityScopedResource()
                defer { if access { directory.stopAccessingSecurityScopedResource() } }
                return try LocalAvatarPack.importing(directory: directory, bundled: BearKitResources.folder,
                                                     parent: LocalAvatarPackPreferences.directory)
            }
            do {
                let pack = try await worker.value
                guard packGeneration == generation else { pack.retire(); return }
                localPack?.retire()
                packPreferences.selection = pack.selection
                localPack = pack
                packMessage = "Local avatar, colors and idle behavior selected. Style and outfit are not drawn."
            } catch {
                guard packGeneration == generation else { return }
                packMessage = "This local pack could not be used. Your current face is unchanged."
            }
            importingPack = false
        }
    }

    func useBundledAppearance() {
        packGeneration = UUID()
        importingPack = false
        localPack?.retire()
        localPack = nil
        packPreferences.selection = nil
        packMessage = nil
    }
    private let appearanceCache: BearAppearanceCache
    let provider: (any BearAvatarProvider)?
    private let preferences: BearPreferences

    /// Keep the saved choice untouched, including when a resource is unavailable.
    init(preferences: BearPreferences = BearPreferences(), provider: (any BearAvatarProvider)? = BundledBearProvider()) {
        self.preferences = preferences
        self.appearanceCache = preferences.appearanceCache
        self.provider = provider
        let bears = Self.bears(provider), schemes = Self.schemes(provider)
        bear = BearPreferences.resolve(preferences.bear, offered: bears, fallback: BearCatalog.classic.id)
        scheme = BearPreferences.resolve(preferences.scheme, offered: schemes, fallback: BearCatalog.defaultScheme)
        if let selection = packPreferences.selection {
            localPack = LocalAvatarPack(selection: selection, parent: LocalAvatarPackPreferences.directory)
        }
    }

    /// Bind and display restored pending choices before any network read, including
    /// offline/conflicting reads. Restoring is not another picker edit.
    func bindAppearance(owner: String) {
        preferences.appearanceSync.bind(owner: owner)
        showSaved()
    }

    /// Draw the saved preferences, which a sync may have changed.
    func showSaved() { refresh(bear: preferences.bear, scheme: preferences.scheme) }

    /// Refresh the drawn values without turning a remote read into a local choice.
    func receive(_ appearance: BearAppearance) {
        refresh(bear: appearance.catalogBear, scheme: appearance.colors)
    }

    private func refresh(bear: String?, scheme: String?) {
        receiving = true
        defer { receiving = false }
        self.bear = BearPreferences.resolve(bear, offered: bearChoices, fallback: BearCatalog.classic.id)
        self.scheme = BearPreferences.resolve(scheme, offered: schemeChoices, fallback: BearCatalog.defaultScheme)
    }

    private static func bears(_ provider: (any BearAvatarProvider)?) -> [BearChoice] {
        BearCatalog.bears.filter { $0 == BearCatalog.classic || provider?.bears.contains($0.id) == true }
    }
    private static func schemes(_ provider: (any BearAvatarProvider)?) -> [BearChoice] {
        BearCatalog.schemes.filter { $0.id == BearCatalog.defaultScheme || provider?.schemes.contains($0.id) == true }
    }
    var bearChoices: [BearChoice] { Self.bears(provider) }
    var schemeChoices: [BearChoice] { Self.schemes(provider) }
    /// Pickers and switching stay hidden until there is something to switch to.
    var offered: Bool { bearChoices.count > 1 }
    /// Today's Babybear has its own colors only.
    var schemeApplies: Bool { bear != BearCatalog.classic.id }

    func nextBear() { bear = Self.following(bear, in: bearChoices) }
    func nextScheme() { scheme = Self.following(scheme, in: schemeChoices) }
    /// The command list's actions; nil hides the command.
    var nextBearCommand: (() -> Void)? { offered ? { self.nextBear() } : nil }
    var nextColorsCommand: (() -> Void)? { offered && schemeApplies ? { self.nextScheme() } : nil }
    private static func following(_ id: String, in choices: [BearChoice]) -> String {
        let index = choices.firstIndex { $0.id == id } ?? -1
        return choices.isEmpty ? id : choices[(index + 1) % choices.count].id
    }

    /// The chosen bear's face, or nil to draw today's Babybear.
    func avatar(behaviour: String, intensity: Double, mouth: Double, still: Bool, visible: Bool,
                fallback: @escaping () -> AnyView = { AnyView(Color.clear) }) -> AnyView? {
        if let localPack, let bundled = provider as? BundledBearProvider {
            return bundled.localView(localPack, input: BearAvatarInput(bear: bear, scheme: scheme,
                behaviour: BearBehaviour.resolve(behaviour, available: bundled.behaviours),
                intensity: intensity, mouth: mouth, still: still, visible: visible), fallback: fallback)
        }
        guard let provider, schemeApplies, bearChoices.contains(where: { $0.id == bear }) else { return nil }
        return provider.view(BearAvatarInput(bear: bear, scheme: scheme,
            behaviour: BearBehaviour.resolve(behaviour, available: provider.behaviours),
            intensity: intensity, mouth: mouth, still: still, visible: visible), fallback: fallback)
    }
}

/// The seam where a face is drawn: the chosen bear, else `classic`.
struct BearAvatarView<Classic: View>: View {
    @ObservedObject var looks: BearLooks
    let behaviour: String
    let intensity: Double
    let mouth: Double
    let mode: FloatingBearMode
    let level: Double
    let still: Bool
    let visible: Bool
    @ViewBuilder var classic: () -> Classic

    var body: some View {
        if let avatar = looks.avatar(behaviour: behaviour, intensity: intensity, mouth: mouth, still: still, visible: visible,
                                    fallback: { AnyView(classic()) }) {
            avatar.overlayPreferenceValue(BearDrawnKey.self, alignment: .bottom) { drawn in
                // Keep the listening and speaking level visible, as on today's Babybear.
                // The fallback face draws its own.
                if drawn { GeometryReader { geo in
                    FloatingLevelBars(mode: mode, level: level, time: still ? 0.5 : nil)
                        .frame(width: geo.size.width * 0.45, height: geo.size.height * 0.12)
                        .frame(width: geo.size.width, height: geo.size.height, alignment: .bottom)
                        .environment(\.faceSceneVisible, visible)
                } }
            }
        } else {
            classic()
        }
    }
}


import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import BabybearFace

/// The grid owns only rasters for the current palette; only the large preview is live.
@MainActor final class AvatarPictures: ObservableObject {
    @Published private(set) var images: [String: CGImage] = [:]
    private(set) var scheme: String?
    private(set) var classicPreview: CGImage?

    func load(looks: BearLooks) {
        // A failed raster stays a placeholder for this palette, not a reason
        // to repeatedly invalidate the Form and retry on every appearance.
        guard scheme != looks.scheme else { return }
        scheme = looks.scheme
        // Keep existing tile rasters, but omit the floating scene's broad
        // shadow from the separate preview capture.
        if classicPreview == nil {
            let renderer = ImageRenderer(content: BearFaceFrame(expression: BearBehaviour.resting,
                time: 0.5, renderer: .plush)
                .environment(\.floatingFace, .quiet).frame(width: 120, height: 120))
            renderer.scale = 2
            classicPreview = renderer.cgImage
        }
        var rendered: [String: CGImage] = [:]
        let palette = looks.scheme
        for choice in looks.bearChoices {
            #if SOFTMAX_TEST_HOST
            let started = ProcessInfo.processInfo.systemUptime
            defer {
                print("Avatar raster \(choice.id): \(ProcessInfo.processInfo.systemUptime - started)s")
            }
            #endif
            let image: CGImage?
            if choice == BearCatalog.classic {
                let renderer = ImageRenderer(content: FloatingBear(expression: BearBehaviour.resting,
                    mode: .quiet, renderer: .plush, still: 0.5).frame(width: 120, height: 120))
                renderer.scale = 2
                image = renderer.cgImage
            } else {
                image = looks.provider?.thumbnail(bear: choice.id, scheme: palette)
            }
            rendered[choice.id] = image
        }
        images = rendered
    }
}

struct AvatarSettings: View {
    @ObservedObject var looks: BearLooks
    let model: ShellModel
    @StateObject private var pictures: AvatarPictures

    @MainActor init(looks: BearLooks, model: ShellModel, pictures: AvatarPictures? = nil) {
        self.looks = looks
        self.model = model
        _pictures = StateObject(wrappedValue: pictures ?? AvatarPictures())
    }
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.softmaxFreezeMotion) private var freezeMotion
    @Environment(\.softmaxTextScale) private var textScale
    private var columns: [GridItem] {
        [GridItem(.adaptive(minimum: 112 * textScale), spacing: 12, alignment: .top)]
    }

    var body: some View {
        Section {
            Button("Choose Local Pack…") {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = false
                panel.allowsMultipleSelection = false
                panel.prompt = "Use Pack"
                panel.begin { result in
                    if result == .OK, let url = panel.url { looks.selectLocalPack(url) }
                }
            }
            .localOnlySetting(id: "settings.avatar.local_pack.choose", registry: model.appControls,
                route: "avatar", label: "Choose Local Pack", failure: model.appControlFailure)
            .disabled(looks.importingPack)
            if looks.localPack != nil || looks.importingPack {
                Button("Use Bundled Appearance") { looks.useBundledAppearance() }
                    .localOnlySetting(id: "settings.avatar.local_pack.bundled", registry: model.appControls,
                        route: "avatar", label: "Use Bundled Appearance", failure: model.appControlFailure)
            }
            if let message = looks.packMessage {
                Text(message).fixedSize(horizontal: false, vertical: true)
            }
        } header: { Text("Local avatar pack") } footer: {
            SettingsSectionFooter("Choose an exported local pack folder. Avatar, colors and idle behavior are supported; style and outfit are not drawn. Bundled choices below stay saved.")
        }
        Section {
            Group {
                if freezeMotion {
                    // Native captures use the same settled pose as the tiles,
                    // without a live Canvas/Metal layer in the Form preview.
                    if let image = looks.schemeApplies ? pictures.images[looks.bear] : pictures.classicPreview {
                        Image(decorative: image, scale: 2).resizable().scaledToFit()
                    } else {
                        Color.clear
                    }
                } else {
                    BearAvatarView(looks: looks, behaviour: BearBehaviour.resting, intensity: 1, mouth: 0,
                        mode: .quiet, level: 0, still: freezeMotion || reduceMotion, visible: true) {
                        // Settings needs a face, not the floating scene's broad
                        // offscreen shadow (which is clipped by a Form row/raster).
                        if reduceMotion {
                            BearFaceFrame(expression: BearBehaviour.resting, time: 0.5)
                        } else {
                            BearFaceView(expression: BearBehaviour.resting, pokeable: false)
                        }
                    }
                    .environment(\.floatingFace, .quiet)
                }
            }
            .frame(width: 112, height: 112)
            .frame(maxWidth: .infinity)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Bear preview")
            .accessibilityAddTraits(.isImage)
        }
        // One bounded, synchronous raster pass also works in the native
        // capture runner's nested AppKit loop; it needs no MainActor task hop.
        .onAppear { pictures.load(looks: looks) }
        .onChange(of: looks.scheme) { pictures.load(looks: looks) }
        Section("Bear") {
            LazyVGrid(columns: columns, spacing: 12) {
                ForEach(looks.bearChoices) { choice in
                    tile(choice, kind: "bear", selection: $looks.bear) {
                        Group {
                            if let image = pictures.images[choice.id] {
                                Image(decorative: image, scale: 2).resizable().scaledToFit()
                            } else {
                                Image(systemName: "face.smiling").resizable().scaledToFit().padding(24)
                            }
                        }
                        .frame(height: 104).frame(maxWidth: .infinity)
                        // A neutral picture mat separates near-black panda limbs
                        // from dark chrome without changing the tile's label or ring.
                        .background(Color(white: colorScheme == .dark ? 0.48 : 0.90),
                                    in: RoundedRectangle(cornerRadius: 6))
                    }
                }
            }
        }
        Section {
            LazyVGrid(columns: columns, spacing: 12) {
                ForEach(looks.schemeChoices) { choice in
                    tile(choice, kind: "colors", selection: $looks.scheme, enabled: looks.schemeApplies) {
                        let colors = looks.provider?.swatches(scheme: choice.id) ?? []
                        HStack(spacing: 0) {
                            if colors.isEmpty {
                                Image(systemName: "paintpalette").frame(maxWidth: .infinity)
                            } else {
                                ForEach(Array(colors.enumerated()), id: \.offset) { _, color in
                                    Rectangle().fill(color)
                                }
                            }
                        }.frame(height: 32).clipShape(RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.primary.opacity(0.5)))
                    }
                }
            }
        } header: { Text("Colors") } footer: {
            if !looks.schemeApplies { SettingsSectionFooter("Babybear keeps its own colors.") }
        }
    }

    private func tile<Picture: View>(_ choice: BearChoice, kind: String, selection: Binding<String>,
                                    enabled: Bool = true, @ViewBuilder picture: () -> Picture) -> some View {
        let selected = selection.wrappedValue == choice.id
        let select = { if enabled { selection.wrappedValue = choice.id } }
        return Button(action: select) {
            VStack(spacing: 8) {
                picture().accessibilityHidden(true)
                Text(choice.name).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity)
                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                    .accessibilityHidden(true)
            }
            .padding(8).frame(maxWidth: .infinity)
            .contentShape(RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.primary,
                lineWidth: selected ? 2 : 0.5))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(choice.name)
        .accessibilityValue(selected ? "Selected" : "Not selected")
        .accessibilityAddTraits(selected ? .isSelected : [])
        .coglet(id: "settings.avatar.\(kind).\(choice.id)", registry: model.appControls,
            window: "settings", route: "avatar", role: "button", label: choice.name,
            verbs: ["press"],
            value: { .map([.init("kind", .text("none"))]) },
            failure: model.appControlFailure, invoke: { _ in select() })
        .disabled(!enabled)
    }
}

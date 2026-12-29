import SwiftUI
import SoftmaxRuntime
import SoftmaxAppSurface

/// Error copy inside a Settings section: reviewed danger ink that follows Text size and wraps.
struct SettingsErrorLine: View {
    let text: String
    var frameChanged: ((CGRect) -> Void)? = nil

    var body: some View {
        Text(text)
            .modifier(SettingsRowText(isError: true)).modifier(SoftmaxErrorText())
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frameChanged?($0) }
    }
}

struct RuntimeSettings: View {
    @ObservedObject var host: RuntimeHost
    let openLogs: () -> Void
    let restart: () -> Void
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    var window = "settings"
    var route = "connectedapps"
    @State var expanded = false
    /// Layout tests only: `RuntimeHost` alone writes its error message.
    var errorOverride: String? = nil
    var errorFrameChanged: ((CGRect) -> Void)? = nil
    var body: some View {

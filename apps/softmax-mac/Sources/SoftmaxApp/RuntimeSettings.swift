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
        VStack(alignment: .leading, spacing: 12) {
            Button {
                expanded.toggle()
            } label: {
                HStack {
                    Label("Runtime & logs", systemImage: expanded ? "chevron.down" : "chevron.right")
                    Spacer()
                    StatusPill(title: host.state == .running ? "Running" : "Stopped",
                               tone: host.state == .running ? .good : .neutral)
                }
            }
            .buttonStyle(.borderless)
            .accessibilityValue(expanded ? "Expanded" : "Collapsed")
            .coglet(id: "settings.connections.runtime_diagnostics", registry: registry, window: window, route: route,
                role: "disclosure", label: "Runtime & logs", verbs: ["toggle"], value: {
                    .map([.init("kind", .text("boolean")), .init("value", .boolean(expanded))])
                }, failure: failure, invoke: { args in
                    guard case .map(let fields) = args,
                          let field = fields.first(where: { $0.key == "value" }),
                          case .boolean(let value) = field.value else {
                        throw ControlRegistryFailure.unsupported
                    }
                    expanded = value
                })
            if expanded { diagnostics }
        }
    }

    private var diagnostics: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Runtime: \(host.state.rawValue)").fontWeight(.semibold).accessibilityIdentifier("runtimeStatus")
            if let error = errorOverride ?? host.errorMessage {
                SettingsErrorLine(text: error, frameChanged: errorFrameChanged)
            }
            if host.coglets.isEmpty { Text("No installed coglet loaded. Install a trusted runtime configuration first.") }
            ForEach(host.coglets) { coglet in
                VStack(alignment: .leading) {
                    Text(coglet.id).textSelection(.enabled)
                    Text("Manifest \(coglet.version) · \(coglet.status.rawValue)")
                }
            }
            HStack {
                // Keeps the pre-existing stable UI-test identifier as the semantic id.
                CogletButton("Restart runtime", id: "restartRuntime", registry: registry, window: window,
                    route: route, sensitive: true, adapterSynchronous: false, failure: failure, action: restart)
                CogletButton("Open logs", id: "settings.coglets.open_logs", registry: registry, window: window,
                    route: route, failure: failure, action: openLogs)
            }
            Text("Restart reconciles the local surface ledger and establishes fresh grants. Process-fatal faults are not isolated. Spoken replies play through the Face; a reply counts as delivered only when the Face reports playback finished.")
        }
    }
}

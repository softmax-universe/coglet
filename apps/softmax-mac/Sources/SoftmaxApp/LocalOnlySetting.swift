import SwiftUI
import SoftmaxAppSurface

/// Catalog visibility is not authority to change local OS consent or trust.
/// Approved guest invocations also refuse before entering the native action.
@MainActor extension View {
    func localOnlySetting(id: String, registry: ControlRegistry, route: String,
                          role: String = "button", label: String, verbs: Set<String> = ["press"],
                          failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        coglet(id: id, registry: registry, window: "settings", route: route,
            role: role, label: label, sensitive: true, verbs: verbs,
            value: { .map([.init("kind", .text("redacted"))]) }, failure: failure,
            invoke: { _ in throw ControlRegistryFailure.unsupported })
    }
}

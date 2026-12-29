import CogletTypes

/// Trusted native capture selection; markers confer no operation or resource grant.
public enum SurfaceCaptureMode: String, Sendable {
    case pushToTalk = "speech.push_to_talk", handsFree = "speech.hands_free"
    var entry: CBORValue { .record([("name", .text(rawValue)), ("events", .array([])),
        ("reads", .array([])), ("actions", .array([])), ("exclusive", .array([])), ("schemas", .map([]))]) }
}

func captureCapabilityEntries(operations: [String: SurfaceOperation], trustedCatalog: TrustedExtensionCatalog?,
                              captureMode: SurfaceCaptureMode?) -> [CBORValue] {
        let activeEntries = Set(operations.values.map(\.entry))
        let entries = activeEntries.sorted().map { entry in
            let selected = operations.values.filter { $0.entry == entry }.sorted { $0.name < $1.name }
            // History/work (and speech.session alongside speech.control) depend on leases
            // advertised by speech.control; avoid a duplicate exclusive claim on the same wire.
            let reuseSpeechLease = entry == "speech.history" || entry == "speech.work"
                || (entry == "speech.session" && activeEntries.contains("speech.control"))
            return CBORValue.record([("name", .text(entry)),
                ("events", .array(selected.filter { $0.direction == .event }.map { .text($0.name) })),
                ("reads", .array(selected.filter { $0.direction == .read }.map { .text($0.name) })),
                ("actions", .array(selected.filter { $0.direction == .action }.map { .text($0.name) })),
                ("exclusive", .array((reuseSpeechLease ? [] : Set(selected.flatMap(\.resources)).sorted()).map(CBORValue.text))),
                ("schemas", .map(selected.map { operation in
                    if trustedCatalog?.operations.contains(where: { $0.name == operation.name }) == true {
                        return CBORMapEntry(operation.name, .text(trustedCatalog!.schemaURI(operation: operation.name)))
                    }
                    let rule = operation.direction == .read ? operation.outputRule! : operation.inputRule
                    let parts = rule.components(separatedBy: "::")
                    return CBORMapEntry(operation.name, .text("https://coglet.dev/spec/messages/" + parts[0] + ".schema.json#/$defs/" + parts[1]))
                }))])
        }
        return entries + (captureMode.map { [$0.entry] } ?? [])
}

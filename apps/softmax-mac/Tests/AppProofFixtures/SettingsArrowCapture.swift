import AppKit

// Diagnostic only: no I/O during navigation, no text or arbitrary model content.
@MainActor
enum SettingsArrowCapture {
    enum Phase: String, Codable {
        case arrival, downEnter, downExit, upEnter, upExit, submitEnter, submitExit
        case selectionSet, viewAppear, viewDisappear, viewSelection, viewQuery, viewFocus
    }
    struct Metadata {
        var selected: SettingsTab?
        var previous: SettingsTab?
        var keyCode: UInt16?
        var eventTime: Double?
        var queryEmpty: Bool?
        var matchCount: Int?
        var searchFocused: Bool?
    }
    struct Record: Codable {
        let sequence: Int
        let uptime: Double
        let phase: Phase
        let active: Bool
        let hasKeyWindow: Bool
        let responder: String?
        let selected: String?
        let previous: String?
        let keyCode: UInt16?
        let eventTime: Double?
        let queryEmpty: Bool?
        let matchCount: Int?
        let searchFocused: Bool?
    }
    struct Document: Encodable {
        let schema = 1
        let boundary = "finalEscapeBeforeDispatch"
        let complete = true
        let dropped: Int
        let records: [Record]
    }
#if SOFTMAX_TEST_HOST
    static let outputURL: URL? = {
        guard ProcessInfo.processInfo.arguments.contains("--ui-testing"),
              let path = ProcessInfo.processInfo.environment["SOFTMAX_SETTINGS_ARROW_PROBE"] else { return nil }
        return URL(fileURLWithPath: path)
    }()
    static var records: [Record] = {
        var result: [Record] = []
        result.reserveCapacity(1024)
        return result
    }()
    static var dropped = 0
    static var exported = false
#endif
    static func record(_ phase: Phase, metadata: () -> Metadata) {
#if SOFTMAX_TEST_HOST
        guard outputURL != nil, !exported else { return }
        guard records.count < 1024 else { dropped += 1; return }
        let value = metadata()
        let responder = (NSApp.keyWindow?.firstResponder).map { String(String(describing: type(of: $0)).prefix(128)) }
        records.append(Record(sequence: records.count, uptime: ProcessInfo.processInfo.systemUptime,
            phase: phase, active: NSApp.isActive, hasKeyWindow: NSApp.keyWindow != nil,
            responder: responder, selected: value.selected?.rawValue, previous: value.previous?.rawValue,
            keyCode: value.keyCode, eventTime: value.eventTime, queryEmpty: value.queryEmpty,
            matchCount: value.matchCount, searchFocused: value.searchFocused))
#endif
    }
    // Only the final original Escape calls this, after earlier assertions/input.
    // Its timing is not usable as navigation-latency evidence.
    static func exportBeforeEscape() {
#if SOFTMAX_TEST_HOST
        guard let outputURL, !exported else { return }
        exported = true
        do {
            let data = try JSONEncoder().encode(Document(dropped: dropped, records: records))
            try data.write(to: outputURL, options: .atomic)
        } catch {
            // Missing export is an explicit diagnostic failure in the driver.
        }
#endif
    }
}

@MainActor
func settingsArrowCapture(_ phase: SettingsArrowCapture.Phase,
                          selected: @autoclosure () -> SettingsTab,
                          queryEmpty: @autoclosure () -> Bool,
                          matchCount: @autoclosure () -> Int,
                          searchFocused: @autoclosure () -> Bool) {
    SettingsArrowCapture.record(phase) {
        .init(selected: selected(), queryEmpty: queryEmpty(), matchCount: matchCount(), searchFocused: searchFocused())
    }
}

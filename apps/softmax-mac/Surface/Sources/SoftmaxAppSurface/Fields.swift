import CogletTypes

// Generated product records use the SDK value without exporting SDK internals.
extension CBORValue {
    func requireMap() throws -> [CBORMapEntry] {
        guard case .map(let entries) = self else { throw CBORFailure.invalid("expected map") }
        return entries
    }
}

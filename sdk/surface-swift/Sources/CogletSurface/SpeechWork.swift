import CogletTypes

/// Serialized by SurfaceSession. Epoch is persisted in the identity ledger;
/// restart always fences it before callbacks can be installed.
final class SpeechWork {
    struct Call {
        let owner: String
        let payload: CBORValue
        // Native final-writer calls retain metadata only; never use backend.begin.
        let native: Bool
        var resultAction: String?
        var finished = false
    }
    var calls: [Call] = []
    func pending(owner: String) -> Int { calls.filter { $0.owner == owner && !$0.finished }.count }
    func stage(owner: String, payload: CBORValue, native: Bool = false) throws -> Bool {
        if let old = calls.first(where: { $0.owner == owner && $0.payload["call"] == payload["call"] }) {
            guard !native, !old.native, old.payload == payload else { throw NativeSurfaceError("conflict") }
            return false
        }
        guard pending(owner: owner) < 4, calls.filter({ $0.owner == owner }).count < 128 else {
            throw NativeSurfaceError("resource_exhausted")
        }
        guard try CBORCodec.encodeProfile(payload["arguments"]!).count <= 8192 else { throw NativeSurfaceError("invalid_argument") }
        calls.append(Call(owner: owner, payload: payload, native: native))
        return true
    }
    func index(owner: String, args: CBORValue, epoch: UInt64) throws -> Int {
        guard args["epoch"] == .unsigned(epoch), let i = calls.firstIndex(where: {
            $0.owner == owner && $0.payload["call"] == args["call"] && !$0.finished
        }) else { throw NativeSurfaceError("not_found") }
        guard !calls[i].native else { throw NativeSurfaceError("permission_denied") }
        guard calls[i].payload["turn"] == args["turn"] else { throw NativeSurfaceError("conflict") }
        guard calls[i].resultAction == nil else { throw NativeSurfaceError("conflict") }
        guard try CBORCodec.encodeProfile(args["value"]!).count <= 32000 else { throw NativeSurfaceError("invalid_argument") }
        return i
    }
}
